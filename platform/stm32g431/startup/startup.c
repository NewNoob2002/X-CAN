#include "startup.h"

#include <stdint.h>

#include "stm32g4xx_ll_cortex.h"

#define FPU_FULL_ACCESS (0xFU << 20U)
#define RESET_FLAGS (RCC_CSR_LPWRRSTF | RCC_CSR_WWDGRSTF | RCC_CSR_IWDGRSTF \
                     | RCC_CSR_SFTRSTF | RCC_CSR_BORRSTF | RCC_CSR_PINRSTF | RCC_CSR_OBLRSTF)

extern const uint32_t vector_table[];
extern const uint32_t data_load[];
extern uint32_t data_start[];
extern uint32_t data_end[];
extern uint32_t bss_start[];
extern uint32_t bss_end[];

int main(void);

platform_reset_info_t platform_read_reset_info(void)
{
    uint32_t csr = RCC->CSR;
    RCC->CSR = csr | RCC_CSR_RMVF;
    uint32_t const * const p_uid = (uint32_t const *)UID_BASE;
    return (platform_reset_info_t){
        .reset_flags = csr & RESET_FLAGS,
        .power_on = (csr & RCC_CSR_BORRSTF) != 0U,
        .device_id = DBGMCU->IDCODE & DBGMCU_IDCODE_DEV_ID,
        .option_bytes = FLASH->OPTR,
        .unique_id = {p_uid[0], p_uid[1], p_uid[2]},
    };
}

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

_Noreturn void platform_system_reset(void)
{
    /* 先屏蔽可屏蔽中断，避免复位请求发出前再次响应外设中断。 */
    __disable_irq();
    NVIC_SystemReset();
}
