#include "startup.h"

#include <stdint.h>

#include "stm32g4xx_ll_cortex.h"

#define FPU_FULL_ACCESS (0xFU << 20U)

extern const uint32_t vector_table[];
extern const uint32_t data_load[];
extern uint32_t data_start[];
extern uint32_t data_end[];
extern uint32_t bss_start[];
extern uint32_t bss_end[];

int main(void);

/** @brief 在进入应用前配置核心并初始化 C 静态存储。 */
_Noreturn void platform_reset(void)
{
    SCB->VTOR = (uint32_t)(uintptr_t)vector_table;
    /* CP10 和 CP11 均须开放，才能执行浮点指令。 */
    SCB->CPACR |= FPU_FULL_ACCESS;
    __DSB();
    __ISB();
    LL_HANDLER_EnableFault(LL_HANDLER_FAULT_MEM | LL_HANDLER_FAULT_BUS | LL_HANDLER_FAULT_USG);

    const uint32_t * p_src = data_load;
    for (uint32_t * p_dest = data_start; p_dest != data_end; ++p_dest)
    {
        *p_dest = *p_src;
        ++p_src;
    }
    for (uint32_t * p_dest = bss_start; p_dest != bss_end; ++p_dest)
    {
        *p_dest = 0U;
    }

    (void)main();
    platform_halt();
}
