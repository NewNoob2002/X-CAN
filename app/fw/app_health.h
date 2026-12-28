#ifndef XCAN_APP_HEALTH_H
#define XCAN_APP_HEALTH_H

#include <stdbool.h>
#include <stdint.h>

#include "watchdog_if.h"

/*
 * can 任务最长等待 100 ms（USB_CAN_LINK_DIAG_PERIOD_MS），system 任务周期 10 ms：
 *  - 喂狗最小间隔 250 ms，最坏实际间隔 ≤ 250 + 100 + 10 = 360 ms，满足 ≤ WATCHDOG_TIMEOUT_MS / 4（1000 ms）。
 *  - can 任务停滞判据 500 ms（最长等待时间的 5 倍），避免正常空闲等待时误判。
 *  - 连续正常 10 秒后清零一次启动失败计数（docs/ARCHITECTURE.md §9）。
 */
#define APP_HEALTH_FEED_INTERVAL_MS 250U
#define APP_HEALTH_CAN_STALL_MS     500U
#define APP_HEALTH_CONFIRM_MS       10000U

_Static_assert((APP_HEALTH_FEED_INTERVAL_MS + APP_HEALTH_CAN_STALL_MS) <= (WATCHDOG_TIMEOUT_MS / 4U),
               "Feed interval and stall threshold must stay within WATCHDOG_TIMEOUT_MS / 4");

typedef struct
{
    uint32_t now_ms;
    uint32_t can_heartbeat;
    bool     clock_fault;
    bool     usb_init_ok;
    bool     usb_init_failed;
    bool     can_init_failed;
} app_health_input_t;

typedef struct
{
    bool feed_watchdog;
    bool confirm_health;
} app_health_action_t;

typedef struct
{
    bool     can_seen;
    uint32_t last_can_heartbeat;
    uint32_t last_can_progress_ms;
    bool     fed_once;
    uint32_t last_fed_heartbeat;
    uint32_t last_feed_ms;
    bool     healthy_window_active;
    uint32_t healthy_start_ms;
    bool     health_confirmed;
} app_health_t;

/** @brief 初始化应用健康与看门狗判定状态。 */
void app_health_init(app_health_t * p_health);

/**
 * @brief 由 system 任务周期调用，根据双任务进展与初始化状态决定是否喂狗及确认健康。
 *        存在时钟、USB 或 CAN 初始化故障时停止喂狗且不确认健康，以便经看门狗复位累计 3 次后进入 Boot 恢复。
 * @param p_health 健康状态实例。
 * @param p_input 本周期采集的输入。
 * @return 本周期应执行的动作。
 */
app_health_action_t app_health_update(app_health_t * p_health,
                                      app_health_input_t const * p_input);

#endif
