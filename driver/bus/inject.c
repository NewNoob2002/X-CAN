/*
 * interface/inject_if.h 的 STM32G431 错误注入驱动。
 *
 * 硬件通路（原理图第 4 页、RM0440 §11.3.9、§24、§30、§12、§13）：
 *  - PA0(模拟) → COMP3(INM=VREFINT, HYST=3, SCALEN=1) → comp3_out；
 *  - comp3_out → TIM2_ETR(AF1.ETRSEL=3, 下降沿触发 OPM 组合 PWM2) → PA1(TIM2_CH2)；
 *  - comp3_out → TIM4_TI1(TISEL=3, TI1F_ED 双边沿复位, PSC=1) → IC1 隐性 / IC2 显性 / CC3 空闲；
 *  - DMA1_Ch2(TIM2_CH2, DMAMUX req 57) 在脉宽起点(CCR2)开启 TIM4->DIER.CC2DE，
 *    DMA1_Ch1(TIM4_CH2, DMAMUX req 68) 单次锁存脉冲开始后的首个上升沿 CCR2，防后续错误标志覆盖。
 */
#include "inject.h"

#include <stddef.h>

#include "inject_logic.h"
#include "inject_port_if.h"
#include "platform_clock.h"
#include "stm32g431xx.h"

/* 架构 §5、FreeRTOSConfig.h：优先级 4 高于 configMAX_SYSCALL(5)，绝不调用 RTOS 接口。 */
#define INJECT_IRQ_PRIORITY 4U

/* DS12589 Rev 6 §5.3.21 表 73：tSTART_SCALER 最大 200 µs（覆盖 tSTART 最大 5 µs）。 */
#define COMP_SCALER_START_US 200U

/* RM0440 §11.3.9 表 75/77、§30.5.26–27：ETRSEL=3、TI1SEL=3 均选择 comp3_out。 */
#define TIM2_ETRSEL_COMP3 (3U << TIM1_AF1_ETRSEL_Pos)
#define TIM4_TI1SEL_COMP3 (3U << TIM_TISEL_TI1SEL_Pos)

/*
 * RM0440 §30.5.3：始终保持 ETP=1（下降沿）与 TS=ETRF(111)，使 ETR 同步器在隐性态稳态为 0，
 * 避免开关 SMS=0110（触发模式）时因极性切换产生伪触发。
 */
#define TIM2_SMCR_IDLE    (TIM_SMCR_ETP | TIM_SMCR_TS_2 | TIM_SMCR_TS_1 | TIM_SMCR_TS_0)
#define TIM2_SMCR_TRIGGER (TIM2_SMCR_IDLE | TIM_SMCR_SMS_2 | TIM_SMCR_SMS_1)

/* RM0440 §30.4.13、§30.5.7：OC1M=0110(PWM1)，OC2M=1101(组合 PWM2，OC2REFC=OC1REF AND OC2REF)。 */
#define TIM2_CCMR1_COMBINED_PWM \
    (TIM_CCMR1_OC1M_2 | TIM_CCMR1_OC1M_1 | TIM_CCMR1_OC2M_3 | TIM_CCMR1_OC2M_2 | TIM_CCMR1_OC2M_0)

/* RM0440 §30.5.7/11/3：TIM4 IC1 下降沿测隐性、IC2 上升沿测显性、TI1F_ED 双边沿复位计数器。 */
#define TIM4_CCMR1_CAPTURE (TIM_CCMR1_CC1S_0 | TIM_CCMR1_CC2S_1)
#define TIM4_CCER_CAPTURE  (TIM_CCER_CC1E | TIM_CCER_CC1P | TIM_CCER_CC2E)
#define TIM4_SMCR_RESET_ED (TIM_SMCR_TS_2 | TIM_SMCR_SMS_2)

/* RM0440 §13.3.2 表 93：DMAMUX1 请求号。 */
#define DMAMUX_REQ_TIM2_CH2 57U
#define DMAMUX_REQ_TIM4_CH2 68U

/* RM0440 §12.6.3：Ch1 16 位 P2M（读 TIM4->CCR2）；Ch2 32 位 M2P（写 TIM4->DIER）。 */
#define DMA1_CH1_CCR_BASE (DMA_CCR_PL_1 | DMA_CCR_PL_0 | DMA_CCR_MSIZE_0 | DMA_CCR_PSIZE_0)
#define DMA1_CH2_CCR_BASE (DMA_CCR_PL_1 | DMA_CCR_PL_0 | DMA_CCR_MSIZE_1 | DMA_CCR_PSIZE_1 | DMA_CCR_DIR)

/* ES0431 §2.3.1：逐位清除单通道标志，禁用 CGIFx。 */
#define DMA1_CH1_CLEAR_FLAGS (DMA_IFCR_CTCIF1 | DMA_IFCR_CHTIF1 | DMA_IFCR_CTEIF1)
#define DMA1_CH2_CLEAR_FLAGS (DMA_IFCR_CTCIF2 | DMA_IFCR_CHTIF2 | DMA_IFCR_CTEIF2)

_Static_assert(TIM2_CCMR1_COMBINED_PWM == 0x01005060U, "TIM2 CCMR1 must match verified combined PWM2");
_Static_assert(TIM4_CCMR1_CAPTURE == 0x0201U, "TIM4 CCMR1 must match verified capture routing");
_Static_assert(TIM4_CCER_CAPTURE == 0x0013U, "TIM4 CCER must match verified edge polarities");
_Static_assert(TIM4_SMCR_RESET_ED == 0x0044U, "TIM4 SMCR must match verified TI1F_ED reset");

/* DMA1_Ch2 写入 TIM4->DIER 的常量，用于在 TIM2 CCR2 时刻开启 TIM4_CH2 单次捕获 DMA。 */
static uint32_t const s_tim4_dier_cc2de = TIM_DIER_CC2DE;

static uint32_t s_timer_hz;
static uint32_t s_tim4_hz;
static uint32_t s_arr_last;
static uint16_t s_idle_ticks;
static volatile uint16_t s_captured_ticks;
static inject_stats_t s_stats;
static bool s_capture_pending;
static bool s_initialized;

/** @brief TIM2 触发与单脉冲结束中断（优先级 4，不调用 RTOS）。 */
void TIM2_IRQHandler(void);
/** @brief TIM4 帧间空闲比较中断（优先级 4，不调用 RTOS）。 */
void TIM4_IRQHandler(void);

/** @brief 停止两个捕获辅助 DMA 通道并清标志。须在 TIM2/TIM4 相关 DMA 请求关闭后调用。 */
static void stop_dma(void)
{
    DMA1_Channel1->CCR = DMA1_CH1_CCR_BASE;
    DMA1_Channel2->CCR = DMA1_CH2_CCR_BASE;
    DMA1->IFCR = DMA1_CH1_CLEAR_FLAGS | DMA1_CH2_CLEAR_FLAGS;
}

/** @brief 装载单次 DMA：Ch2 由 TIM2_CH2 开启 TIM4 CC2DE，Ch1 锁存随后的首个上升沿 CCR2。 */
static void arm_capture_dma(void)
{
    stop_dma();
    s_captured_ticks = 0U;
    DMA1_Channel1->CNDTR = 1U;
    DMA1_Channel2->CNDTR = 1U;
    __DMB();
    DMA1_Channel1->CCR = DMA1_CH1_CCR_BASE | DMA_CCR_EN;
    DMA1_Channel2->CCR = DMA1_CH2_CCR_BASE | DMA_CCR_EN;
}

/**
 * @brief 开启 TIM4 CC3 帧间空闲等待，不复位 CNT 以保留已累计的隐性时间。
 * @param extra_dier 需一并保持的 TIM4->DIER 位（如延迟收割时的 CC2DE）。
 */
static void start_idle_wait(uint32_t extra_dier)
{
    TIM4->SR = ~TIM_SR_CC3IF;
    TIM4->DIER = extra_dier | TIM_DIER_CC3IE;
    if (((COMP3->CSR & COMP_CSR_VALUE) != 0U) && (TIM4->CNT >= s_idle_ticks))
    {
        /* 进入等待时已连续隐性满 7 位，借 CC3G 立即触发 TIM4 ISR 复核并开触发。 */
        TIM4->EGR = TIM_EGR_CC3G;
    }
}

void inject_init(void)
{
    inject_port_init();

    s_timer_hz = platform_clock_hz();
    s_tim4_hz = s_timer_hz / INJECT_TIM4_DIVISOR;
    s_stats = (inject_stats_t){ 0 };
    s_capture_pending = false;

    /* RM0440 §24.3.3：COMP 与 SYSCFG 共用时钟。不触动 TIM3 与 FDCAN 配置。 */
    RCC->APB2ENR |= RCC_APB2ENR_SYSCFGEN;
    (void)RCC->APB2ENR;
    RCC->APB1ENR1 |= RCC_APB1ENR1_TIM2EN | RCC_APB1ENR1_TIM4EN;
    (void)RCC->APB1ENR1;
    RCC->AHB1ENR |= RCC_AHB1ENR_DMA1EN | RCC_AHB1ENR_DMAMUX1EN;
    (void)RCC->AHB1ENR;

    /*
     * RM0440 §47.16.4：调试暂停内核时不冻结 TIM2/TIM4，确保在途注入脉冲仍由硬件定时结束
     * （不将总线永久拉为显性），且 DMA1 仍可锁存本次脉冲的上升沿。不触动 IWDG/TIM3 位。
     */
    DBGMCU->APB1FZR1 &= ~(DBGMCU_APB1FZR1_DBG_TIM2_STOP | DBGMCU_APB1FZR1_DBG_TIM4_STOP);

    /* RM0440 §24.3.2 表 199/200、§24.6.1：PA0(INPSEL=0) vs VREFINT(INMSEL=3)，HYST=3，SCALEN=1。 */
    COMP3->CSR = COMP_CSR_SCALEN | (3U << COMP_CSR_HYST_Pos) | (3U << COMP_CSR_INMSEL_Pos) | COMP_CSR_EN;
    uint32_t const scaler_cycles = ((s_timer_hz + 999999U) / 1000000U) * COMP_SCALER_START_US;
    for (uint32_t cycle = 0U; cycle < scaler_cycles; ++cycle)
    {
        __NOP();
    }

    /* TIM2：32 位单脉冲组合 PWM2，初始化后停在 CNT=0（< CCR2=1）保证输出恒为低。 */
    TIM2->CR1 = 0U;
    TIM2->DIER = 0U;
    TIM2->CCER = 0U;
    TIM2->PSC = 0U;
    TIM2->AF1 = TIM2_ETRSEL_COMP3;
    TIM2->SMCR = TIM2_SMCR_IDLE;
    TIM2->CCMR1 = TIM2_CCMR1_COMBINED_PWM;
    TIM2->CCR2 = 1U;
    TIM2->CCR1 = 2U;
    TIM2->ARR = 3U;
    TIM2->EGR = TIM_EGR_UG;
    TIM2->SR = 0U;
    TIM2->CR1 = TIM_CR1_OPM | TIM_CR1_URS;
    TIM2->CCER = TIM_CCER_CC2E;

    /* TIM4：16 位自由运行，PSC=1（72 MHz @ 144 MHz），双边沿复位，CC3 冻结比较识别空闲。 */
    TIM4->CR1 = 0U;
    TIM4->DIER = 0U;
    TIM4->CCER = 0U;
    TIM4->PSC = INJECT_TIM4_DIVISOR - 1U;
    TIM4->ARR = 0xFFFFU;
    TIM4->TISEL = TIM4_TI1SEL_COMP3;
    TIM4->CCMR1 = TIM4_CCMR1_CAPTURE;
    TIM4->CCMR2 = 0U;
    TIM4->SMCR = TIM4_SMCR_RESET_ED;
    TIM4->CCR3 = INJECT_TIM4_IDLE_MAX_TICKS;
    TIM4->EGR = TIM_EGR_UG;
    TIM4->SR = 0U;
    TIM4->CCER = TIM4_CCER_CAPTURE;
    TIM4->CR1 = TIM_CR1_URS | TIM_CR1_CEN;

    /* RM0440 §13.4.3：先配置关闭态 DMA 通道，再配 DMAMUX，启动任务时再置 EN。 */
    DMA1_Channel1->CCR = 0U;
    DMA1_Channel1->CPAR = (uint32_t)&TIM4->CCR2;
    DMA1_Channel1->CMAR = (uint32_t)&s_captured_ticks;
    DMA1_Channel1->CNDTR = 0U;
    DMA1_Channel1->CCR = DMA1_CH1_CCR_BASE;
    DMAMUX1_Channel0->CCR = DMAMUX_REQ_TIM4_CH2;

    DMA1_Channel2->CCR = 0U;
    DMA1_Channel2->CPAR = (uint32_t)&TIM4->DIER;
    DMA1_Channel2->CMAR = (uint32_t)&s_tim4_dier_cc2de;
    DMA1_Channel2->CNDTR = 0U;
    DMA1_Channel2->CCR = DMA1_CH2_CCR_BASE;
    DMAMUX1_Channel1->CCR = DMAMUX_REQ_TIM2_CH2;
    DMA1->IFCR = DMA1_CH1_CLEAR_FLAGS | DMA1_CH2_CLEAR_FLAGS;

    NVIC_SetPriority(TIM2_IRQn, INJECT_IRQ_PRIORITY);
    NVIC_SetPriority(TIM4_IRQn, INJECT_IRQ_PRIORITY);
    NVIC_ClearPendingIRQ(TIM2_IRQn);
    NVIC_ClearPendingIRQ(TIM4_IRQn);
    NVIC_EnableIRQ(TIM2_IRQn);
    NVIC_EnableIRQ(TIM4_IRQn);

    s_initialized = true;
}

bool inject_start(inject_request_t const * p_request)
{
    if (!s_initialized)
    {
        return false;
    }

    inject_plan_t plan;
    if (!inject_logic_plan(p_request, s_timer_hz, &plan))
    {
        return false;
    }

    /* 驱动独立限幅：写寄存器前再次确认硬件脉宽绝不超过 500 µs。 */
    uint32_t const max_width_ticks = inject_logic_max_width_ticks(s_timer_hz);
    uint32_t const ccr2 = (plan.ccr2 < 1U) ? 1U : plan.ccr2;
    uint32_t width_ticks = (plan.ccr1 > ccr2) ? (plan.ccr1 - ccr2) : 1U;
    if (max_width_ticks == 0U)
    {
        return false;
    }
    if (width_ticks > max_width_ticks)
    {
        width_ticks = max_width_ticks;
    }
    uint32_t const ccr1 = ccr2 + width_ticks;
    uint32_t const arr_last = (plan.arr_last > ccr1) ? plan.arr_last : (ccr1 + 1U);
    uint32_t const arr_first = (plan.count == 1U) ? arr_last
                             : ((plan.arr_multi > ccr1) ? plan.arr_multi : (ccr1 + 1U));

    /* 临界区涵盖状态检查、定时器装载与置 ARM，防止与任意中断中的 inject_abort 竞态。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    if (s_stats.running)
    {
        __set_PRIMASK(primask);
        return false;
    }

    /* 先确保 TIM2 停机、无触发且 CNT=0（OC2REFC=0），再把 PA1 切给 TIM2_CH2 并置 ARM。 */
    TIM2->SMCR = TIM2_SMCR_IDLE;
    TIM2->DIER = 0U;
    TIM2->CR1 = TIM_CR1_OPM | TIM_CR1_URS;
    TIM2->CCR2 = ccr2;
    TIM2->CCR1 = ccr1;
    TIM2->ARR = arr_first;
    TIM2->EGR = TIM_EGR_UG;
    TIM2->SR = 0U;
    TIM2->CCER = TIM_CCER_CC2E;
    __DSB();

    TIM4->DIER = 0U;
    s_arr_last = arr_last;
    s_idle_ticks = plan.idle_ticks;
    s_capture_pending = false;
    inject_logic_stats_start(&s_stats, plan.count);
    arm_capture_dma();

    NVIC_ClearPendingIRQ(TIM2_IRQn);
    NVIC_ClearPendingIRQ(TIM4_IRQn);

    /* TIM2_CH2 输出已确认为低，此时切换 PA1 到 AF1 并置 ARM 无毛刺。 */
    inject_port_arm();

    if (!plan.frame_sync)
    {
        /* 立即模式：不依赖帧空闲，直接启动单脉冲，允许在总线传帧期间注入。 */
        TIM2->DIER = TIM_DIER_CC2DE | TIM_DIER_UIE;
        TIM2->CR1 = TIM_CR1_OPM | TIM_CR1_URS | TIM_CR1_CEN;
    }
    else
    {
        /* 帧同步模式：清零 TIM4->CNT，强制观测满 7 个标称位隐性后再由 TIM4 ISR 开触发。 */
        TIM4->CCR3 = plan.idle_ticks;
        TIM4->CNT = 0U;
        TIM4->SR = ~(TIM_SR_CC3IF | TIM_SR_CC2IF | TIM_SR_CC1IF | TIM_SR_TIF);
        TIM4->DIER = TIM_DIER_CC3IE;
    }

    __set_PRIMASK(primask);
    return true;
}

void inject_abort(void)
{
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    /* 先撤 ARM 再收回 PA1 为低电平输出，立即终止物理总线驱动。 */
    inject_port_disarm();
    if (!s_initialized)
    {
        __set_PRIMASK(primask);
        return;
    }

    /* 关触发、停计数、清 CNT 令内部 OC2REFC 归零，杜绝任何后续脉冲。 */
    TIM2->SMCR = TIM2_SMCR_IDLE;
    TIM2->DIER = 0U;
    TIM2->CR1 = TIM_CR1_OPM | TIM_CR1_URS;
    TIM2->EGR = TIM_EGR_UG;
    TIM2->SR = 0U;

    TIM4->DIER = 0U;
    TIM4->SR = ~(TIM_SR_CC3IF | TIM_SR_CC2IF | TIM_SR_CC1IF | TIM_SR_TIF);

    if (s_capture_pending && (DMA1_Channel1->CNDTR == 0U))
    {
        __DMB();
        inject_logic_record_sample(&s_stats, s_captured_ticks, true);
    }
    s_capture_pending = false;
    stop_dma();

    s_stats.running = false;
    NVIC_ClearPendingIRQ(TIM2_IRQn);
    NVIC_ClearPendingIRQ(TIM4_IRQn);
    __DSB();
    __ISB();

    __set_PRIMASK(primask);
}

void inject_get_result(inject_result_t * p_result)
{
    if (p_result == NULL)
    {
        return;
    }

    uint32_t const primask = __get_PRIMASK();
    __disable_irq();
    inject_stats_t const snapshot = s_stats;
    uint32_t const tim4_hz = s_tim4_hz;
    __set_PRIMASK(primask);

    inject_logic_to_result(&snapshot, tim4_hz, p_result);
}

void TIM2_IRQHandler(void)
{
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    uint32_t const dier = TIM2->DIER;
    uint32_t const active = TIM2->SR & dier;

    if ((active & TIM_SR_TIF) != 0U)
    {
        /* 帧起始沿已启动 TIM2：在到达 ARR 前先关触发，消除停机后被帧内边沿重触发的窗口。 */
        TIM2->SR = ~TIM_SR_TIF;
        TIM2->SMCR = TIM2_SMCR_IDLE;
        TIM2->DIER = dier & ~TIM_DIER_TIE;
    }

    if ((active & TIM_SR_UIF) != 0U)
    {
        TIM2->SR = ~TIM_SR_UIF;
        TIM2->SMCR = TIM2_SMCR_IDLE;
        TIM2->DIER = 0U;

        if (s_stats.running)
        {
            bool const captured = (DMA1_Channel1->CNDTR == 0U);
            __DMB();
            uint16_t const ticks = s_captured_ticks;
            inject_logic_complete_pulse(&s_stats);

            if (!s_stats.running)
            {
                inject_port_disarm();
                TIM4->DIER = 0U;
                stop_dma();
                s_capture_pending = false;
                inject_logic_record_sample(&s_stats, ticks, captured);
            }
            else
            {
                if (s_stats.remaining == 1U)
                {
                    TIM2->ARR = s_arr_last;
                }
                if (captured)
                {
                    TIM4->DIER = 0U;
                    inject_logic_record_sample(&s_stats, ticks, true);
                    s_capture_pending = false;
                    arm_capture_dma();
                    start_idle_wait(0U);
                }
                else
                {
                    /* 总线仍处显性（如连带错误标志）：留着 DMA1_Ch1 锁存首上升沿，下一次空闲时收割。 */
                    DMA1_Channel2->CCR = DMA1_CH2_CCR_BASE;
                    DMA1->IFCR = DMA1_CH2_CLEAR_FLAGS;
                    s_capture_pending = true;
                    start_idle_wait(TIM_DIER_CC2DE);
                }
            }
        }
    }

    __set_PRIMASK(primask);
}

void TIM4_IRQHandler(void)
{
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    uint32_t const active = TIM4->SR & TIM4->DIER;
    if ((active & TIM_SR_CC3IF) == 0U)
    {
        __set_PRIMASK(primask);
        return;
    }

    /* 先关 CC3IE 并清边沿标志，用于复核打开 TIM2 触发期间是否恰逢帧起始沿。 */
    TIM4->DIER = 0U;
    TIM4->SR = ~(TIM_SR_CC3IF | TIM_SR_CC1IF | TIM_SR_TIF);

    if (!s_stats.running)
    {
        __set_PRIMASK(primask);
        return;
    }

    bool rx_recessive = (COMP3->CSR & COMP_CSR_VALUE) != 0U;
    uint32_t cnt = TIM4->CNT;

    if (!rx_recessive && (cnt >= s_idle_ticks))
    {
        /* 连续显性满 7 位并非帧间隐性，继续等待且不计 missed。 */
        TIM4->DIER = s_capture_pending ? (TIM_DIER_CC2DE | TIM_DIER_CC3IE) : TIM_DIER_CC3IE;
        __set_PRIMASK(primask);
        return;
    }

    if (s_capture_pending)
    {
        bool const captured = (DMA1_Channel1->CNDTR == 0U);
        __DMB();
        inject_logic_record_sample(&s_stats, s_captured_ticks, captured);
        s_capture_pending = false;
        arm_capture_dma();
        rx_recessive = (COMP3->CSR & COMP_CSR_VALUE) != 0U;
        cnt = TIM4->CNT;
    }

    if (!rx_recessive || (cnt < s_idle_ticks))
    {
        if (!rx_recessive)
        {
            inject_logic_record_missed(&s_stats);
        }
        TIM4->SR = ~TIM_SR_CC3IF;
        TIM4->DIER = TIM_DIER_CC3IE;
        __set_PRIMASK(primask);
        return;
    }

    TIM2->SR = 0U;
    TIM2->DIER = TIM_DIER_CC2DE | TIM_DIER_TIE | TIM_DIER_UIE;
    TIM2->SMCR = TIM2_SMCR_TRIGGER;
    __DSB();

    /*
     * 复查竞态窗口：若帧起始沿落在写 SMCR 之前，RX 已变显性（或 TIM4 检到边沿）但 TIM2 未启动，
     * 必须立即撤销触发并计 missed，绝不遗留“已开触发却错过帧起始”的状态。
     */
    if (((COMP3->CSR & COMP_CSR_VALUE) == 0U)
        || ((TIM4->SR & (TIM_SR_CC1IF | TIM_SR_TIF)) != 0U))
    {
        if (((TIM2->CR1 & TIM_CR1_CEN) == 0U) && ((TIM2->SR & TIM_SR_TIF) == 0U))
        {
            TIM2->SMCR = TIM2_SMCR_IDLE;
            TIM2->DIER = 0U;
            __DSB();
            if (((TIM2->CR1 & TIM_CR1_CEN) == 0U) && ((TIM2->SR & TIM_SR_TIF) == 0U))
            {
                inject_logic_record_missed(&s_stats);
                TIM4->SR = ~TIM_SR_CC3IF;
                TIM4->DIER = TIM_DIER_CC3IE;
                __set_PRIMASK(primask);
                return;
            }
            /* 撤销瞬间已命中帧起始沿：恢复 DMA 与更新中断，让本次脉冲正常完成。 */
            TIM2->DIER = TIM_DIER_CC2DE | TIM_DIER_UIE;
        }
    }

    __set_PRIMASK(primask);
}
