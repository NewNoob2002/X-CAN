#include "osal_if.h"

#include "FreeRTOS.h"
#include "task.h"

/*
 * 静态调用链最深约 300 B（arm-none-eabi-gcc -fcallgraph-info=su），另加带 FPU 的
 * 异常帧与任务上下文约 200 B；两者都留出 25 % 以上余量，实板以高水位复核。
 */
#define SYSTEM_STACK_WORDS 192U
#define CAN_STACK_WORDS    256U

_Static_assert(configTICK_RATE_HZ == 1000U, "OSAL uptime requires one millisecond ticks");
_Static_assert(configMAX_PRIORITIES > 2U, "system and CAN tasks need distinct priorities");

static TaskHandle_t s_handles[OSAL_TASK_COUNT];

void osal_task_create(osal_task_id_t id, osal_task_fn_t task)
{
    static StaticTask_t storage[OSAL_TASK_COUNT];
    _Alignas(portBYTE_ALIGNMENT) static StackType_t system_stack[SYSTEM_STACK_WORDS];
    _Alignas(portBYTE_ALIGNMENT) static StackType_t can_stack[CAN_STACK_WORDS];
    static struct
    {
        char const * p_name;
        StackType_t * p_stack;
        uint32_t words;
        UBaseType_t priority;
    } const slots[OSAL_TASK_COUNT] = {
        [OSAL_TASK_SYSTEM] = { "system", system_stack, SYSTEM_STACK_WORDS, tskIDLE_PRIORITY + 1U },
        [OSAL_TASK_CAN] = { "can", can_stack, CAN_STACK_WORDS, tskIDLE_PRIORITY + 2U },
    };

    configASSERT((id < OSAL_TASK_COUNT) && (s_handles[id] == NULL));
    s_handles[id] = xTaskCreateStatic(task, slots[id].p_name, slots[id].words, NULL,
                                      slots[id].priority, slots[id].p_stack, &storage[id]);
    configASSERT(s_handles[id] != NULL);
}

_Noreturn void osal_start(void)
{
    vTaskStartScheduler();
    platform_halt();
}

void osal_notify_wait(uint32_t timeout_ms)
{
    TickType_t const ticks = (timeout_ms == OSAL_WAIT_FOREVER) ? portMAX_DELAY : timeout_ms;

    (void)ulTaskNotifyTake(pdTRUE, ticks);
}

void osal_notify_from_isr(osal_task_id_t id)
{
    if ((id < OSAL_TASK_COUNT) && (s_handles[id] != NULL))
    {
        BaseType_t woken = pdFALSE;

        vTaskNotifyGiveFromISR(s_handles[id], &woken);
        portYIELD_FROM_ISR(woken);
    }
}

void osal_critical_enter(void)
{
    taskENTER_CRITICAL();
}

void osal_critical_exit(void)
{
    taskEXIT_CRITICAL();
}

void osal_delay_until(uint32_t * p_release_ms, uint32_t period_ms)
{
    vTaskDelayUntil(p_release_ms, period_ms);
}

uint32_t osal_uptime_ms(void)
{
    return xTaskGetTickCount();
}

uint32_t osal_uptime_ms_from_isr(void)
{
    return xTaskGetTickCountFromISR();
}

uint32_t osal_stack_min_free_words(osal_task_id_t id)
{
    if ((id >= OSAL_TASK_COUNT) || (s_handles[id] == NULL))
    {
        return 0U;
    }
    return uxTaskGetStackHighWaterMark(s_handles[id]);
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
