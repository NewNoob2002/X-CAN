#ifndef XCAN_INJECT_LOGIC_H
#define XCAN_INJECT_LOGIC_H

#include <stdbool.h>
#include <stdint.h>

#include "inject_if.h"

/* 硬件实测固定偏置：PA1 高速输出下总线显性宽度 ≈ 设定值 + 14 ns（U7/U3/TCAN1044A 路径）。 */
#define INJECT_WIDTH_BIAS_NS       14U
/* ISO 11898-1 帧内位填充限制同电平最多 5 位，连续 7 个标称位隐性用于识别帧间空闲。 */
#define INJECT_IDLE_BITS           7U
/* TIM4 固定 PSC=1（二分频，144 MHz 时为 72 MHz，16 位量程约 910 µs）。 */
#define INJECT_TIM4_DIVISOR        2U
#define INJECT_TIM4_IDLE_MAX_TICKS 0xFFFEU
/* 保持期（ARR - CCR1）边界：多帧不拖慢 1 Mbit/s 重传间隔；末帧覆盖 6+6 位主动错误标志回声。 */
#define INJECT_HOLDOFF_MIN_NS      2000U
#define INJECT_HOLDOFF_IMM_NS      10000U
#define INJECT_HOLDOFF_LAST_MAX_NS 700000U
#define INJECT_HOLDOFF_MULTI_BITS  2U
#define INJECT_HOLDOFF_LAST_BITS   14U

typedef struct
{
    uint32_t ccr2;       /* 脉冲开始 tick（恒 >= 1，使 CNT=0 空闲态 OC2REFC 恒为低） */
    uint32_t ccr1;       /* 脉冲结束 tick（ccr1 - ccr2 <= 500 µs 对应 tick） */
    uint32_t arr_multi;  /* 非末次脉冲 ARR */
    uint32_t arr_last;   /* 末次脉冲或立即模式 ARR */
    uint16_t idle_ticks; /* TIM4 CC3 空闲比较阈值，立即模式为 0 */
    uint16_t count;
    bool     frame_sync;
} inject_plan_t;

typedef struct
{
    bool     running;
    bool     has_sample;
    uint16_t remaining;
    uint16_t last_ticks;
    uint16_t min_ticks;
    uint16_t max_ticks;
    uint32_t injected;
    uint32_t missed;
} inject_stats_t;

/**
 * @brief 计算 500 µs 硬安全上限对应的最大 TIM2 tick（向下取整，绝不超过 500 µs）。
 * @param timer_hz TIM2 计数时钟频率（Hz）。
 * @return 最大允许脉宽 tick 数；timer_hz 为 0 时返回 0。
 */
uint32_t inject_logic_max_width_ticks(uint32_t timer_hz);

/**
 * @brief 将纳秒换算为四舍五入的定时器 tick。
 * @param ns 时长（ns）。
 * @param freq_hz 定时器计数频率（Hz）。
 * @return 换算后的 tick 数；freq_hz 为 0 时返回 0。
 */
uint32_t inject_logic_ns_to_ticks(uint32_t ns, uint32_t freq_hz);

/**
 * @brief 将 TIM4 16 位捕获 tick 换算为四舍五入的纳秒。
 * @param ticks 捕获计数值。
 * @param freq_hz TIM4 计数频率（Hz）。
 * @return 实测宽度（ns）；freq_hz 为 0 时返回 0。
 */
uint32_t inject_logic_ticks_to_ns(uint16_t ticks, uint32_t freq_hz);

/**
 * @brief 计算 7 个标称位时间对应的 TIM4 空闲比较阈值（向上取整，确保不少于 7 位）。
 * @param bit_time_ns 标称位时间（ns）。
 * @param tim4_hz TIM4 计数频率（Hz）。
 * @param[out] p_idle_ticks 输出 16 位比较阈值（1～0xFFFE）。
 * @return 阈值有效且不溢出 16 位计数器时返回 true。
 */
bool inject_logic_idle_ticks(uint32_t bit_time_ns, uint32_t tim4_hz, uint16_t * p_idle_ticks);

/**
 * @brief 校验注入请求并换算 TIM2/TIM4 寄存器计划（含 28 ns 偏置补偿与 500 µs 限幅）。
 * @param p_request 注入请求。
 * @param timer_hz 定时器输入时钟频率（Hz）。
 * @param[out] p_plan 输出寄存器计划。
 * @return 参数合法且所有计数值可安全表示时返回 true。
 */
bool inject_logic_plan(inject_request_t const * p_request, uint32_t timer_hz, inject_plan_t * p_plan);

/**
 * @brief 初始化新一次注入任务的统计状态。
 * @param[out] p_stats 统计结构。
 * @param count 计划注入次数。
 */
void inject_logic_stats_start(inject_stats_t * p_stats, uint16_t count);

/**
 * @brief 记录一次已完成的硬件脉冲（不写入脉宽测量，便于支持延迟收割）。
 * @param[in,out] p_stats 统计结构。
 */
void inject_logic_complete_pulse(inject_stats_t * p_stats);

/**
 * @brief 记录一次总线实测显性宽度样本；无效或 0 tick 时仅清零 last，不污染 min/max。
 * @param[in,out] p_stats 统计结构。
 * @param captured_ticks DMA 锁存的 TIM4 CCR2 计数值。
 * @param valid DMA 是否实际捕获到上升沿。
 */
void inject_logic_record_sample(inject_stats_t * p_stats, uint16_t captured_ticks, bool valid);

/**
 * @brief 记录一次因帧起始沿先到而错过的同步尝试。
 * @param[in,out] p_stats 统计结构。
 */
void inject_logic_record_missed(inject_stats_t * p_stats);

/**
 * @brief 将内部 tick 统计快照转换为对外纳秒结果。
 * @param p_stats 一致性快照。
 * @param tim4_hz TIM4 计数频率（Hz）。
 * @param[out] p_result 输出结果。
 */
void inject_logic_to_result(inject_stats_t const * p_stats, uint32_t tim4_hz, inject_result_t * p_result);

#endif
