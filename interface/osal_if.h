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
 * @brief 挂起调用任务，让出 CPU。
 * @param ticks 从当前时刻起等待的调度节拍数。
 */
void osal_delay_ticks(uint32_t ticks);

#endif
