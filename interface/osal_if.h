#ifndef XCAN_OSAL_IF_H
#define XCAN_OSAL_IF_H

#include <stdint.h>

typedef void (*osal_task_fn_t)(void * p_argument);

/**
 * @brief 创建一个静态任务并进入调度器，启动失败时停机。
 * @param task 任务入口，入口函数不得返回。
 */
_Noreturn void osal_start(osal_task_fn_t task);

/**
 * @brief 等待下一个绝对周期点，执行时间不累加到周期中。
 * @param p_release_ms 调度时间锚点，首次用 osal_uptime_ms() 初始化，调用后推进一个周期。
 * @param period_ms 周期，单位毫秒，须大于零。
 */
void osal_delay_until(uint32_t * p_release_ms, uint32_t period_ms);

/**
 * @brief 读取调度器启动后的毫秒数，仅从任务调用。
 * @return 运行时间，按 uint32_t 自然回绕。
 */
uint32_t osal_uptime_ms(void);

/**
 * @brief 查询调用任务从启动至今的最小剩余栈空间。
 * @return 剩余空间，以栈字为单位。
 */
uint32_t osal_stack_min_free_words(void);

#endif
