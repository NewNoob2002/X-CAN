#include "osal_if.h"

#include "FreeRTOS.h"
#include "task.h"

#define OSAL_STACK_WORDS    128U

_Static_assert(configTICK_RATE_HZ == 1000U, "OSAL uptime requires one millisecond ticks");

_Noreturn void osal_start(osal_task_fn_t task)
{
    static StaticTask_t task_storage;
    _Alignas(portBYTE_ALIGNMENT) static StackType_t stack[OSAL_STACK_WORDS];

    TaskHandle_t handle = xTaskCreateStatic(task, "system", OSAL_STACK_WORDS, NULL,
                                           tskIDLE_PRIORITY + 1U, stack, &task_storage);
    configASSERT(handle != NULL);
    vTaskStartScheduler();
    platform_halt();
}

void osal_delay_until(uint32_t * p_release_ms, uint32_t period_ms)
{
    vTaskDelayUntil(p_release_ms, period_ms);
}

uint32_t osal_uptime_ms(void)
{
    return xTaskGetTickCount();
}

uint32_t osal_stack_min_free_words(void)
{
    return uxTaskGetStackHighWaterMark(NULL);
}

/**
 * @brief 由 OSAL 提供整个调度周期内有效的空闲任务存储。
 * @param pp_task 空闲任务控制块的输出地址。
 * @param pp_stack 空闲任务栈的输出地址。
 * @param p_stack_words 栈容量的输出地址，单位为栈字。
 */
void vApplicationGetIdleTaskMemory(StaticTask_t ** pp_task, StackType_t ** pp_stack,
                                   configSTACK_DEPTH_TYPE * p_stack_words)
{
    static StaticTask_t idle_task;
    _Alignas(portBYTE_ALIGNMENT) static StackType_t idle_stack[configMINIMAL_STACK_SIZE];

    *pp_task = &idle_task;
    *pp_stack = idle_stack;
    *p_stack_words = configMINIMAL_STACK_SIZE;
}

/**
 * @brief 检出栈溢出时停机，避免继续使用已损坏的上下文。
 * @param task 内核报告的任务。
 * @param p_name 内核报告的任务名。
 */
void vApplicationStackOverflowHook(TaskHandle_t task, char * p_name)
{
    (void)task;
    (void)p_name;
    platform_halt();
}
