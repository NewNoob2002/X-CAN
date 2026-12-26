#ifndef XCAN_LED_POLICY_H
#define XCAN_LED_POLICY_H

#include <stdbool.h>
#include <stdint.h>

/**
 * 健康状态和本周期内的 CAN 活动。
 */
typedef struct
{
    bool clock_fault;
    bool can_error;
    bool rx_activity;
    bool tx_activity;
} led_policy_input_t;

/**
 * 指示灯策略状态，由调用方静态分配。成员仅供实现访问。
 */
typedef struct
{
    uint32_t last_toggle_ms;
    uint32_t last_rx_ms;
    uint32_t last_tx_ms;
    bool     b_status_on;
    bool     b_error_on;
    bool     b_rx_on;
    bool     b_tx_on;
} led_policy_t;

/**
 * @brief 初始化指示灯策略并设置全部指示灯的初始输出。
 *
 * 仅限任务上下文调用。对 LED_CAN_TX、LED_CAN_RX、LED_ERROR 输出灭，
 * 对 LED_STATUS 输出亮以启动 1 Hz、50 % 占空比心跳。
 *
 * @param[out] p_policy 策略状态指针；为 NULL 时忽略。
 * @param now_ms 当前单调递增毫秒时间戳，作为首个心跳半周期的起点。
 */
void led_policy_init (led_policy_t * p_policy, uint32_t now_ms);

/**
 * @brief 根据单调毫秒时间戳与健康输入更新指示灯输出。
 *
 * 仅限任务上下文调用，且仅在目标灯状态变化时调用 led_set。
 * 支持 uint32_t 时间戳自然回绕与非均匀调用间隔。
 *
 * @param[in,out] p_policy 策略状态指针；为 NULL 时忽略。
 * @param now_ms 当前单调递增毫秒时间戳。
 * @param p_input 健康输入指针；为 NULL 时忽略。
 */
void led_policy_update (led_policy_t * p_policy,
                        uint32_t now_ms,
                        led_policy_input_t const * p_input);

#endif /* XCAN_LED_POLICY_H */

/*** end of file ***/
