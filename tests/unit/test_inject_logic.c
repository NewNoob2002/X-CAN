#include "unity.h"

#include "inject_logic.h"

#define TIMER_144MHZ 144000000U
#define TIM4_72MHZ   (TIMER_144MHZ / INJECT_TIM4_DIVISOR)
#define TIMER_16MHZ  16000000U

void setUp(void)
{
}

void tearDown(void)
{
}

void test_max_width_ticks_floors_at_500_us_for_any_clock(void)
{
    TEST_ASSERT_EQUAL_UINT32(72000U, inject_logic_max_width_ticks(TIMER_144MHZ));
    TEST_ASSERT_EQUAL_UINT32(8000U, inject_logic_max_width_ticks(TIMER_16MHZ));
    /* 非整除频率向下取整，绝不超过 500 µs（7999999 * 500e-6 = 3999.9995 → 3999）。 */
    TEST_ASSERT_EQUAL_UINT32(3999U, inject_logic_max_width_ticks(7999999U));
    TEST_ASSERT_EQUAL_UINT32(0U, inject_logic_max_width_ticks(0U));
}

void test_ns_and_tick_conversions_round_cleanly_and_guard_zero(void)
{
    TEST_ASSERT_EQUAL_UINT32(0U, inject_logic_ns_to_ticks(0U, TIMER_144MHZ));
    TEST_ASSERT_EQUAL_UINT32(0U, inject_logic_ns_to_ticks(1000U, 0U));
    TEST_ASSERT_EQUAL_UINT32(144U, inject_logic_ns_to_ticks(1000U, TIMER_144MHZ));
    TEST_ASSERT_EQUAL_UINT32(72000U, inject_logic_ns_to_ticks(500000U, TIMER_144MHZ));
    TEST_ASSERT_EQUAL_UINT32(1440000U, inject_logic_ns_to_ticks(10000000U, TIMER_144MHZ));

    TEST_ASSERT_EQUAL_UINT32(0U, inject_logic_ticks_to_ns(0U, TIM4_72MHZ));
    TEST_ASSERT_EQUAL_UINT32(0U, inject_logic_ticks_to_ns(72U, 0U));
    TEST_ASSERT_EQUAL_UINT32(1000U, inject_logic_ticks_to_ns(72U, TIM4_72MHZ));
    TEST_ASSERT_EQUAL_UINT32(500000U, inject_logic_ticks_to_ns(36000U, TIM4_72MHZ));
    TEST_ASSERT_EQUAL_UINT32(910208U, inject_logic_ticks_to_ns(65535U, TIM4_72MHZ));
}

void test_idle_threshold_covers_1m_to_20k_and_rejects_16bit_overflow(void)
{
    uint16_t ticks = 0U;

    /* 1 Mbit/s: 7 * 1 µs * 72 MHz = 504 */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(1000U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(504U, ticks);

    /* 500 kbit/s: 7 * 2 µs * 72 MHz = 1008 */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(2000U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(1008U, ticks);

    /* 125 kbit/s: 7 * 8 µs * 72 MHz = 4032 */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(8000U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(4032U, ticks);

    /* 20 kbit/s: 7 * 50 µs = 350 µs → 25200 ticks，远小于 16 位上限 0xFFFE */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(50000U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(25200U, ticks);

    /* 向上取整检查：1 ns * 7 * 72 MHz = 0.504 → 1 tick，确保 >= 7 位时间 */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(1U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(1U, ticks);

    /* 16 位边界：65534 ticks @ 72 MHz ≈ 130027.7 ns */
    TEST_ASSERT_TRUE(inject_logic_idle_ticks(130027U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_EQUAL_UINT16(65534U, ticks);
    TEST_ASSERT_FALSE(inject_logic_idle_ticks(130028U, TIM4_72MHZ, &ticks));

    /* 非法与大数防溢出 */
    TEST_ASSERT_FALSE(inject_logic_idle_ticks(0U, TIM4_72MHZ, &ticks));
    TEST_ASSERT_FALSE(inject_logic_idle_ticks(1000U, 0U, &ticks));
    TEST_ASSERT_FALSE(inject_logic_idle_ticks(UINT32_MAX, TIM4_72MHZ, &ticks));
    TEST_ASSERT_FALSE(inject_logic_idle_ticks(1000U, TIM4_72MHZ, NULL));
}

void test_immediate_plan_applies_bias_and_validates_bounds(void)
{
    inject_plan_t plan = { 0 };
    inject_request_t req = {
        .frame_sync = false,
        .count = 1U,
        .width_ns = INJECT_WIDTH_MIN_NS,
        .delay_ns = 0U,
        .bit_time_ns = 0U,
    };

    /* 100 ns - 14 ns = 86 ns → round(86 * 144 / 1000) = 12 ticks；CCR2 必须 >= 1 */
    TEST_ASSERT_TRUE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    TEST_ASSERT_FALSE(plan.frame_sync);
    TEST_ASSERT_EQUAL_UINT16(1U, plan.count);
    TEST_ASSERT_EQUAL_UINT16(0U, plan.idle_ticks);
    TEST_ASSERT_EQUAL_UINT32(1U, plan.ccr2);
    TEST_ASSERT_EQUAL_UINT32(13U, plan.ccr1);
    TEST_ASSERT_EQUAL_UINT32(13U + 1440U, plan.arr_last);
    TEST_ASSERT_EQUAL_UINT32(plan.arr_last, plan.arr_multi);

    /* 500 µs 上限：扣除 14 ns 后为 71998 ticks，绝不超过 72000 ticks */
    req.width_ns = INJECT_WIDTH_MAX_NS;
    req.bit_time_ns = 2000U;
    TEST_ASSERT_TRUE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    TEST_ASSERT_EQUAL_UINT32(1U, plan.ccr2);
    TEST_ASSERT_EQUAL_UINT32(1U + 71998U, plan.ccr1);
    TEST_ASSERT_TRUE((plan.ccr1 - plan.ccr2) <= inject_logic_max_width_ticks(TIMER_144MHZ));

    /* 参数越界全部拒绝 */
    req.width_ns = INJECT_WIDTH_MIN_NS - 1U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    req.width_ns = INJECT_WIDTH_MAX_NS + 1U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));

    req.width_ns = 1000U;
    req.count = 0U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    req.count = 2U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));

    req.count = 1U;
    req.delay_ns = 1U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));

    req.delay_ns = 0U;
    TEST_ASSERT_FALSE(inject_logic_plan(NULL, TIMER_144MHZ, &plan));
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, NULL));
    TEST_ASSERT_FALSE(inject_logic_plan(&req, 0U, &plan));
    TEST_ASSERT_FALSE(inject_logic_plan(&req, 1U, &plan));
}

void test_frame_sync_plan_handles_delay_rates_and_alternate_clocks(void)
{
    inject_plan_t plan = { 0 };
    inject_request_t req = {
        .frame_sync = true,
        .count = 10U,
        .width_ns = 1000U,
        .delay_ns = 0U,
        .bit_time_ns = 1000U, /* 1 Mbit/s */
    };

    /* delay=0 时 CCR2 仍为 1；1 Mbit/s 保持期 2 µs（288 tick）远小于 7 µs 空闲窗口 */
    TEST_ASSERT_TRUE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    TEST_ASSERT_TRUE(plan.frame_sync);
    TEST_ASSERT_EQUAL_UINT16(10U, plan.count);
    TEST_ASSERT_EQUAL_UINT16(504U, plan.idle_ticks);
    TEST_ASSERT_EQUAL_UINT32(1U, plan.ccr2);
    TEST_ASSERT_EQUAL_UINT32(1U + 142U, plan.ccr1); /* (1000 - 14) * 144 / 1000 = 141.984 → 142 */
    TEST_ASSERT_EQUAL_UINT32(plan.ccr1 + 288U, plan.arr_multi);
    TEST_ASSERT_EQUAL_UINT32(plan.ccr1 + 2016U, plan.arr_last); /* 14 * 1 µs = 14 µs */

    /* 最大延迟 10 ms、最大脉宽 500 µs、最大帧数 256、最低速率 20 kbit/s */
    req.count = INJECT_COUNT_MAX;
    req.width_ns = INJECT_WIDTH_MAX_NS;
    req.delay_ns = INJECT_DELAY_MAX_NS;
    req.bit_time_ns = 50000U;
    TEST_ASSERT_TRUE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    TEST_ASSERT_EQUAL_UINT16(25200U, plan.idle_ticks);
    TEST_ASSERT_EQUAL_UINT32(1440000U, plan.ccr2);
    TEST_ASSERT_EQUAL_UINT32(1440000U + 71998U, plan.ccr1);
    TEST_ASSERT_EQUAL_UINT32(plan.ccr1 + 14400U, plan.arr_multi);  /* 2 * 50 µs = 100 µs */
    TEST_ASSERT_EQUAL_UINT32(plan.ccr1 + 100800U, plan.arr_last);  /* 14 * 50 µs = 700 µs */

    /* 非 144 MHz 时钟推导验证（16 MHz HSI 降级时钟下不写死 144 MHz） */
    req.count = 1U;
    req.width_ns = INJECT_WIDTH_MIN_NS;
    req.delay_ns = 10000U;
    req.bit_time_ns = 50000U;
    TEST_ASSERT_TRUE(inject_logic_plan(&req, TIMER_16MHZ, &plan));
    TEST_ASSERT_EQUAL_UINT16(2800U, plan.idle_ticks); /* 350 µs * 8 MHz = 2800 */
    TEST_ASSERT_EQUAL_UINT32(160U, plan.ccr2);
    TEST_ASSERT_EQUAL_UINT32(161U, plan.ccr1); /* 86 ns * 16 MHz = 1.376 → 1 tick */
    TEST_ASSERT_TRUE((plan.ccr1 - plan.ccr2) <= inject_logic_max_width_ticks(TIMER_16MHZ));

    /* 帧同步越界校验 */
    req.count = INJECT_COUNT_MAX + 1U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    req.count = 1U;
    req.delay_ns = INJECT_DELAY_MAX_NS + 1U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    req.delay_ns = 0U;
    req.bit_time_ns = 0U;
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
    req.bit_time_ns = 200000U; /* 7 * 200 µs = 1400 µs > 910 µs */
    TEST_ASSERT_FALSE(inject_logic_plan(&req, TIMER_144MHZ, &plan));
}

void test_stats_tracks_samples_missed_invalid_and_completion(void)
{
    inject_stats_t stats;
    inject_result_t result = { 0 };

    inject_logic_stats_start(&stats, 3U);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_TRUE(result.running);
    TEST_ASSERT_EQUAL_UINT16(3U, result.remaining);
    TEST_ASSERT_EQUAL_UINT32(0U, result.injected);
    TEST_ASSERT_EQUAL_UINT32(0U, result.missed);
    TEST_ASSERT_EQUAL_UINT32(0U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(0U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(0U, result.max_ns);

    /* missed 不消耗 remaining，不增加 injected */
    inject_logic_record_missed(&stats);
    inject_logic_record_missed(&stats);

    /* 第 1 次脉冲：未捕获上升沿（总线卡显性），不应污染 min/max */
    inject_logic_complete_pulse(&stats);
    inject_logic_record_sample(&stats, 0U, false);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_TRUE(result.running);
    TEST_ASSERT_EQUAL_UINT16(2U, result.remaining);
    TEST_ASSERT_EQUAL_UINT32(1U, result.injected);
    TEST_ASSERT_EQUAL_UINT32(2U, result.missed);
    TEST_ASSERT_EQUAL_UINT32(0U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(0U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(0U, result.max_ns);

    /* 第 2 次脉冲：实测 72 ticks (1000 ns) */
    inject_logic_complete_pulse(&stats);
    inject_logic_record_sample(&stats, 72U, true);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_TRUE(result.running);
    TEST_ASSERT_EQUAL_UINT16(1U, result.remaining);
    TEST_ASSERT_EQUAL_UINT32(1000U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(1000U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(1000U, result.max_ns);

    /* 第 3 次脉冲（末次）：实测 144 ticks (2000 ns) → running 变 false */
    inject_logic_complete_pulse(&stats);
    inject_logic_record_sample(&stats, 144U, true);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_FALSE(result.running);
    TEST_ASSERT_EQUAL_UINT16(0U, result.remaining);
    TEST_ASSERT_EQUAL_UINT32(3U, result.injected);
    TEST_ASSERT_EQUAL_UINT32(2U, result.missed);
    TEST_ASSERT_EQUAL_UINT32(2000U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(1000U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(2000U, result.max_ns);

    /* 后续出现无效样本只清 last，保留已有 min/max */
    inject_logic_record_sample(&stats, 50U, false);
    inject_logic_record_sample(&stats, 0U, true);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_EQUAL_UINT32(0U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(1000U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(2000U, result.max_ns);

    /* 更新更小值 36 ticks (500 ns) */
    inject_logic_record_sample(&stats, 36U, true);
    inject_logic_to_result(&stats, TIM4_72MHZ, &result);
    TEST_ASSERT_EQUAL_UINT32(500U, result.last_ns);
    TEST_ASSERT_EQUAL_UINT32(500U, result.min_ns);
    TEST_ASSERT_EQUAL_UINT32(2000U, result.max_ns);

    /* NULL 防御 */
    inject_logic_stats_start(NULL, 1U);
    inject_logic_complete_pulse(NULL);
    inject_logic_record_sample(NULL, 10U, true);
    inject_logic_record_missed(NULL);
    inject_logic_to_result(NULL, TIM4_72MHZ, &result);
    inject_logic_to_result(&stats, TIM4_72MHZ, NULL);
}
