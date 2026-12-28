/*
 * 同一 CAN 所有者任务处理 USB 双向数据、启停与诊断，避免 can_start 与 can_receive 并发。
 */
#include "can_task.h"

#include <stdatomic.h>
#include <string.h>

#include "boot_handoff_if.h"
#include "can_if.h"
#include "ctrl_proto.h"
#include "fdcan.h"
#include "gs_usb.h"
#include "inject.h"
#include "inject_policy.h"
#include "osal_if.h"
#include "startup.h"
#include "usb_can_link.h"
#include "usb_cherry.h"
#include "usb_if.h"
#include "version.h"

/* ENTER_BOOT：等 EP0 IN 状态阶段结束（带上限）、短暂稳态与 SE0 脱离，总计远低于 500 ms。 */
#define ENTER_BOOT_STATUS_TIMEOUT_MS 200U
#define ENTER_BOOT_SETTLE_MS         10U
#define ENTER_BOOT_DETACH_MS         20U

#define CTRL_REQ_INJECT_FIRST        0x20U
#define CTRL_REQ_INJECT_LOCK         0x22U
#define CTRL_REQ_INJECT_STATUS       0x23U
#define INJECT_STATE_RUNNING         2U
#define NS_PER_SECOND                1000000000ULL

static gs_usb_t s_gs;
static usb_can_link_t s_link;
static ctrl_proto_info_t s_info; /* 创建任务后不再改变 */
static bool s_usb_enabled;

/* system 任务写、USB 中断读；各字段独立，无需整体一致。 */
static _Atomic uint32_t s_uptime_ms;
static _Atomic uint32_t s_log_dropped;
static atomic_bool s_termination_on;

/* USB 中断与本任务写、system 任务读。 */
static atomic_bool s_usb_ready;
static atomic_bool s_usb_init_ok;
static atomic_bool s_usb_init_failed;
static atomic_bool s_can_init_failed;
static atomic_bool s_can_inject_ready;
static atomic_bool s_enter_boot_requested;
static _Atomic uint32_t s_usb_changes;
static _Atomic uint32_t s_heartbeat;

_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_ACTIVE == (uint32_t)CAN_STATE_ERROR_ACTIVE, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_WARNING == (uint32_t)CAN_STATE_ERROR_WARNING, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_PASSIVE == (uint32_t)CAN_STATE_ERROR_PASSIVE, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_BUS_OFF == (uint32_t)CAN_STATE_BUS_OFF, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_STOPPED == (uint32_t)CAN_STATE_STOPPED, "state");

static void collect_status(ctrl_proto_status_t * p_status)
{
    can_status_t can;
    can_get_status(&can);

    *p_status = (ctrl_proto_status_t){
        .uptime_ms = atomic_load(&s_uptime_ms),
        .b_termination_on = atomic_load(&s_termination_on),
        .b_clock_fault = false, /* 时钟降级时 USB 不启动，能应答即说明时钟正常 */
        .can_state = (uint8_t)can.state,
        .can_rx_dropped = can.rx_dropped,
        .usb_rx_rejected = gs_usb_rejected_frame_count(&s_gs),
        .log_dropped = atomic_load(&s_log_dropped),
    };
}

/** @brief 拼接周期统计与应答时的控制器状态。 @param p_diag 输出。 */
static void collect_can_diag(ctrl_proto_can_diag_t * p_diag)
{
    can_status_t can;
    can_diag_stats_t stats;
    can_get_status(&can);
    usb_can_link_diag_stats(&s_link, &stats);
    *p_diag = (ctrl_proto_can_diag_t){
        .can_state = (uint8_t)can.state,
        .bus_load_permille = stats.bus_load_permille,
        .tx_errors = can.tx_errors,
        .rx_errors = can.rx_errors,
        .rx_dropped = can.rx_dropped,
        .tx_failed = can.tx_failed,
        .bus_off_count = can.bus_off_count,
        .err_stuff = can.protocol_errors[CAN_ERROR_STUFF],
        .err_form = can.protocol_errors[CAN_ERROR_FORM],
        .err_ack = can.protocol_errors[CAN_ERROR_ACK],
        .err_bit_recessive = can.protocol_errors[CAN_ERROR_BIT_RECESSIVE],
        .err_bit_dominant = can.protocol_errors[CAN_ERROR_BIT_DOMINANT],
        .err_crc = can.protocol_errors[CAN_ERROR_CRC],
        .rx_frames = stats.rx_frames,
        .tx_frames = stats.tx_frames,
        .rx_fps = stats.rx_fps,
        .tx_fps = stats.tx_fps,
    };
}

static bool on_control(usb_control_request_t const * p_request, uint8_t * p_data,
                       uint32_t * p_length)
{
    if (p_request->interface_number == (uint8_t)USB_INTERFACE_CAN)
    {
        /* 停止请求发布后，只有重新配置或唤醒的 USB 会话可以登记启动。 */
        if (!atomic_load(&s_usb_ready))
        {
            return false;
        }
        bool const accepted = gs_usb_on_control(&s_gs, p_request, p_data, p_length);

        if (accepted && !p_request->device_to_host)
        {
            osal_notify_from_isr(OSAL_TASK_CAN); /* 可能登记了启停请求 */
        }
        return accepted;
    }

    if ((p_request->request >= CTRL_REQ_INJECT_FIRST) && (p_request->request <= CTRL_REQ_INJECT_STATUS))
    {
        bool const can_ready = atomic_load(&s_can_inject_ready);
        bool const accepted = inject_policy_on_control(p_request, p_data, p_length,
                                                       osal_uptime_ms_from_isr(), can_ready);
        if (accepted)
        {
            if (p_request->request == CTRL_REQ_INJECT_LOCK)
            {
                /* 中断内立即撤防硬件输出，再由 CAN 任务收尾并发布最终快照。 */
                inject_abort();
                osal_notify_from_isr(OSAL_TASK_CAN);
            }
            else if (!p_request->device_to_host
                     || ((p_request->request == CTRL_REQ_INJECT_STATUS) && (*p_length >= 1U)
                         && (p_data[0] == INJECT_STATE_RUNNING)))
            {
                osal_notify_from_isr(OSAL_TASK_CAN);
            }
        }
        return accepted;
    }
    if (p_request->request == CTRL_PROTO_REQ_ENTER_BOOT)
    {
        bool const accepted = ctrl_proto_on_control(p_request, p_data, p_length, &s_info, NULL, NULL);
        if (accepted)
        {
            /* 中断中只登记请求，交由 CAN 所有者任务在 USB 状态阶段完成后有序停机复位。 */
            atomic_store(&s_enter_boot_requested, true);
            osal_notify_from_isr(OSAL_TASK_CAN);
        }
        return accepted;
    }
    if (p_request->request == CTRL_PROTO_REQ_GET_CAN_DIAG)
    {
        ctrl_proto_can_diag_t diag;
        collect_can_diag(&diag);
        return ctrl_proto_on_control(p_request, p_data, p_length, &s_info, NULL, &diag);
    }
    if (p_request->request == CTRL_PROTO_REQ_GET_STATUS)
    {
        ctrl_proto_status_t status;
        collect_status(&status);
        return ctrl_proto_on_control(p_request, p_data, p_length, &s_info, &status, NULL);
    }
    return ctrl_proto_on_control(p_request, p_data, p_length, &s_info, NULL, NULL);
}

static void on_ready(bool ready)
{
    if (!ready)
    {
        atomic_store(&s_can_inject_ready, false);
        inject_policy_on_link_down();
        inject_abort();
    }
    usb_can_link_on_ready(&s_link, ready);
    atomic_store(&s_usb_ready, ready);
    (void)atomic_fetch_add(&s_usb_changes, 1U);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

static void on_bulk_received(uint32_t length)
{
    usb_can_link_on_bulk_received(&s_link, length);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

static void on_bulk_sent(void)
{
    usb_can_link_on_bulk_sent(&s_link);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

/** @brief FDCAN ISR 已发布事件或释放发送空间。 */
static void on_can_event(void)
{
    osal_notify_from_isr(OSAL_TASK_CAN);
}

/** @brief 阻塞等待指定毫秒数，忽略期间到达的异步通知提前唤醒。 */
static void wait_ms(uint32_t duration_ms)
{
    uint32_t const start_ms = osal_uptime_ms();
    for (;;)
    {
        uint32_t const elapsed = osal_uptime_ms() - start_ms;
        if (elapsed >= duration_ms)
        {
            return;
        }
        osal_notify_wait(duration_ms - elapsed);
    }
}

/** @brief 响应 ENTER_BOOT：先等 USB 状态阶段完成，再停 CAN/待机，登记后系统复位。 */
static _Noreturn void enter_boot_and_reset(void)
{
    uint32_t const start_ms = osal_uptime_ms();
    while (usb_cherry_ep0_status_pending()
           && ((uint32_t)(osal_uptime_ms() - start_ms) < ENTER_BOOT_STATUS_TIMEOUT_MS))
    {
        osal_notify_wait(1U);
    }
    wait_ms(ENTER_BOOT_SETTLE_MS);

    atomic_store(&s_can_inject_ready, false);
    inject_policy_lock_now();
    can_stop();
    usb_cherry_disconnect();
    wait_ms(ENTER_BOOT_DETACH_MS);

    /* 临界区内登记交接，避免与 system 任务的 boot_handoff_set_failures(0) 竞态。 */
    osal_critical_enter();
    boot_handoff_request_boot();
    platform_system_reset();
}

/** @brief 计算当前生效标称位时间（ns）；CAN 未就绪或处于内部回环时返回 0。 */
static bool current_inject_bus_state(uint32_t * p_bit_time_ns)
{
    can_config_t config;
    can_status_t status;
    can_get_status(&status);
    if (!gs_usb_active_config(&s_gs, &config) || ((config.modes & CAN_MODE_LOOPBACK) != 0U)
        || (status.state == CAN_STATE_STOPPED) || (status.state == CAN_STATE_BUS_OFF))
    {
        *p_bit_time_ns = 0U;
        return false;
    }

    uint32_t const clock_hz = can_capabilities()->clock_hz;
    can_timing_t const * const p_nom = &config.nominal;
    uint32_t const tq = 1U + p_nom->prop_seg + p_nom->phase_seg1 + p_nom->phase_seg2;
    uint64_t const bit_clocks = (uint64_t)p_nom->brp * (uint64_t)tq;
    if ((clock_hz == 0U) || (bit_clocks == 0U))
    {
        *p_bit_time_ns = 0U;
        return false;
    }
    *p_bit_time_ns = (uint32_t)(((bit_clocks * NS_PER_SECOND) + ((uint64_t)clock_hz / 2ULL)) / (uint64_t)clock_hz);
    return true;
}

static void can_task(void * p_argument)
{
    static usb_callbacks_t const callbacks = {
        .on_control = on_control,
        .on_ready = on_ready,
        .on_bulk_received = on_bulk_received,
        .on_bulk_sent = on_bulk_sent,
    };

    (void)p_argument;

    /* 先初始化 CAN，再允许 USB 中断登记请求。失去 CAN 时 USB 仍提供诊断。 */
    if (!can_init(on_can_event))
    {
        atomic_store(&s_can_init_failed, true);
    }
    if (s_usb_enabled)
    {
        if (usb_init(&callbacks))
        {
            atomic_store(&s_usb_init_ok, true);
        }
        else
        {
            atomic_store(&s_usb_init_failed, true);
        }
    }

    for (;;)
    {
        (void)atomic_fetch_add(&s_heartbeat, 1U);
        if (atomic_load(&s_enter_boot_requested))
        {
            enter_boot_and_reset();
        }
        fdcan_service_bus_off();
        uint32_t const wait_ms = usb_can_link_step(&s_link);

        uint32_t bit_time_ns = 0U;
        bool const inject_ready = atomic_load(&s_usb_ready) && current_inject_bus_state(&bit_time_ns);
        atomic_store(&s_can_inject_ready, inject_ready);
        inject_policy_poll(osal_uptime_ms(), inject_ready, bit_time_ns);

        osal_notify_wait(wait_ms);
    }
}

void can_task_create(uint32_t const p_unique_id[3], bool usb_enabled)
{
    s_info = (ctrl_proto_info_t){
        .fw_major = XCAN_FW_VERSION_MAJOR,
        .fw_minor = XCAN_FW_VERSION_MINOR,
        .fw_patch = XCAN_FW_VERSION_PATCH,
        .hw_revision = XCAN_HW_REVISION,
        .capabilities = CTRL_PROTO_CAP_ENTER_BOOT | CTRL_PROTO_CAP_INJECT | CTRL_PROTO_CAP_CAN_DIAG,
    };
    _Static_assert(sizeof(s_info.device_id) == 3U * sizeof(uint32_t), "device id length");
    (void)memcpy(s_info.device_id, p_unique_id, sizeof(s_info.device_id));
    s_usb_enabled = usb_enabled;

    gs_usb_init(&s_gs);
    usb_can_link_init(&s_link, &s_gs);
    osal_task_create(OSAL_TASK_CAN, can_task);
}

void can_task_publish_health(can_task_health_t const * p_health)
{
    atomic_store(&s_uptime_ms, p_health->uptime_ms);
    atomic_store(&s_log_dropped, p_health->log_dropped);
    atomic_store(&s_termination_on, p_health->termination_on);
}

void can_task_usb_state(can_task_usb_state_t * p_state)
{
    p_state->changes = atomic_load(&s_usb_changes);
    p_state->ready = atomic_load(&s_usb_ready);
    p_state->init_ok = atomic_load(&s_usb_init_ok);
    p_state->init_failed = atomic_load(&s_usb_init_failed);
}

bool can_task_init_failed(void)
{
    return atomic_load(&s_can_init_failed);
}

void can_task_take_activity(bool * p_rx, bool * p_tx)
{
    usb_can_link_take_activity(&s_link, p_rx, p_tx);
}

uint32_t can_task_heartbeat(void)
{
    return atomic_load(&s_heartbeat);
}
