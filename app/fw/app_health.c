#include "app_health.h"

#include <string.h>

void app_health_init(app_health_t * p_health)
{
    (void)memset(p_health, 0, sizeof(*p_health));
}

app_health_action_t app_health_update(app_health_t * p_health,
                                      app_health_input_t const * p_input)
{
    app_health_action_t action = { .feed_watchdog = false, .confirm_health = false };

    if (p_input->can_heartbeat != p_health->last_can_heartbeat)
    {
        p_health->can_seen = true;
        p_health->last_can_heartbeat = p_input->can_heartbeat;
        p_health->last_can_progress_ms = p_input->now_ms;
    }

    bool const can_alive = p_health->can_seen
                        && ((uint32_t)(p_input->now_ms - p_health->last_can_progress_ms)
                            <= APP_HEALTH_CAN_STALL_MS);
    bool const init_fault = p_input->clock_fault || p_input->usb_init_failed
                         || p_input->can_init_failed;
    if (init_fault)
    {
        /* 存在关键初始化故障时不喂狗也不确认健康，由看门狗复位累计失败次数进入 Boot 恢复。 */
        p_health->healthy_window_active = false;
        return action;
    }

    /* 仅当 system 任务（本调用）与 can 任务均有新进展且满足节流间隔时才喂狗。 */
    bool const can_advanced = p_health->can_seen
                           && (!p_health->fed_once
                               || (p_input->can_heartbeat != p_health->last_fed_heartbeat));
    bool const interval_due = !p_health->fed_once
                           || ((uint32_t)(p_input->now_ms - p_health->last_feed_ms)
                               >= APP_HEALTH_FEED_INTERVAL_MS);
    if (can_alive && can_advanced && interval_due)
    {
        action.feed_watchdog = true;
        p_health->fed_once = true;
        p_health->last_fed_heartbeat = p_input->can_heartbeat;
        p_health->last_feed_ms = p_input->now_ms;
    }

    bool const healthy = p_input->usb_init_ok && can_alive;
    if (!healthy)
    {
        p_health->healthy_window_active = false;
    }
    else if (!p_health->health_confirmed)
    {
        if (!p_health->healthy_window_active)
        {
            p_health->healthy_window_active = true;
            p_health->healthy_start_ms = p_input->now_ms;
        }
        else if ((uint32_t)(p_input->now_ms - p_health->healthy_start_ms)
                 >= APP_HEALTH_CONFIRM_MS)
        {
            p_health->health_confirmed = true;
            action.confirm_health = true;
        }
    }

    return action;
}
