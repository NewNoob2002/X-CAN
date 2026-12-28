#ifndef XCAN_OSAL_IF_H
#define XCAN_OSAL_IF_H

#include <stdint.h>

#define OSAL_WAIT_FOREVER UINT32_MAX

/** 静态任务槽位；优先级和栈由实现按槽位固定，CAN 高于 system。 */
typedef enum
{
    OSAL_TASK_SYSTEM,
    OSAL_TASK_CAN,
    OSAL_TASK_COUNT
} osal_task_id_t;

typedef void (*osal_task_fn_t)(void * p_argument);

/**
 * @brief 在启动调度器前创建一个静态任务，失败时停机。每个槽位只能创建一次。
 * @param task 任务入口，入口函数不得返回。
 */
void osal_task_create(osal_task_id_t id, osal_task_fn_t task);

/** @brief 进入调度器，启动失败时停机。 */
_Noreturn void osal_start(void);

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
 * @brief 从中断读取调度器启动后的毫秒数，与 osal_uptime_ms 使用同一时基。
 *        仅限优先级数值不小于内核系统调用上限（本项目为 5）的中断。
 * @return 运行时间，按 uint32_t 自然回绕。
 */
uint32_t osal_uptime_ms_from_isr(void);

/**
 * @brief 阻塞到调用任务被通知或超时。返回前清除累计的通知，调用方应检查全部事件源。
 * @param timeout_ms 超时毫秒数；OSAL_WAIT_FOREVER 表示一直等待。
 */
void osal_notify_wait(uint32_t timeout_ms);

/**
 * @brief 从中断通知任务，任务未创建时忽略。
 *        仅限优先级数值不小于内核系统调用上限（本项目为 5）的中断。
 */
void osal_notify_from_isr(osal_task_id_t id);

/** @brief 屏蔽可调用内核接口的中断（优先级数值 >= 5），仅限任务上下文，可嵌套。 */
void osal_critical_enter(void);

void osal_critical_exit(void);

/**
 * @brief 查询任务从启动至今的最小剩余栈空间，仅从任务调用。
 * @return 剩余空间，以栈字为单位；任务未创建时返回 0。
 */
uint32_t osal_stack_min_free_words(osal_task_id_t id);

#endif
