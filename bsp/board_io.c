#include "board_io.h"

#include "can_port_if.h"
#include "inject_port_if.h"
#include "led_if.h"
#include "platform_clock.h"
#include "stm32g431xx.h"

#define LED_PINS (GPIO_BSRR_BS11 | GPIO_BSRR_BS12 | GPIO_BSRR_BS0 | GPIO_BSRR_BS1)
#define LED_MODES (GPIO_MODER_MODE11 | GPIO_MODER_MODE12 | GPIO_MODER_MODE0 | GPIO_MODER_MODE1)
#define LED_OUTPUTS (GPIO_MODER_MODE11_0 | GPIO_MODER_MODE12_0 | GPIO_MODER_MODE0_0 | GPIO_MODER_MODE1_0)

#define FDCAN_AF 9U
#define INJECT_TIM2_AF 1U
#define CAN_MODE_CHANGE_US 20U

void board_io_init(void)
{
    /* 安全态已开启 GPIOB；先置高锁存，避免开启低有效 LED 时闪烁。 */
    GPIOB->BSRR = LED_PINS;
    GPIOB->OTYPER &= ~LED_PINS;
    GPIOB->PUPDR &= ~GPIO_PUPDR_PUPD2;
    GPIOB->MODER = (GPIOB->MODER & ~(LED_MODES | GPIO_MODER_MODE2)) | LED_OUTPUTS;
}

void led_set(led_id_t led, bool on)
{
    static const uint16_t pins[LED_COUNT] = {
        [LED_CAN_TX] = GPIO_BSRR_BS11,
        [LED_CAN_RX] = GPIO_BSRR_BS12,
        [LED_STATUS] = GPIO_BSRR_BS0,
        [LED_ERROR] = GPIO_BSRR_BS1
    };

    if ((uint32_t)led < LED_COUNT)
    {
        uint32_t pin = pins[led];
        GPIOB->BSRR = on ? (pin << 16U) : pin;
    }
}

bool board_termination_closed(void)
{
    return (GPIOB->IDR & GPIO_IDR_ID2) != 0U;
}

void can_port_connect(void)
{
    /* STM32G431 数据手册表 13、原理图第 4 页：PB8/PB9 为 FDCAN1 AF9。 */
    GPIOB->AFR[1] = (GPIOB->AFR[1] & ~(GPIO_AFRH_AFSEL8 | GPIO_AFRH_AFSEL9))
                  | (FDCAN_AF << GPIO_AFRH_AFSEL8_Pos) | (FDCAN_AF << GPIO_AFRH_AFSEL9_Pos);
    /* 数据手册 §5.3.14：TXD 选高速 GPIO，避免 8 Mbit/s 下边沿占去过多位时间。 */
    GPIOB->OSPEEDR = (GPIOB->OSPEEDR & ~GPIO_OSPEEDR_OSPEED9) | GPIO_OSPEEDR_OSPEED9_1;
    GPIOB->MODER = (GPIOB->MODER & ~(GPIO_MODER_MODE8 | GPIO_MODER_MODE9))
                 | GPIO_MODER_MODE8_1 | GPIO_MODER_MODE9_1;
    GPIOC->BSRR = GPIO_BSRR_BR4;
    __DSB();

    /* TCAN1044A-Q1 Rev. D §6.9、图 7-5：tMODE 最大 20 µs，期间 TX 保持隐性。 */
    uint32_t const cycles = (platform_clock_hz() / 1000000U) * CAN_MODE_CHANGE_US;
    for (uint32_t cycle = 0U; cycle < cycles; ++cycle)
    {
        __NOP();
    }
}

void can_port_disconnect(void)
{
    /* RM0440 §9.4：先请求收发器待机，再用预置高电平的 GPIO 接管 TX。 */
    GPIOC->BSRR = GPIO_BSRR_BS4;
    GPIOB->BSRR = GPIO_BSRR_BS9;
    GPIOB->MODER = (GPIOB->MODER & ~GPIO_MODER_MODE9) | GPIO_MODER_MODE9_0;
}

void inject_port_init(void)
{
    /* 原理图第 4 页、DS12589 表 12/13：PA0=COMP3_INP 模拟输入，PA1=TIM2_CH2(AF1)，PC5=ARM。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    /* 先锁存 ARM=0、INJECT=0，再配置模式；bsp_safe_state 已开启 GPIOA/GPIOC 时钟。 */
    GPIOC->BSRR = GPIO_BSRR_BR5;
    GPIOA->BSRR = GPIO_BSRR_BR1;
    __DSB();

    GPIOC->OTYPER &= ~GPIO_OTYPER_OT5;
    GPIOC->PUPDR &= ~GPIO_PUPDR_PUPD5;
    GPIOC->MODER = (GPIOC->MODER & ~GPIO_MODER_MODE5) | GPIO_MODER_MODE5_0;

    /* 预置 PA1 AF1 与高速输出（DS12589 §5.3.14），缩短 100 ns 脉宽边沿；无上下拉（外部 R5/R6 下拉）。 */
    GPIOA->AFR[0] = (GPIOA->AFR[0] & ~GPIO_AFRL_AFSEL1) | (INJECT_TIM2_AF << GPIO_AFRL_AFSEL1_Pos);
    GPIOA->OTYPER &= ~GPIO_OTYPER_OT1;
    GPIOA->OSPEEDR = (GPIOA->OSPEEDR & ~GPIO_OSPEEDR_OSPEED1) | GPIO_OSPEEDR_OSPEED1_1;
    GPIOA->PUPDR &= ~(GPIO_PUPDR_PUPD0 | GPIO_PUPDR_PUPD1);
    GPIOA->MODER = (GPIOA->MODER & ~(GPIO_MODER_MODE0 | GPIO_MODER_MODE1))
                 | GPIO_MODER_MODE0 | GPIO_MODER_MODE1_0;

    __set_PRIMASK(primask);
}

void inject_port_arm(void)
{
    /* 短暂屏蔽中断：保证 PA1 切 AF1 与置 ARM 不被撤防或同端口 MODER 写打断。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    GPIOA->MODER = (GPIOA->MODER & ~GPIO_MODER_MODE1) | GPIO_MODER_MODE1_1;
    __DSB();
    GPIOC->BSRR = GPIO_BSRR_BS5;

    __set_PRIMASK(primask);
}

void inject_port_disarm(void)
{
    /* 原理图第 4 页：先拉低 ARM 断开与非门，再把 PA1 收回低电平输出；仅用 BSRR 与原子 MODER 读改写。 */
    uint32_t const primask = __get_PRIMASK();
    __disable_irq();

    GPIOC->BSRR = GPIO_BSRR_BR5;
    GPIOA->BSRR = GPIO_BSRR_BR1;
    __DSB();
    GPIOA->MODER = (GPIOA->MODER & ~GPIO_MODER_MODE1) | GPIO_MODER_MODE1_0;

    __set_PRIMASK(primask);
}
