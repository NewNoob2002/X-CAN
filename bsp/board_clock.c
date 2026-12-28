#include "board_clock.h"

#include <stdbool.h>

#include "platform_clock.h"
#include "startup.h"
#include "stm32g431xx.h"

#define HSI_HZ 16000000U
#define HSE_HZ 12000000U
#define PLL_M  3U
#define PLL_N  72U
#define PLL_P  2U
#define PLL_Q  6U
#define PLL_R  2U
#define VCO_HZ ((HSE_HZ / PLL_M) * PLL_N)
#define PLL_SYSCLK_HZ (VCO_HZ / PLL_R)
#define TRANSITION_CYCLES (PLL_SYSCLK_HZ / 2U / 1000000U)
/* HSI16 下轮询，给晶体留出远大于数据手册典型 2 ms 的起振时间。 */
#define CLOCK_WAIT_POLLS 160000U

_Static_assert(PLL_SYSCLK_HZ == 144000000U, "SYSCLK must be 144 MHz");
_Static_assert(VCO_HZ / PLL_Q == 48000000U, "PLLQ must be 48 MHz");

/**
 * @brief 有界轮询时钟配置所需的硬件状态。
 * @param p_reg 寄存器地址。
 * @param mask 需要检查的位。
 * @param expected 掩码内的期望值。
 * @return true 表示硬件已确认。
 */
static bool wait_bits(volatile const uint32_t * p_reg, uint32_t mask, uint32_t expected)
{
    for (uint32_t count = CLOCK_WAIT_POLLS; count != 0U; --count)
    {
        if ((*p_reg & mask) == expected)
        {
            return true;
        }
    }

    return false;
}

/** @brief 先确认已选回仍在运行的 HSI16，再停止 HSE 和 PLL。 */
static void use_hsi(void)
{
    RCC->CFGR = (RCC->CFGR & ~RCC_CFGR_SW) | RCC_CFGR_SW_HSI;
    if (!wait_bits(&RCC->CFGR, RCC_CFGR_SWS, RCC_CFGR_SWS_HSI))
    {
        platform_halt();
    }

    RCC->CFGR &= ~(RCC_CFGR_HPRE | RCC_CFGR_PPRE1 | RCC_CFGR_PPRE2);
    RCC->CR &= ~(RCC_CR_PLLON | RCC_CR_HSEON);
}

void board_clock_init(void)
{
    /* RM0440 §6.1.5：Range 1 normal 允许 150 MHz，无须升至 boost。 */
    RCC->APB1ENR1 |= RCC_APB1ENR1_PWREN;
    (void)RCC->APB1ENR1;
    PWR->CR1 = (PWR->CR1 & ~PWR_CR1_VOS) | PWR_CR1_VOS_0;
    PWR->CR5 |= PWR_CR5_R1MODE;
    if (!wait_bits(&PWR->SR2, PWR_SR2_VOSF, 0U))
    {
        use_hsi();
        return;
    }

    /* 本板实装 12 MHz 晶体；HSI16 保持开启，供启动降级及 CSS 回退。 */
    RCC->CR |= RCC_CR_HSEON;
    if (!wait_bits(&RCC->CR, RCC_CR_HSERDY, RCC_CR_HSERDY))
    {
        use_hsi();
        return;
    }

    /* RM0440 §7.4.4：P=2 用 PLLPDIV；P 不使用，输出保持关闭。 */
    RCC->PLLCFGR = RCC_PLLCFGR_PLLSRC_HSE | ((PLL_M - 1U) << RCC_PLLCFGR_PLLM_Pos)
                 | (PLL_N << RCC_PLLCFGR_PLLN_Pos) | (PLL_P << RCC_PLLCFGR_PLLPDIV_Pos)
                 | ((PLL_Q / 2U - 1U) << RCC_PLLCFGR_PLLQ_Pos) | RCC_PLLCFGR_PLLQEN
                 | ((PLL_R / 2U - 1U) << RCC_PLLCFGR_PLLR_Pos) | RCC_PLLCFGR_PLLREN;
    RCC->CR |= RCC_CR_PLLON;
    if (!wait_bits(&RCC->CR, RCC_CR_PLLRDY, RCC_CR_PLLRDY))
    {
        use_hsi();
        return;
    }

    /* RM0440 §5.3.3：先设并确认 4 WS，再提高 HCLK。 */
    FLASH->ACR = (FLASH->ACR & ~FLASH_ACR_LATENCY) | FLASH_ACR_LATENCY_4WS
               | FLASH_ACR_PRFTEN | FLASH_ACR_ICEN | FLASH_ACR_DCEN;
    if (!wait_bits(&FLASH->ACR, FLASH_ACR_LATENCY, FLASH_ACR_LATENCY_4WS))
    {
        use_hsi();
        return;
    }

    /* RM0440 §7.2.7：越过 80 MHz 前先用 AHB /2，切到 PLL 后保持至少 1 µs。 */
    RCC->CFGR = (RCC->CFGR & ~RCC_CFGR_HPRE) | RCC_CFGR_HPRE_DIV2;
    RCC->CFGR = (RCC->CFGR & ~RCC_CFGR_SW) | RCC_CFGR_SW_PLL;
    if (!wait_bits(&RCC->CFGR, RCC_CFGR_SWS, RCC_CFGR_SWS_PLL))
    {
        use_hsi();
        return;
    }
    for (uint32_t cycle = 0U; cycle < TRANSITION_CYCLES; ++cycle)
    {
        __NOP();
    }

    RCC->CFGR &= ~(RCC_CFGR_HPRE | RCC_CFGR_PPRE1 | RCC_CFGR_PPRE2);
    (void)RCC->CFGR;
    /* RM0440 §7.4.26：FDCANSEL=01 选择 PLLQ。 */
    RCC->CCIPR = (RCC->CCIPR & ~RCC_CCIPR_FDCANSEL) | RCC_CCIPR_FDCANSEL_0;
    RCC->CR |= RCC_CR_CSSON;
}

/* RM0440 §7.4.4：RCC_PLLCFGR 复位值（PLLN=16，其余清零）。 */
#define RCC_PLLCFGR_RESET_VALUE 0x00001000U
/* RM0440 §7.4.3：所有时钟分频位（AHB、APB1、APB2）。 */
#define RCC_PRESCALER_MASK (RCC_CFGR_HPRE | RCC_CFGR_PPRE1 | RCC_CFGR_PPRE2)
/* RM0440 §7.4.7：清除 CSS 与振荡器就绪中断挂起标志。 */
#define RCC_CICR_CLEAR_ALL (RCC_CICR_CSSC | RCC_CICR_PLLRDYC | RCC_CICR_HSERDYC | RCC_CICR_HSIRDYC)

bool board_clock_deinit(void)
{
    /* 先确保 HSI16 运行稳定，再切离 PLL/HSE。 */
    RCC->CR |= RCC_CR_HSION;
    if (!wait_bits(&RCC->CR, RCC_CR_HSIRDY, RCC_CR_HSIRDY))
    {
        return false;
    }

    /* RM0440 §7.2.7：从 >80 MHz 的 PLL 切回低速时钟前，先经过 HCLK/2 过渡态并保持至少 1 µs。 */
    if (((RCC->CFGR & RCC_CFGR_SWS) == RCC_CFGR_SWS_PLL)
        && ((RCC->CFGR & RCC_CFGR_HPRE) < RCC_CFGR_HPRE_DIV2))
    {
        RCC->CFGR = (RCC->CFGR & ~RCC_CFGR_HPRE) | RCC_CFGR_HPRE_DIV2;
        if (!wait_bits(&RCC->CFGR, RCC_CFGR_HPRE, RCC_CFGR_HPRE_DIV2))
        {
            return false;
        }
        for (uint32_t cycle = 0U; cycle < TRANSITION_CYCLES; ++cycle)
        {
            __NOP();
        }
    }

    /* RM0440 §5.3.3、§7.4.3：降频时先切时钟源并还原分频，再降低 Flash 等待周期。 */
    RCC->CFGR = (RCC->CFGR & ~RCC_CFGR_SW) | RCC_CFGR_SW_HSI;
    if (!wait_bits(&RCC->CFGR, RCC_CFGR_SWS, RCC_CFGR_SWS_HSI))
    {
        return false;
    }

    RCC->CFGR = RCC_CFGR_SW_HSI;
    if (!wait_bits(&RCC->CFGR, RCC_PRESCALER_MASK, 0U))
    {
        return false;
    }

    /* RM0440 §5.3.3、§5.7.1：复位状态下为 16 MHz、1 WS、关闭预取、保留 I/D 缓存与 DBG_SWEN。 */
    FLASH->ACR = (FLASH->ACR & ~(FLASH_ACR_LATENCY | FLASH_ACR_PRFTEN))
               | FLASH_ACR_LATENCY_1WS | FLASH_ACR_ICEN | FLASH_ACR_DCEN;
    if (!wait_bits(&FLASH->ACR, FLASH_ACR_LATENCY, FLASH_ACR_LATENCY_1WS))
    {
        return false;
    }

    /* RM0440 §7.4.1、§7.4.4：仅在 PLL 关闭并确认 PLLRDY=0 后才允许写回 RCC_PLLCFGR 复位值。 */
    RCC->CR &= ~RCC_CR_PLLON;
    if (!wait_bits(&RCC->CR, RCC_CR_PLLRDY, 0U))
    {
        return false;
    }
    RCC->PLLCFGR = RCC_PLLCFGR_RESET_VALUE;

    /*
     * RM0440 §7.2.9、§7.4.1：CSSON 为仅置位（rs），无法由软件清零，但停止 HSE 并等待
     * HSERDY=0 会由硬件自动停用时钟故障检测器，App 重新开启 HSE 时不会误触发 NMI。
     */
    RCC->CR &= ~RCC_CR_HSEON;
    if (!wait_bits(&RCC->CR, RCC_CR_HSERDY, 0U))
    {
        return false;
    }
    RCC->CR &= ~RCC_CR_HSEBYP;
    RCC->CIER = 0U;
    RCC->CICR = RCC_CICR_CLEAR_ALL;

    /* RM0440 §7.4.26：还原外设独立时钟源选择（含 CLK48SEL、FDCANSEL）。 */
    RCC->CCIPR = 0U;
    return true;
}

board_clock_source_t board_clock_source(void)
{
    return ((RCC->CFGR & RCC_CFGR_SWS) == RCC_CFGR_SWS_PLL) ? HSE_PLL_144 : HSI_16;
}

uint32_t platform_clock_hz(void)
{
    return (board_clock_source() == HSE_PLL_144) ? PLL_SYSCLK_HZ : HSI_HZ;
}
