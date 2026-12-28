#include "inject_policy.h"

#include "byte_order.h"
#include "inject_if.h"

#include <limits.h>
#include <stdatomic.h>
#include <stddef.h>
#include <string.h>

#define REQ_UNLOCK          0x20U
#define REQ_START           0x21U
#define REQ_LOCK            0x22U
#define REQ_STATUS          0x23U
#define UNLOCK_LEN          4U
#define START_LEN           16U
#define STATUS_LEN          32U
#define UNLOCK_MAGIC        0x4B4C4E55U
#define UNLOCK_MAX_SECONDS  60U
#define MS_PER_SECOND       1000U

#define PHASE_LOCKED        0U
#define PHASE_READY         1U
#define PHASE_PENDING       2U
#define PHASE_RUNNING       3U
#define GATE_PHASE          0x03U
#define GATE_STOP           (1U << 2)
#define GATE_RESULT_SLOT    (1U << 3)
#define REASON_SHIFT        4U
#define GATE_REASON         (7U << REASON_SHIFT)
#define GATE_REQUEST_SLOT   (1U << 7)
#define GATE_PIN_FIRST      (1U << 8)
#define GATE_PIN_SECOND     (2U << 8)
#define GATE_PIN            (GATE_PIN_FIRST | GATE_PIN_SECOND)
#define DEADLINE_SHIFT      10U
#define DEADLINE_MASK       (UINT32_MAX >> DEADLINE_SHIFT)
#define DEADLINE_HALF_RANGE ((DEADLINE_MASK + 1U) / 2U)
#define GATE_DEADLINE       (DEADLINE_MASK << DEADLINE_SHIFT)

#define LOCK_HOST           (1U << REASON_SHIFT)
#define LOCK_TIMEOUT        (2U << REASON_SHIFT)
#define LOCK_LINK_DOWN      (3U << REASON_SHIFT)
#define LOCK_DRIVER         (4U << REASON_SHIFT)

_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && UINT_MAX == UINT32_MAX,
               "USB handoff requires lock-free 32-bit atomics");
_Static_assert((UNLOCK_MAX_SECONDS * MS_PER_SECOND) + 100U < DEADLINE_HALF_RANGE,
               "Unlock interval must fit in half the deadline range");
_Static_assert(STATUS_LEN <= USB_CONTROL_DATA_MAX, "Status exceeds EP0 buffer");

/*
 * 单核，USB 控制中断不可重入。中断用一次 acquire 读取控制字，取其中选定的
 * 快照。CAN 任务只写另一份结果，中断返回前任务无法重用中断正在读的缓冲。
 * 领取 START 时用 CAS 固定请求槽。中断上锁后仍可登记新 START，只写未固定的槽。
 * STOP 在任务领取停止动作前始终保留。续期和新 START 均保留该位，任务先 abort
 * 再领取新 START。领取后到驱动使能之间的断开由任务在本轮撤销输出。
 */
static atomic_uint s_gate;
static inject_request_t s_requests[2];
static inject_result_t s_results[2];

/** @brief 读取同时发布的状态、缓冲索引和截止时间。 @return 控制字。 */
static unsigned int
load_gate (void)
{
    return atomic_load_explicit(&s_gate, memory_order_acquire);
}

/**
 * @brief 原子更新控制字，失败时载入中断新发布的状态。
 * @param[in,out] p_gate 期望的当前控制字。
 * @param next 待发布的控制字。
 * @return 更新成功时为 true。
 */
static bool
replace_gate (unsigned int * p_gate, unsigned int next)
{
    return atomic_compare_exchange_strong_explicit(&s_gate, p_gate, next,
                                                   memory_order_acq_rel, memory_order_acquire);
}

/**
 * @brief 在同一控制字内保留毫秒计数的低位，使续期和超时上锁可用一次 CAS 仲裁。
 * @param gate 当前控制字。
 * @param now_ms 当前毫秒计数。
 * @return 解锁剩余毫秒数，上锁或已到截止时间时为 0。
 */
static uint32_t
unlock_remaining (unsigned int gate, uint32_t now_ms)
{
    uint32_t remaining = ((gate >> DEADLINE_SHIFT) - now_ms) & DEADLINE_MASK;
    if ((PHASE_LOCKED == (gate & GATE_PHASE)) || (remaining >= DEADLINE_HALF_RANGE))
    {
        return 0U;
    }
    return remaining;
}

/**
 * @brief 上锁并作废排队请求，保留槽占用和最近一次驱动结果。
 * @param gate 当前控制字。
 * @param reason 已移位的上锁原因。
 * @return 待发布的控制字。
 */
static unsigned int
locked_gate (unsigned int gate, unsigned int reason)
{
    return (gate & ~(GATE_PHASE | GATE_REASON | GATE_DEADLINE)) | reason | GATE_STOP;
}

/**
 * @brief 发布上锁并登记一次停止动作。
 * @param reason 已移位的上锁原因。
 */
static void
request_lock (unsigned int reason)
{
    unsigned int gate = load_gate();
    while (!replace_gate(&gate, locked_gate(gate, reason)))
    {
        /* 保留中间发生的快照发布或请求槽变更。 */
    }
}

void
inject_policy_init (void)
{
    s_results[0] = (inject_result_t){ 0 };
    atomic_init(&s_gate, PHASE_LOCKED);
}

/**
 * @brief 校验固定载荷，用控制字一次发布续期，保留在途任务和停止动作。
 * @param p_request USB 解锁请求。
 * @param p_data 解锁载荷。
 * @param now_ms 当前毫秒计数。
 * @param b_can_running CAN 正在运行时为 true。
 * @return 解锁或续期成功时为 true。
 */
static bool
unlock (usb_control_request_t const * p_request,
        uint8_t const * p_data,
        uint32_t now_ms,
        bool b_can_running)
{
    if (!b_can_running || (0U == p_request->value) || (UNLOCK_MAX_SECONDS < p_request->value)
        || (UNLOCK_LEN != p_request->length) || (NULL == p_data)
        || (UNLOCK_MAGIC != byte_order_load_le32(p_data)))
    {
        return false;
    }

    unsigned int gate = load_gate();
    uint32_t deadline = now_ms + ((uint32_t)p_request->value * MS_PER_SECOND);
    if (PHASE_LOCKED == (gate & GATE_PHASE))
    {
        gate |= PHASE_READY;
    }
    gate = (gate & ~GATE_DEADLINE) | (deadline << DEADLINE_SHIFT);
    atomic_store_explicit(&s_gate, gate, memory_order_release);
    return true;
}

/**
 * @brief 校验固定载荷，只有有效请求才写入邮箱并发布。
 * @param p_request USB 启动请求。
 * @param p_data 注入参数载荷。
 * @param now_ms 当前毫秒计数。
 * @param b_can_running CAN 正在运行时为 true。
 * @return 成功登记请求时为 true。
 */
static bool
queue_start (usb_control_request_t const * p_request,
             uint8_t const * p_data,
             uint32_t now_ms,
             bool b_can_running)
{
    if (!b_can_running || (0U != p_request->value) || (START_LEN != p_request->length)
        || (NULL == p_data) || (1U < p_data[0]) || (0U != p_data[1])
        || (0U != byte_order_load_le32(&p_data[12])))
    {
        return false;
    }

    inject_request_t request = {
        .frame_sync = (1U == p_data[0]),
        .count = byte_order_load_le16(&p_data[2]),
        .width_ns = byte_order_load_le32(&p_data[4]),
        .delay_ns = byte_order_load_le32(&p_data[8])
    };
    if ((0U == request.count) || (INJECT_COUNT_MAX < request.count)
        || (INJECT_WIDTH_MIN_NS > request.width_ns) || (INJECT_WIDTH_MAX_NS < request.width_ns)
        || (INJECT_DELAY_MAX_NS < request.delay_ns)
        || (!request.frame_sync && ((1U != request.count) || (0U != request.delay_ns))))
    {
        return false;
    }

    unsigned int gate = load_gate();
    if ((PHASE_READY != (gate & GATE_PHASE)) || (0U == unlock_remaining(gate, now_ms)))
    {
        return false;
    }

    bool b_second = (GATE_PIN_FIRST == (gate & GATE_PIN));
    s_requests[b_second ? 1U : 0U] = request;
    gate = (gate & ~(GATE_PHASE | GATE_REQUEST_SLOT)) | PHASE_PENDING;
    gate |= b_second ? GATE_REQUEST_SLOT : 0U;
    atomic_store_explicit(&s_gate, gate, memory_order_release);
    return true;
}

/**
 * @brief 以同一发布点的状态和结果编码应答，待执行时返回新请求的初始计数。
 * @param p_request USB 状态请求。
 * @param[out] p_data 应答缓冲。
 * @param[out] p_length 实际应答长度。
 * @param now_ms 当前毫秒计数。
 * @return 请求有效时为 true。
 */
static bool
reply_status (usb_control_request_t const * p_request,
              uint8_t * p_data,
              uint32_t * p_length,
              uint32_t now_ms)
{
    if (!p_request->device_to_host || (0U != p_request->value)
        || ((0U != p_request->length) && (NULL == p_data)))
    {
        return false;
    }
    if (0U == p_request->length)
    {
        *p_length = 0U;
        return true;
    }

    unsigned int gate = load_gate();
    unsigned int phase = gate & GATE_PHASE;
    uint8_t payload[STATUS_LEN] = { 0U };
    /* 排队与驱动运行在协议中共用状态 2。 */
    payload[0] = (uint8_t)((PHASE_RUNNING == phase) ? PHASE_PENDING : phase);
    payload[1] = (uint8_t)((gate & GATE_REASON) >> REASON_SHIFT);
    byte_order_store_le32(&payload[4], unlock_remaining(gate, now_ms));
    if (PHASE_PENDING == phase)
    {
        unsigned int slot = (0U != (gate & GATE_REQUEST_SLOT)) ? 1U : 0U;
        byte_order_store_le16(&payload[2], s_requests[slot].count);
    }
    else
    {
        inject_result_t const * p_result = &s_results[(0U != (gate & GATE_RESULT_SLOT)) ? 1U : 0U];
        byte_order_store_le16(&payload[2], p_result->remaining);
        byte_order_store_le32(&payload[8], p_result->injected);
        byte_order_store_le32(&payload[12], p_result->missed);
        byte_order_store_le32(&payload[16], p_result->last_ns);
        byte_order_store_le32(&payload[20], p_result->min_ns);
        byte_order_store_le32(&payload[24], p_result->max_ns);
    }

    uint32_t out_len = p_request->length;
    if (STATUS_LEN < out_len)
    {
        out_len = STATUS_LEN;
    }
    memcpy(p_data, payload, out_len);
    *p_length = out_len;
    return true;
}

bool
inject_policy_on_control (usb_control_request_t const * p_request,
                          uint8_t * p_data,
                          uint32_t * p_length,
                          uint32_t now_ms,
                          bool b_can_running)
{
    if ((NULL == p_request) || (NULL == p_length)
        || ((uint8_t)USB_INTERFACE_CONTROL != p_request->interface_number))
    {
        return false;
    }
    if (REQ_STATUS == p_request->request)
    {
        return reply_status(p_request, p_data, p_length, now_ms);
    }
    if (p_request->device_to_host)
    {
        return false;
    }

    switch (p_request->request)
    {
        case REQ_UNLOCK:
            if (!unlock(p_request, p_data, now_ms, b_can_running))
            {
                return false;
            }
            break;
        case REQ_START:
            if (!queue_start(p_request, p_data, now_ms, b_can_running))
            {
                return false;
            }
            break;
        case REQ_LOCK:
            if ((0U != p_request->value) || (0U != p_request->length))
            {
                return false;
            }
            request_lock(LOCK_HOST);
            break;
        default:
            return false;
    }

    *p_length = 0U;
    return true;
}

void
inject_policy_on_link_down (void)
{
    request_lock(LOCK_LINK_DOWN);
}

/**
 * @brief 在未发布的槽读取驱动结果，中断仍可读取上一次完整结果。
 * @param gate 取当前结果槽索引的控制字。
 * @return 可供发布的结果缓冲。
 */
static inject_result_t *
stage_result (unsigned int gate)
{
    inject_result_t * p_result = &s_results[(0U == (gate & GATE_RESULT_SLOT)) ? 1U : 0U];
    inject_get_result(p_result);
    return p_result;
}

/** @brief 先领取停止动作，再撤销输出和更新结果。停机期间新登记的 STOP 仍保留。 */
static void
abort_task (void)
{
    unsigned int gate = atomic_fetch_and_explicit(&s_gate, ~GATE_STOP, memory_order_acq_rel);
    inject_abort();
    (void)stage_result(gate);
    (void)atomic_fetch_xor_explicit(&s_gate, GATE_RESULT_SLOT, memory_order_release);
}

/**
 * @brief 检查 CAN 和截止时间，CAS 失败时按最新续期或上锁状态重查。
 * @param now_ms 当前毫秒计数。
 * @param b_can_running CAN 正在运行时为 true。
 * @return 检查后的控制字。
 */
static unsigned int
check_lock (uint32_t now_ms, bool b_can_running)
{
    unsigned int gate = load_gate();
    for (;;)
    {
        unsigned int reason;
        if (!b_can_running && (LOCK_LINK_DOWN != (gate & (GATE_PHASE | GATE_REASON))))
        {
            reason = LOCK_LINK_DOWN;
        }
        else if (b_can_running && (PHASE_LOCKED != (gate & GATE_PHASE))
                 && (0U == unlock_remaining(gate, now_ms)))
        {
            reason = LOCK_TIMEOUT;
        }
        else
        {
            return gate;
        }

        unsigned int next = locked_gate(gate, reason);
        if (replace_gate(&gate, next))
        {
            return next;
        }
    }
}

/**
 * @brief 领取并启动排队请求。新的上锁优先于已领取请求的驱动拒绝。
 * @param gate 已检查时限、且无待执行 STOP 的控制字。
 * @param bit_time_ns 当前 CAN 标称位时间。
 * @return 驱动已接受任务时为 true。
 */
static bool
start_pending (unsigned int gate, uint32_t bit_time_ns)
{
    bool b_second = (0U != (gate & GATE_REQUEST_SLOT));
    unsigned int pin = b_second ? GATE_PIN_SECOND : GATE_PIN_FIRST;
    unsigned int claimed = gate | pin;
    if (!replace_gate(&gate, claimed))
    {
        return false;
    }

    inject_request_t request = s_requests[b_second ? 1U : 0U];
    request.bit_time_ns = bit_time_ns;
    gate = atomic_fetch_and_explicit(&s_gate, ~GATE_PIN, memory_order_acq_rel);
    if (0U != (gate & GATE_STOP))
    {
        return false;
    }
    if (inject_start(&request))
    {
        return true;
    }

    gate = load_gate();
    while (0U == (gate & GATE_STOP))
    {
        if (replace_gate(&gate, locked_gate(gate, LOCK_DRIVER)))
        {
            break;
        }
    }
    return false;
}

/** @brief 一次发布结果和状态。 @return 存在新登记的 STOP 时为 false。 */
static bool
publish_task_result (void)
{
    unsigned int gate = load_gate();
    if (0U != (gate & GATE_STOP))
    {
        return false;
    }

    inject_result_t const * p_result = stage_result(gate);
    unsigned int phase = p_result->running ? PHASE_RUNNING : PHASE_READY;
    while (0U == (gate & GATE_STOP))
    {
        unsigned int next = ((gate & ~GATE_PHASE) ^ GATE_RESULT_SLOT) | phase;
        if (replace_gate(&gate, next))
        {
            return true;
        }
    }
    return false;
}

void
inject_policy_poll (uint32_t now_ms, bool b_can_running, uint32_t bit_time_ns)
{
    unsigned int gate = check_lock(now_ms, b_can_running);
    if (0U != (gate & GATE_STOP))
    {
        abort_task();
        gate = check_lock(now_ms, b_can_running);
    }
    if (!b_can_running || (0U != (gate & GATE_STOP)))
    {
        return;
    }

    switch (gate & GATE_PHASE)
    {
        case PHASE_PENDING:
            if (!start_pending(gate, bit_time_ns))
            {
                if (0U != (load_gate() & GATE_STOP))
                {
                    abort_task();
                }
                return;
            }
            break;
        case PHASE_RUNNING:
            break;
        default:
            return;
    }

    if (!publish_task_result())
    {
        abort_task();
    }
}

void
inject_policy_lock_now (void)
{
    request_lock(LOCK_LINK_DOWN);
    abort_task();
}

/*** end of file ***/
