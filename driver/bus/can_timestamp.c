/*
 * can_if.h 的时间戳：TIM3 以 1 MHz 自由运行，溢出中断扩展到 32 位。
 * 选 TIM3 是因为 FDCAN 能直接用它作外部时间戳（RM0440 §44.3.4 "Timestamp generation"，
 * §44.4.8 FDCAN_TSCC.TSS=10 取 tim3_cnt[0:15]），M3 使用。TIM2 保留给错误注入。
 */
#include "can_timestamp.h"

#include "can_if.h"
#include "stm32g431xx.h"

#define TICK_HZ 1000000U
/* 读取端能补偿未处理的溢出，只需在一个周期（65 ms）内进入中断；不调用 RTOS。 */
#define IRQ_PRIORITY 10U

static volatile uint32_t s_overflows;

void TIM3_IRQHandler(void);

void can_timestamp_init(uint32_t timer_hz)
{
    RCC->APB1ENR1 |= RCC_APB1ENR1_TIM3EN;
    (void)RCC->APB1ENR1;

    TIM3->CR1 = TIM_CR1_URS; /* 只有溢出置 UIF */
    TIM3->PSC = (timer_hz / TICK_HZ) - 1U;
    TIM3->ARR = 0xFFFFU;
    TIM3->EGR = TIM_EGR_UG; /* 装载预分频器 */
    TIM3->SR = 0U;
    s_overflows = 0U;
    TIM3->DIER = TIM_DIER_UIE;

    NVIC_SetPriority(TIM3_IRQn, IRQ_PRIORITY);
    NVIC_ClearPendingIRQ(TIM3_IRQn);
    NVIC_EnableIRQ(TIM3_IRQn);
    TIM3->CR1 = TIM_CR1_URS | TIM_CR1_CEN;
}

uint32_t can_timestamp_us(void)
{
    /* 屏蔽全部中断，使溢出计数、UIF 与 CNT 的组合一致；仅数条指令。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    uint32_t high = s_overflows;
    uint32_t low = TIM3->CNT;
    if ((TIM3->SR & TIM_SR_UIF) != 0U)
    {
        /* 溢出尚未被中断处理（调用者屏蔽了它或优先级更高）。 */
        ++high;
        low = TIM3->CNT;
    }

    __set_PRIMASK(primask);
    return (high << 16) | (low & 0xFFFFU);
}

void TIM3_IRQHandler(void)
{
    /* 清标志与累加之间不得被读取者插入。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();
    if ((TIM3->SR & TIM_SR_UIF) != 0U)
    {
        TIM3->SR = ~TIM_SR_UIF;
        ++s_overflows;
    }
    __set_PRIMASK(primask);
}
