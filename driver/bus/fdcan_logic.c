#include "fdcan_logic.h"

#include <stddef.h>

#include "can_fdcan_limits.h"

#define RING_MASK (FDCAN_EVENT_CAPACITY - 1U)
#define NOMINAL_MIN_RATE 125000U
#define NOMINAL_MAX_RATE 1000000U
#define DATA_MAX_RATE 8000000U

/* RM0440 §44.3.8–§44.3.10：元素使用 32 位字，每个数据字低字节在先。 */
#define ELEMENT_ESI (1U << 31U)
#define ELEMENT_XTD (1U << 30U)
#define ELEMENT_RTR (1U << 29U)
#define ELEMENT_ID_MASK 0x1FFFFFFFU
#define ELEMENT_STD_SHIFT 18U
#define ELEMENT_EFC (1U << 23U)
#define ELEMENT_FDF (1U << 21U)
#define ELEMENT_BRS (1U << 20U)
#define ELEMENT_DLC_SHIFT 16U
#define ELEMENT_DLC_MASK 0xFU

_Static_assert((FDCAN_EVENT_CAPACITY & RING_MASK) == 0U, "event capacity must be a power of two");
_Static_assert(sizeof(can_event_t) == 84U, "CAN event layout changed");
_Static_assert((ATOMIC_INT_LOCK_FREE == 2) && (sizeof(unsigned int) == sizeof(uint32_t)),
               "event indices must be lock-free 32-bit atomics");

static can_timing_limits_t const s_nominal_limits = CAN_FDCAN_NOMINAL_LIMITS;
static can_timing_limits_t const s_data_limits = CAN_FDCAN_DATA_LIMITS;
static uint8_t const s_dlc_length[] = { 0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64 };

void fdcan_ring_reset(fdcan_ring_t * p_ring)
{
    atomic_store_explicit(&p_ring->head, 0U, memory_order_relaxed);
    atomic_store_explicit(&p_ring->tail, 0U, memory_order_relaxed);
}

bool fdcan_ring_can_reserve_tx(fdcan_ring_t const * p_ring, uint32_t in_flight)
{
    /* 所有者任务已屏蔽生产者。保留状态变化的余量，且在途请求各有一席。 */
    uint32_t const head = atomic_load_explicit(&p_ring->head, memory_order_acquire);
    uint32_t const tail = atomic_load_explicit(&p_ring->tail, memory_order_relaxed);
    return ((head - tail) + in_flight) < (FDCAN_EVENT_CAPACITY - FDCAN_STATE_RESERVE);
}

can_event_t * fdcan_ring_claim(fdcan_ring_t * p_ring, uint32_t limit)
{
    uint32_t const head = atomic_load_explicit(&p_ring->head, memory_order_relaxed);
    uint32_t const tail = atomic_load_explicit(&p_ring->tail, memory_order_acquire);
    return ((head - tail) < limit) ? &p_ring->events[head & RING_MASK] : NULL;
}

void fdcan_ring_publish(fdcan_ring_t * p_ring)
{
    /* 槽位先写完再发布。消费端 acquire head 后才读槽位。 */
    uint32_t const head = atomic_load_explicit(&p_ring->head, memory_order_relaxed);
    atomic_store_explicit(&p_ring->head, head + 1U, memory_order_release);
}

bool fdcan_ring_pop(fdcan_ring_t * p_ring, can_event_t * p_event)
{
    uint32_t const tail = atomic_load_explicit(&p_ring->tail, memory_order_relaxed);
    uint32_t const head = atomic_load_explicit(&p_ring->head, memory_order_acquire);
    if (tail == head)
    {
        return false;
    }
    *p_event = p_ring->events[tail & RING_MASK];
    /* 槽位先读完再释放。生产端 acquire tail 后才可覆盖。 */
    atomic_store_explicit(&p_ring->tail, tail + 1U, memory_order_release);
    return true;
}

/** @brief 复核时序字段。 @param p_timing 请求时序。 @param p_limits 能力表。
 *  @return 是否可编程。 */
static bool timing_fits(can_timing_t const * p_timing, can_timing_limits_t const * p_limits)
{
    if ((p_timing->prop_seg > p_limits->tseg1_max) || (p_timing->phase_seg1 > p_limits->tseg1_max))
    {
        return false;
    }
    uint32_t const tseg1 = p_timing->prop_seg + p_timing->phase_seg1;
    return (tseg1 >= p_limits->tseg1_min) && (tseg1 <= p_limits->tseg1_max)
        && (p_timing->phase_seg2 >= p_limits->tseg2_min) && (p_timing->phase_seg2 <= p_limits->tseg2_max)
        && (p_timing->sjw >= 1U) && (p_timing->sjw <= p_limits->sjw_max)
        && (p_timing->sjw <= p_timing->phase_seg2)
        && (p_timing->brp >= p_limits->brp_min) && (p_timing->brp <= p_limits->brp_max);
}

/** @brief 以 FDCAN 内核时钟周期表示位时间。 @param p_timing 已验证时序。
 *  @return 每位的内核周期数。 */
static uint32_t bit_clocks(can_timing_t const * p_timing)
{
    return p_timing->brp * (1U + p_timing->prop_seg + p_timing->phase_seg1 + p_timing->phase_seg2);
}

bool fdcan_validate_config(can_config_t const * p_config, uint32_t * p_tdco)
{
    uint32_t const incompatible_modes = CAN_MODE_LISTEN_ONLY | CAN_MODE_LOOPBACK;
    if ((p_config == NULL) || ((p_config->modes & ~FDCAN_MODE_MASK) != 0U)
        || ((p_config->modes & incompatible_modes) == incompatible_modes)
        || !timing_fits(&p_config->nominal, &s_nominal_limits))
    {
        return false;
    }

    /* 架构 §1 的额定范围也确保帧的 SOF 到读取消息 RAM 小于一个时间戳周期。 */
    uint32_t const nominal_clocks = bit_clocks(&p_config->nominal);
    if ((nominal_clocks < (CAN_FDCAN_CLOCK_HZ / NOMINAL_MAX_RATE))
        || (nominal_clocks > (CAN_FDCAN_CLOCK_HZ / NOMINAL_MIN_RATE)))
    {
        return false;
    }

    *p_tdco = 0U;
    if ((p_config->modes & CAN_MODE_FD) != 0U)
    {
        can_timing_t const * p_data = &p_config->data;
        if (!timing_fits(p_data, &s_data_limits))
        {
            return false;
        }
        /* RM0440 §44.4.3：数据速率不得低于仲裁段。架构 §8 的上限为 8 Mbit/s。 */
        uint32_t const data_clocks = bit_clocks(p_data);
        if ((data_clocks > nominal_clocks) || (data_clocks < (CAN_FDCAN_CLOCK_HZ / DATA_MAX_RATE)))
        {
            return false;
        }
        if (data_clocks < (CAN_FDCAN_CLOCK_HZ / NOMINAL_MAX_RATE))
        {
            if (p_data->brp > 2U)
            {
                /* Bosch M_CAN Rev. 3.3.1 §2.3.4：TDC=1 仅允许 DBRP 编程为 0 或 1。 */
                return false;
            }
            /* RM0440 §44.3.4、§44.4.14：SSP 为实测环路延时加数据采样点偏移，单位 mtq。 */
            *p_tdco = (1U + p_data->prop_seg + p_data->phase_seg1) * p_data->brp;
        }
    }
    return true;
}

bool fdcan_tx_dlc(can_frame_t const * p_frame, uint32_t modes, uint32_t * p_dlc)
{
    uint32_t const legal_flags = CAN_FRAME_EXTENDED | CAN_FRAME_REMOTE | CAN_FRAME_FD
                               | CAN_FRAME_BRS | CAN_FRAME_ESI;
    if ((p_frame == NULL) || ((p_frame->flags & ~legal_flags) != 0U)
        || (p_frame->id > (((p_frame->flags & CAN_FRAME_EXTENDED) != 0U) ? ELEMENT_ID_MASK : 0x7FFU)))
    {
        return false;
    }
    if ((p_frame->flags & CAN_FRAME_FD) == 0U)
    {
        if ((p_frame->length > 8U) || ((p_frame->flags & (CAN_FRAME_BRS | CAN_FRAME_ESI)) != 0U))
        {
            return false;
        }
    }
    else if (((modes & CAN_MODE_FD) == 0U) || ((p_frame->flags & CAN_FRAME_REMOTE) != 0U))
    {
        return false;
    }

    if (p_frame->length <= 8U)
    {
        *p_dlc = p_frame->length;
        return true;
    }
    for (uint32_t dlc = 9U; dlc < sizeof(s_dlc_length); ++dlc)
    {
        if (s_dlc_length[dlc] == p_frame->length)
        {
            *p_dlc = dlc;
            return true;
        }
    }
    return false;
}

void fdcan_encode_frame(volatile uint32_t * p_element, can_frame_t const * p_frame,
                        uint32_t dlc, uint8_t marker)
{
    uint32_t const flags = p_frame->flags;
    uint32_t const identifier = ((flags & CAN_FRAME_EXTENDED) != 0U)
                              ? (ELEMENT_XTD | p_frame->id) : (p_frame->id << ELEMENT_STD_SHIFT);
    p_element[0] = identifier | (((flags & CAN_FRAME_REMOTE) != 0U) ? ELEMENT_RTR : 0U)
                 | (((flags & CAN_FRAME_ESI) != 0U) ? ELEMENT_ESI : 0U);
    p_element[1] = ((uint32_t)marker << FDCAN_ELEMENT_MARKER_SHIFT) | ELEMENT_EFC
                 | (((flags & CAN_FRAME_FD) != 0U) ? ELEMENT_FDF : 0U)
                 | (((flags & CAN_FRAME_BRS) != 0U) ? ELEMENT_BRS : 0U) | (dlc << ELEMENT_DLC_SHIFT);

    if ((flags & CAN_FRAME_REMOTE) == 0U)
    {
        uint32_t offset = 0U;
        volatile uint32_t * p_word = &p_element[2];
        for (; (offset + 4U) <= p_frame->length; offset += 4U)
        {
            *p_word = (uint32_t)p_frame->data[offset]
                    | ((uint32_t)p_frame->data[offset + 1U] << 8U)
                    | ((uint32_t)p_frame->data[offset + 2U] << 16U)
                    | ((uint32_t)p_frame->data[offset + 3U] << 24U);
            ++p_word;
        }
        if (offset < p_frame->length)
        {
            uint32_t word = 0U;
            for (uint32_t byte = 0U; (offset + byte) < p_frame->length; ++byte)
            {
                word |= (uint32_t)p_frame->data[offset + byte] << (8U * byte);
            }
            *p_word = word;
        }
    }
}

uint16_t fdcan_decode_frame(volatile uint32_t const * p_element, can_frame_t * p_frame)
{
    uint32_t const first = p_element[0];
    uint32_t const second = p_element[1];
    uint32_t const dlc = (second >> ELEMENT_DLC_SHIFT) & ELEMENT_DLC_MASK;
    bool const extended = (first & ELEMENT_XTD) != 0U;
    bool const fd = (second & ELEMENT_FDF) != 0U;
    bool const remote = !fd && ((first & ELEMENT_RTR) != 0U);
    uint32_t flags = extended ? CAN_FRAME_EXTENDED : 0U;
    if (fd)
    {
        flags |= CAN_FRAME_FD | (((first & ELEMENT_ESI) != 0U) ? CAN_FRAME_ESI : 0U)
              | (((second & ELEMENT_BRS) != 0U) ? CAN_FRAME_BRS : 0U);
    }
    else if (remote)
    {
        flags |= CAN_FRAME_REMOTE;
    }
    p_frame->id = (first & ELEMENT_ID_MASK) >> (extended ? 0U : ELEMENT_STD_SHIFT);
    p_frame->flags = (uint8_t)flags;
    p_frame->length = fd ? s_dlc_length[dlc] : (uint8_t)((dlc > 8U) ? 8U : dlc);

    if (!remote)
    {
        uint32_t offset = 0U;
        volatile uint32_t const * p_word = &p_element[2];
        /* 满载 FD 以整字读取消息 RAM，经典帧的尾部不越过 DLC。 */
        for (; (offset + 4U) <= p_frame->length; offset += 4U)
        {
            uint32_t const word = *p_word;
            ++p_word;
            p_frame->data[offset] = (uint8_t)word;
            p_frame->data[offset + 1U] = (uint8_t)(word >> 8U);
            p_frame->data[offset + 2U] = (uint8_t)(word >> 16U);
            p_frame->data[offset + 3U] = (uint8_t)(word >> 24U);
        }
        if (offset < p_frame->length)
        {
            uint32_t word = *p_word;
            for (; offset < p_frame->length; ++offset)
            {
                p_frame->data[offset] = (uint8_t)word;
                word >>= 8U;
            }
        }
    }
    return (uint16_t)second;
}

uint32_t fdcan_extend_timestamp(uint32_t now, uint16_t captured)
{
    return now - (uint16_t)(now - captured);
}

can_error_type_t fdcan_decode_lec(uint32_t code)
{
    /* RM0440 §44.4.13：7 表示上次读取后无更新。 */
    static can_error_type_t const types[] = {
        CAN_ERROR_NONE, CAN_ERROR_STUFF, CAN_ERROR_FORM, CAN_ERROR_ACK,
        CAN_ERROR_BIT_RECESSIVE, CAN_ERROR_BIT_DOMINANT, CAN_ERROR_CRC, CAN_ERROR_NONE
    };
    return types[code & 7U];
}

uint32_t fdcan_dar_failed(uint32_t adding, uint32_t cancelled, uint32_t occurred)
{
    /* RM0440 §44.3.4、§44.4.29–32：成功可同时置 CF 与 TO；TXBAR 尚待处理时 CF 可能仍为旧值。 */
    return cancelled & ~(occurred | adding);
}
