#include "inject_logic.h"

#include <stddef.h>

#define NS_PER_SECOND 1000000000ULL

/**
 * @brief 将 uint64_t 纳秒值裁剪到 [min_ns, max_ns] 并转为 uint32_t。
 * @param value 原始纳秒值。
 * @param min_ns 下界。
 * @param max_ns 上界。
 * @return 裁剪结果。
 */
static uint32_t clamp_ns(uint64_t value, uint32_t min_ns, uint32_t max_ns)
{
    if (value < (uint64_t)min_ns)
    {
        return min_ns;
    }
    if (value > (uint64_t)max_ns)
    {
        return max_ns;
    }
    return (uint32_t)value;
}

uint32_t inject_logic_max_width_ticks(uint32_t timer_hz)
{
    if (timer_hz == 0U)
    {
        return 0U;
    }
    return (uint32_t)(((uint64_t)INJECT_WIDTH_MAX_NS * (uint64_t)timer_hz) / NS_PER_SECOND);
}

uint32_t inject_logic_ns_to_ticks(uint32_t ns, uint32_t freq_hz)
{
    if (freq_hz == 0U)
    {
        return 0U;
    }
    uint64_t const ticks = (((uint64_t)ns * (uint64_t)freq_hz) + (NS_PER_SECOND / 2ULL)) / NS_PER_SECOND;
    return (ticks > UINT32_MAX) ? UINT32_MAX : (uint32_t)ticks;
}

uint32_t inject_logic_ticks_to_ns(uint16_t ticks, uint32_t freq_hz)
{
    if ((ticks == 0U) || (freq_hz == 0U))
    {
        return 0U;
    }
    uint64_t const ns = (((uint64_t)ticks * NS_PER_SECOND) + ((uint64_t)freq_hz / 2ULL)) / (uint64_t)freq_hz;
    return (ns > UINT32_MAX) ? UINT32_MAX : (uint32_t)ns;
}

bool inject_logic_idle_ticks(uint32_t bit_time_ns, uint32_t tim4_hz, uint16_t * p_idle_ticks)
{
    if ((p_idle_ticks == NULL) || (bit_time_ns == 0U) || (tim4_hz == 0U))
    {
        return false;
    }

    uint64_t const idle_ns = (uint64_t)bit_time_ns * (uint64_t)INJECT_IDLE_BITS;
    if (idle_ns > ((UINT64_MAX - (NS_PER_SECOND - 1ULL)) / (uint64_t)tim4_hz))
    {
        return false;
    }

    /* 向上取整，保证比较命中时连续隐性不少于 7 个标称位时间。 */
    uint64_t const ticks = ((idle_ns * (uint64_t)tim4_hz) + (NS_PER_SECOND - 1ULL)) / NS_PER_SECOND;
    if ((ticks < 1ULL) || (ticks > (uint64_t)INJECT_TIM4_IDLE_MAX_TICKS))
    {
        return false;
    }

    *p_idle_ticks = (uint16_t)ticks;
    return true;
}

bool inject_logic_plan(inject_request_t const * p_request, uint32_t timer_hz, inject_plan_t * p_plan)
{
    if ((p_request == NULL) || (p_plan == NULL) || (timer_hz < INJECT_TIM4_DIVISOR))
    {
        return false;
    }

    uint32_t const max_width_ticks = inject_logic_max_width_ticks(timer_hz);
    if ((max_width_ticks == 0U)
        || (p_request->width_ns < INJECT_WIDTH_MIN_NS) || (p_request->width_ns > INJECT_WIDTH_MAX_NS)
        || (p_request->count < 1U) || (p_request->count > INJECT_COUNT_MAX)
        || (p_request->delay_ns > INJECT_DELAY_MAX_NS))
    {
        return false;
    }

    uint16_t idle_ticks = 0U;
    if (!p_request->frame_sync)
    {
        if ((p_request->count != 1U) || (p_request->delay_ns != 0U))
        {
            return false;
        }
    }
    else if (!inject_logic_idle_ticks(p_request->bit_time_ns, timer_hz / INJECT_TIM4_DIVISOR, &idle_ticks))
    {
        return false;
    }

    /* 扣除实测 28 ns 硬件固定展宽，并再限制在 [1, 500 µs] tick 范围内。 */
    uint32_t const target_width_ns = (p_request->width_ns > INJECT_WIDTH_BIAS_NS)
                                   ? (p_request->width_ns - INJECT_WIDTH_BIAS_NS) : 1U;
    uint32_t width_ticks = inject_logic_ns_to_ticks(target_width_ns, timer_hz);
    if (width_ticks < 1U)
    {
        width_ticks = 1U;
    }
    if (width_ticks > max_width_ticks)
    {
        width_ticks = max_width_ticks;
    }

    /* RM0440 §30.4.13 组合 PWM2：CCR2 必须 >= 1，保证 CNT=0 停机态 OC2REFC 恒为低。 */
    uint32_t const delay_ticks = inject_logic_ns_to_ticks(p_request->delay_ns, timer_hz);
    uint32_t const ccr2 = (delay_ticks < 1U) ? 1U : delay_ticks;
    if (ccr2 > (UINT32_MAX - width_ticks))
    {
        return false;
    }
    uint32_t const ccr1 = ccr2 + width_ticks;

    uint32_t holdoff_multi_ns = INJECT_HOLDOFF_IMM_NS;
    uint32_t holdoff_last_ns = INJECT_HOLDOFF_IMM_NS;
    if (p_request->frame_sync)
    {
        uint64_t const bit_ns = p_request->bit_time_ns;
        holdoff_multi_ns = clamp_ns(bit_ns * INJECT_HOLDOFF_MULTI_BITS,
                                    INJECT_HOLDOFF_MIN_NS, INJECT_HOLDOFF_LAST_MAX_NS);
        holdoff_last_ns = clamp_ns(bit_ns * INJECT_HOLDOFF_LAST_BITS,
                                   INJECT_HOLDOFF_IMM_NS, INJECT_HOLDOFF_LAST_MAX_NS);
    }

    uint32_t holdoff_multi_ticks = inject_logic_ns_to_ticks(holdoff_multi_ns, timer_hz);
    uint32_t holdoff_last_ticks = inject_logic_ns_to_ticks(holdoff_last_ns, timer_hz);
    if (holdoff_multi_ticks < 1U)
    {
        holdoff_multi_ticks = 1U;
    }
    if (holdoff_last_ticks < 1U)
    {
        holdoff_last_ticks = 1U;
    }
    if ((ccr1 > (UINT32_MAX - holdoff_multi_ticks)) || (ccr1 > (UINT32_MAX - holdoff_last_ticks)))
    {
        return false;
    }

    p_plan->ccr2 = ccr2;
    p_plan->ccr1 = ccr1;
    p_plan->arr_multi = ccr1 + holdoff_multi_ticks;
    p_plan->arr_last = ccr1 + holdoff_last_ticks;
    p_plan->idle_ticks = idle_ticks;
    p_plan->count = p_request->count;
    p_plan->frame_sync = p_request->frame_sync;
    return true;
}

void inject_logic_stats_start(inject_stats_t * p_stats, uint16_t count)
{
    if (p_stats != NULL)
    {
        *p_stats = (inject_stats_t){
            .running = true,
            .remaining = count,
        };
    }
}

void inject_logic_complete_pulse(inject_stats_t * p_stats)
{
    if (p_stats != NULL)
    {
        ++p_stats->injected;
        if (p_stats->remaining > 0U)
        {
            --p_stats->remaining;
        }
        if (p_stats->remaining == 0U)
        {
            p_stats->running = false;
        }
    }
}

void inject_logic_record_sample(inject_stats_t * p_stats, uint16_t captured_ticks, bool valid)
{
    if (p_stats == NULL)
    {
        return;
    }

    if (!valid || (captured_ticks == 0U))
    {
        p_stats->last_ticks = 0U;
        return;
    }

    p_stats->last_ticks = captured_ticks;
    if (!p_stats->has_sample)
    {
        p_stats->min_ticks = captured_ticks;
        p_stats->max_ticks = captured_ticks;
        p_stats->has_sample = true;
        return;
    }
    if (captured_ticks < p_stats->min_ticks)
    {
        p_stats->min_ticks = captured_ticks;
    }
    if (captured_ticks > p_stats->max_ticks)
    {
        p_stats->max_ticks = captured_ticks;
    }
}

void inject_logic_record_missed(inject_stats_t * p_stats)
{
    if (p_stats != NULL)
    {
        ++p_stats->missed;
    }
}

void inject_logic_to_result(inject_stats_t const * p_stats, uint32_t tim4_hz, inject_result_t * p_result)
{
    if ((p_stats == NULL) || (p_result == NULL))
    {
        return;
    }

    p_result->running = p_stats->running;
    p_result->remaining = p_stats->remaining;
    p_result->injected = p_stats->injected;
    p_result->missed = p_stats->missed;
    p_result->last_ns = inject_logic_ticks_to_ns(p_stats->last_ticks, tim4_hz);
    p_result->min_ns = p_stats->has_sample ? inject_logic_ticks_to_ns(p_stats->min_ticks, tim4_hz) : 0U;
    p_result->max_ns = p_stats->has_sample ? inject_logic_ticks_to_ns(p_stats->max_ticks, tim4_hz) : 0U;
}
