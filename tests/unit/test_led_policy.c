#include "unity.h"

#include "led_policy.h"
#include "mock_led_if.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void setUp (void)
{
}

void tearDown (void)
{
}

static void
expect_init_led_calls (void)
{
    led_set_Expect(LED_CAN_TX, false);
    led_set_Expect(LED_CAN_RX, false);
    led_set_Expect(LED_STATUS, true);
    led_set_Expect(LED_ERROR, false);
}

void test_init_sets_each_led_once_and_ignores_null (void)
{
    led_policy_t policy;

    led_policy_init(NULL, 0U);

    expect_init_led_calls();
    led_policy_init(&policy, 0U);
}

void test_heartbeat_blinks_at_1hz_50_percent_duty_without_redundant_calls (void)
{
    led_policy_t policy;
    led_policy_input_t const ok_input = { .clock_fault = false };

    expect_init_led_calls();
    led_policy_init(&policy, 0U);

    /* 半周期内多次调用不得触发任何 led_set。 */
    led_policy_update(&policy, 0U, &ok_input);
    led_policy_update(&policy, 100U, &ok_input);
    led_policy_update(&policy, 499U, &ok_input);

    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 500U, &ok_input);

    led_policy_update(&policy, 500U, &ok_input);
    led_policy_update(&policy, 999U, &ok_input);

    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 1000U, &ok_input);

    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 1500U, &ok_input);

    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 2000U, &ok_input);
}

void test_irregular_intervals_preserve_phase_and_skip_extra_toggles (void)
{
    led_policy_t policy;
    led_policy_input_t const ok_input = { .clock_fault = false };

    expect_init_led_calls();
    led_policy_init(&policy, 0U);

    /* 抖动间隔：520 ms 翻转后锚点落在 500 ms，因此 1000 ms 准时再翻转。 */
    led_policy_update(&policy, 130U, &ok_input);
    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 520U, &ok_input);
    led_policy_update(&policy, 999U, &ok_input);
    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 1000U, &ok_input);

    /* 跨越偶数个半周期（+1200 ms = 2 个半周期 + 200 ms）：状态不变，不调用 led_set。 */
    led_policy_update(&policy, 2200U, &ok_input);
    led_policy_update(&policy, 2499U, &ok_input);
    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 2500U, &ok_input);

    /* 跨越奇数个半周期（+1700 ms = 3 个半周期 + 200 ms）：仅调用一次 led_set。 */
    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 4200U, &ok_input);
    led_policy_update(&policy, 4499U, &ok_input);
    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 4500U, &ok_input);
}

void test_uint32_time_wraparound_keeps_exact_half_period (void)
{
    led_policy_t policy;
    led_policy_input_t const ok_input = { .clock_fault = false };

    expect_init_led_calls();
    led_policy_init(&policy, 0xFFFFFF00U);

    led_policy_update(&policy, 0xFFFFFFFFU, &ok_input);
    led_policy_update(&policy, 0x00000000U, &ok_input);
    led_policy_update(&policy, 0x000000F3U, &ok_input);

    /* 0xFFFFFF00 + 500 == 0x000000F4（模 2^32）。 */
    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 0x000000F4U, &ok_input);

    led_policy_update(&policy, 0x000002E7U, &ok_input);
    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 0x000002E8U, &ok_input);

    /* 跨回绕点的非均匀跳跃（-100 ms -> +700 ms，间隔 800 ms）同样保持相位准确。 */
    expect_init_led_calls();
    led_policy_init(&policy, 0xFFFFFF9CU);

    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 0x000002BCU, &ok_input);
    led_policy_update(&policy, 0x00000383U, &ok_input);
    led_set_Expect(LED_STATUS, true);
    led_policy_update(&policy, 0x00000384U, &ok_input);
}

void test_clock_fault_controls_error_led_only_on_change (void)
{
    led_policy_t policy;
    led_policy_input_t const ok_input    = { .clock_fault = false };
    led_policy_input_t const fault_input = { .clock_fault = true };

    expect_init_led_calls();
    led_policy_init(&policy, 0U);

    led_policy_update(&policy, 100U, &ok_input);

    /* 故障置位时点亮 LED_ERROR，持续故障期间不重复调用。 */
    led_set_Expect(LED_ERROR, true);
    led_policy_update(&policy, 200U, &fault_input);
    led_policy_update(&policy, 300U, &fault_input);

    /* 故障期间心跳仍正常运行，LED_ERROR 不重复写入。 */
    led_set_Expect(LED_STATUS, false);
    led_policy_update(&policy, 500U, &fault_input);

    /* 故障清除时熄灭 LED_ERROR，持续正常期间不重复调用。 */
    led_set_Expect(LED_ERROR, false);
    led_policy_update(&policy, 600U, &ok_input);
    led_policy_update(&policy, 700U, &ok_input);

    /* 同一时刻心跳翻转与故障置位并发时，各调用一次。 */
    led_set_Expect(LED_STATUS, true);
    led_set_Expect(LED_ERROR, true);
    led_policy_update(&policy, 1000U, &fault_input);
}

void test_null_arguments_in_update_are_ignored (void)
{
    led_policy_t policy;
    led_policy_input_t const fault_input = { .clock_fault = true };

    expect_init_led_calls();
    led_policy_init(&policy, 0U);

    led_policy_update(NULL, 500U, &fault_input);
    led_policy_update(&policy, 500U, NULL);
}

void test_activity_lights_hold_independently_across_wrap_and_error_is_steady (void)
{
    led_policy_t policy;
    led_policy_input_t input = { .rx_activity = true };
    uint32_t const now = UINT32_MAX - 15U;
    expect_init_led_calls();
    led_policy_init(&policy, now);

    led_set_Expect(LED_CAN_RX, true);
    led_policy_update(&policy, now, &input);
    input.rx_activity = false;
    input.tx_activity = true;
    input.can_error = true;
    led_set_Expect(LED_ERROR, true);
    led_set_Expect(LED_CAN_TX, true);
    led_policy_update(&policy, now + 20U, &input);

    input.tx_activity = false;
    led_policy_update(&policy, now + 49U, &input);
    led_set_Expect(LED_CAN_RX, false);
    led_policy_update(&policy, now + 50U, &input);
    input.can_error = false;
    led_set_Expect(LED_ERROR, false);
    led_set_Expect(LED_CAN_TX, false);
    led_policy_update(&policy, now + 70U, &input);
}

/*** end of file ***/
