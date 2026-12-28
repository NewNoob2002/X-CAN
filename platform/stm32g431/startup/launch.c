#include "launch.h"

#include "platform_clock.h"
#include "stm32g4xx.h"

#define VECTOR_STACK 0U
#define VECTOR_ENTRY 1U

_Noreturn void platform_launch(uint32_t vector_table)
{
    uint32_t const * const p_vectors = (uint32_t const *)(uintptr_t)vector_table;

    __disable_irq();
    SysTick->CTRL = 0U;
    SCB->ICSR = SCB_ICSR_PENDSTCLR_Msk | SCB_ICSR_PENDSVCLR_Msk;
    for (uint32_t index = 0U; index < (sizeof(NVIC->ICER) / sizeof(NVIC->ICER[0])); ++index)
    {
        NVIC->ICER[index] = UINT32_MAX;
        NVIC->ICPR[index] = UINT32_MAX;
    }
    /* 镜像入口自行设置 VTOR；先指向它，使其间的异常也由新镜像处理。 */
    SCB->VTOR = vector_table;
    __DSB();
    __ISB();
    /* 换栈与跳转必须在同一段汇编内完成，其间编译器不能再使用旧栈。 */
    __asm volatile("msr control, %[zero] \n"
                   "isb                  \n"
                   "msr msp, %[stack]    \n"
                   "bx %[entry]          \n"
                   :
                   : [zero] "r"(0U), [stack] "r"(p_vectors[VECTOR_STACK]), [entry] "r"(p_vectors[VECTOR_ENTRY])
                   : "memory");
    __builtin_unreachable();
}

void platform_irq_enable(void)
{
    __enable_irq();
}

void platform_delay_ms(uint32_t duration_ms)
{
    SysTick->LOAD = (platform_clock_hz() / 1000U) - 1U;
    SysTick->VAL = 0U;
    SysTick->CTRL = SysTick_CTRL_CLKSOURCE_Msk | SysTick_CTRL_ENABLE_Msk;
    while (duration_ms != 0U)
    {
        if ((SysTick->CTRL & SysTick_CTRL_COUNTFLAG_Msk) != 0U)
        {
            --duration_ms;
        }
    }
    SysTick->CTRL = 0U;
}
