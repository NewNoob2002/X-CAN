#include "board_io.h"

#include "led_if.h"
#include "stm32g431xx.h"

#define LED_PINS (GPIO_BSRR_BS11 | GPIO_BSRR_BS12 | GPIO_BSRR_BS0 | GPIO_BSRR_BS1)
#define LED_MODES (GPIO_MODER_MODE11 | GPIO_MODER_MODE12 | GPIO_MODER_MODE0 | GPIO_MODER_MODE1)
#define LED_OUTPUTS (GPIO_MODER_MODE11_0 | GPIO_MODER_MODE12_0 | GPIO_MODER_MODE0_0 | GPIO_MODER_MODE1_0)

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
