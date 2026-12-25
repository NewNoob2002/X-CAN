#ifndef FREERTOS_CONFIG_H
#define FREERTOS_CONFIG_H

#include "startup.h"
#include "stm32g431xx.h"

/* M0 使用复位时的 HSI16。 */
#define configCPU_CLOCK_HZ                     16000000UL
#define configTICK_RATE_HZ                     1000U
#define configTICK_TYPE_WIDTH_IN_BITS          TICK_TYPE_WIDTH_32_BITS
#define configUSE_PREEMPTION                   1
#define configMAX_PRIORITIES                   2U
#define configMINIMAL_STACK_SIZE               128U
#define configMAX_TASK_NAME_LEN                8U
#define configUSE_IDLE_HOOK                    0
#define configUSE_TICK_HOOK                    0
#define configUSE_TIMERS                       0
#define configSUPPORT_STATIC_ALLOCATION        1
#define configSUPPORT_DYNAMIC_ALLOCATION       0
#define configKERNEL_PROVIDED_STATIC_MEMORY    0
#define configCHECK_FOR_STACK_OVERFLOW         2
#define INCLUDE_vTaskDelay                     1

/* NVIC 优先级字段在高 4 位，优先级 0～4 的 ISR 不得调用内核。 */
#define configKERNEL_INTERRUPT_PRIORITY        (15U << (8U - __NVIC_PRIO_BITS))
#define configMAX_SYSCALL_INTERRUPT_PRIORITY   (5U << (8U - __NVIC_PRIO_BITS))

#define vPortSVCHandler                        SVC_Handler
#define xPortPendSVHandler                     PendSV_Handler
#define xPortSysTickHandler                    SysTick_Handler

#define configASSERT(condition)          \
    do                                   \
    {                                    \
        if (!(condition))                \
        {                                \
            platform_halt();             \
        }                                \
    } while (0)

#endif
