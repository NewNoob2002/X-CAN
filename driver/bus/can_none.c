/* M2 的 Debug/Release 没有 CAN 后端：available 为 false，gs_usb 拒绝启动。M3 由 FDCAN 驱动替换。 */
#include "can_if.h"

#include <stddef.h>

#include "can_fdcan_limits.h"

static can_capabilities_t const s_capabilities = {
    .available = false,
    .modes = 0U,
    .clock_hz = CAN_FDCAN_CLOCK_HZ,
    .nominal = CAN_FDCAN_NOMINAL_LIMITS,
    .data = CAN_FDCAN_DATA_LIMITS,
};

can_capabilities_t const * can_capabilities(void)
{
    return &s_capabilities;
}

bool can_start(can_config_t const * p_config)
{
    (void)p_config;
    return false;
}

void can_stop(void)
{
}

bool can_send(can_frame_t const * p_frame, uint32_t tag)
{
    (void)p_frame;
    (void)tag;
    return false;
}

bool can_receive(can_event_t * p_event)
{
    (void)p_event;
    return false;
}

void can_get_status(can_status_t * p_status)
{
    if (p_status != NULL)
    {
        *p_status = (can_status_t){ .state = CAN_STATE_STOPPED };
    }
}
