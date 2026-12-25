#include "led_policy.h"

#include "led_if.h"

#include <stddef.h>

/* 1 Hz、50 % 占空比对应半周期 500 ms。 */
static uint32_t const LED_POLICY_HALF_PERIOD_MS = 500U;

void
led_policy_init (led_policy_t * p_policy, uint32_t now_ms)
{
    if (NULL != p_policy)
    {
        p_policy->last_toggle_ms = now_ms;
        p_policy->b_status_on    = true;
        p_policy->b_error_on     = false;

        /* 初始化时对每盏灯各输出一次，确定上电后的已知状态。 */
        led_set(LED_CAN_TX, false);
        led_set(LED_CAN_RX, false);
        led_set(LED_STATUS, p_policy->b_status_on);
        led_set(LED_ERROR, p_policy->b_error_on);
    }
}

/**
 * @brief 按 500 ms 半周期推进状态灯心跳并在翻转时更新输出。
 *
 * @param[in,out] p_policy 非空策略状态指针。
 * @param now_ms 当前单调递增毫秒时间戳。
 */
static void
update_status_led (led_policy_t * p_policy, uint32_t now_ms)
{
    /* 无符号差值在 uint32_t 回绕时仍准确，前提是调用间隔小于 2^32 ms。 */
    uint32_t elapsed = now_ms - p_policy->last_toggle_ms;

    if (elapsed >= LED_POLICY_HALF_PERIOD_MS)
    {
        uint32_t half_periods = elapsed / LED_POLICY_HALF_PERIOD_MS;

        /* 按整半周期推进锚点，避免非均匀间隔累积漂移且跨 2^32 无跳变。 */
        p_policy->last_toggle_ms += half_periods
                                    * LED_POLICY_HALF_PERIOD_MS;

        if (0U != (half_periods & 1U))
        {
            p_policy->b_status_on = !p_policy->b_status_on;
            led_set(LED_STATUS, p_policy->b_status_on);
        }
    }
}

void
led_policy_update (led_policy_t * p_policy,
                   uint32_t now_ms,
                   led_policy_input_t const * p_input)
{
    if ((NULL != p_policy) && (NULL != p_input))
    {
        update_status_led(p_policy, now_ms);

        if (p_input->clock_fault != p_policy->b_error_on)
        {
            p_policy->b_error_on = p_input->clock_fault;
            led_set(LED_ERROR, p_policy->b_error_on);
        }
    }
}

/*** end of file ***/
