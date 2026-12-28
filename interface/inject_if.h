#ifndef XCAN_INJECT_IF_H
#define XCAN_INJECT_IF_H

#include <stdbool.h>
#include <stdint.h>

#define INJECT_WIDTH_MIN_NS 100U
#define INJECT_WIDTH_MAX_NS 500000U
#define INJECT_DELAY_MAX_NS 10000000U
#define INJECT_COUNT_MAX    256U

/** 一次注入任务。只能产生显性电平。 */
typedef struct
{
    bool     frame_sync;  /* false：立即发一个脉冲；true：对后续每帧从帧起始沿计时 */
    uint16_t count;       /* 脉冲数，立即模式必须为 1 */
    uint32_t width_ns;
    uint32_t delay_ns;    /* 立即模式必须为 0 */
    uint32_t bit_time_ns; /* 当前标称位时间，用于识别帧间空闲 */
} inject_request_t;

typedef struct
{
    bool     running;
    uint16_t remaining;
    uint32_t injected;
    uint32_t missed;    /* 来不及在帧起始前准备好的次数 */
    /* 注入开始后第一段显性电平的总线实测宽度，尚无结果时为 0。帧内注入时可能与相邻显性位相连。 */
    uint32_t last_ns;
    uint32_t min_ns;
    uint32_t max_ns;
} inject_result_t;

/** @brief 初始化定时器与引脚，结束时 ARM 撤销、INJECT 为低。调度器启动前调用一次。 */
void inject_init(void);

/**
 * @brief 置 ARM 并开始一次任务，清零上次结果。仅限 CAN 任务，要求收发器已正常工作。
 *        脉宽由定时器硬件结束，与 CPU 是否运行无关。
 * @return 参数越界或已有任务运行时返回 false，此时输出保持不变。
 */
bool inject_start(inject_request_t const * p_request);

/** @brief 立即撤销 ARM 并停止定时器。可重复调用，可在任意任务或中断中调用；保留结果。 */
void inject_abort(void);

/** @brief 读取当前或最近一次任务的一致快照。任务完成时驱动已自行撤销 ARM。 */
void inject_get_result(inject_result_t * p_result);

#endif
