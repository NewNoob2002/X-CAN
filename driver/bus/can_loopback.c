/*
 * 仅开发用的软件回环 CAN 后端（只链接进 DevApp）：不访问 FDCAN、收发器和引脚，
 * 用于在没有总线的情况下联调 USB 与 gs_usb。
 */
#include "can_if.h"

#include <stdatomic.h>
#include <stddef.h>

#include "can_fdcan_limits.h"

/* 必须为 2 的幂；每帧占两个事件。 */
#define EVENT_CAPACITY 8U

_Static_assert((EVENT_CAPACITY & (EVENT_CAPACITY - 1U)) == 0U, "event queue capacity");

static can_capabilities_t const s_capabilities = {
    .available = true,
    .modes = CAN_MODE_LOOPBACK | CAN_MODE_FD,
    .clock_hz = CAN_FDCAN_CLOCK_HZ,
    .nominal = CAN_FDCAN_NOMINAL_LIMITS,
    .data = CAN_FDCAN_DATA_LIMITS,
};

/* 队列只由 CAN 所有者任务访问；运行标志还会在中断中被读取。 */
static can_event_t s_events[EVENT_CAPACITY];
static uint32_t s_head;
static uint32_t s_tail;
static atomic_bool s_running;

static bool timing_fits(can_timing_t const * p_timing, can_timing_limits_t const * p_limits)
{
    uint64_t const tseg1 = (uint64_t)p_timing->prop_seg + p_timing->phase_seg1;

    return (tseg1 >= p_limits->tseg1_min) && (tseg1 <= p_limits->tseg1_max)
           && (p_timing->phase_seg2 >= p_limits->tseg2_min)
           && (p_timing->phase_seg2 <= p_limits->tseg2_max)
           && (p_timing->sjw >= 1U) && (p_timing->sjw <= p_limits->sjw_max)
           && (p_timing->sjw <= p_timing->phase_seg2)
           && (p_timing->brp >= p_limits->brp_min) && (p_timing->brp <= p_limits->brp_max);
}

can_capabilities_t const * can_capabilities(void)
{
    return &s_capabilities;
}

bool can_start(can_config_t const * p_config)
{
    can_stop();

    /* 没有总线能力：未要求回环时必须失败。 */
    if ((p_config == NULL) || ((p_config->modes & CAN_MODE_LOOPBACK) == 0U)
        || ((p_config->modes & ~s_capabilities.modes) != 0U)
        || !timing_fits(&p_config->nominal, &s_capabilities.nominal)
        || (((p_config->modes & CAN_MODE_FD) != 0U)
            && !timing_fits(&p_config->data, &s_capabilities.data)))
    {
        return false;
    }

    atomic_store(&s_running, true);
    return true;
}

void can_stop(void)
{
    atomic_store(&s_running, false);
    s_head = 0U;
    s_tail = 0U;
}

bool can_send(can_frame_t const * p_frame, uint32_t tag)
{
    if ((p_frame == NULL) || !atomic_load(&s_running)
        || ((EVENT_CAPACITY - (s_head - s_tail)) < 2U))
    {
        return false;
    }

    can_event_t event = {
        .type = CAN_EVENT_SENT,
        .tag = tag,
        .timestamp_us = can_timestamp_us(),
        .frame = *p_frame,
    };
    s_events[s_head++ % EVENT_CAPACITY] = event;
    event.type = CAN_EVENT_RECEIVED;
    event.tag = 0U;
    s_events[s_head++ % EVENT_CAPACITY] = event;
    return true;
}

bool can_receive(can_event_t * p_event)
{
    if ((p_event == NULL) || (s_head == s_tail))
    {
        return false;
    }

    *p_event = s_events[s_tail++ % EVENT_CAPACITY];
    return true;
}

void can_get_status(can_status_t * p_status)
{
    if (p_status != NULL)
    {
        /* 队列满时 can_send() 直接拒绝，不会丢接收事件。 */
        *p_status = (can_status_t){
            .state = atomic_load(&s_running) ? CAN_STATE_ERROR_ACTIVE : CAN_STATE_STOPPED,
        };
    }
}
