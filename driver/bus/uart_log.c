#include "uart_log.h"

#include "ring_buffer.h"
#include "stm32g431xx.h"

#define UART_BAUD         115200U
#define UART_TX_CAPACITY  1024U
/* 架构 §5：低于 FDCAN 和 USB，高于优先级 15 的 SysTick/PendSV。 */
#define UART_IRQ_PRIORITY 14U

static uint8_t tx_storage[UART_TX_CAPACITY];
static ring_buffer_t tx_ring;
static uint32_t dropped_count;

void uart_log_init(uint32_t pclk_hz)
{
    (void)ring_buffer_init(&tx_ring, tx_storage, UART_TX_CAPACITY);
    dropped_count = 0U;

    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN;
    RCC->APB2ENR |= RCC_APB2ENR_USART1EN;
    (void)RCC->APB2ENR;

    /* RM0440 §40.8：用 PCLK2、16 倍过采样、8N1，不启用 RX 和 FIFO。 */
    RCC->CCIPR &= ~RCC_CCIPR_USART1SEL;
    USART1->CR1 = 0U;
    USART1->CR2 = 0U;
    USART1->CR3 = 0U;
    USART1->PRESC = 0U;
    USART1->BRR = (pclk_hz + UART_BAUD / 2U) / UART_BAUD;
    USART1->CR1 = USART_CR1_UE | USART_CR1_TE;

    /* 数据手册复用功能表：PA9 AF7 是 USART1_TX。 */
    GPIOA->AFR[1] = (GPIOA->AFR[1] & ~GPIO_AFRH_AFSEL9) | (7U << GPIO_AFRH_AFSEL9_Pos);
    GPIOA->OTYPER &= ~GPIO_OTYPER_OT9;
    GPIOA->MODER = (GPIOA->MODER & ~GPIO_MODER_MODE9) | GPIO_MODER_MODE9_1;

    NVIC_SetPriority(USART1_IRQn, UART_IRQ_PRIORITY);
    NVIC_ClearPendingIRQ(USART1_IRQn);
    NVIC_EnableIRQ(USART1_IRQn);
}

bool uart_log_write(char const * p_message, uint32_t length)
{
    if (length == 0U)
    {
        return true;
    }
    if (!ring_buffer_write(&tx_ring, (uint8_t const *)p_message, length))
    {
        ++dropped_count;
        return false;
    }

    /* 先发布数据再开启 TXE。ISR 若在此期间清掉使能位，任务的写入仍会重新唤起中断。 */
    USART1->CR1 |= USART_CR1_TXEIE_TXFNFIE;
    return true;
}

uint32_t uart_log_dropped_count(void)
{
    return dropped_count;
}

/** @brief 只在发送寄存器就绪时取一个字节，缓冲空时关闭 TXE 中断。 */
void USART1_IRQHandler(void)
{
    if (((USART1->CR1 & USART_CR1_TXEIE_TXFNFIE) != 0U)
        && ((USART1->ISR & USART_ISR_TXE_TXFNF) != 0U))
    {
        uint8_t byte;
        if (ring_buffer_read_byte(&tx_ring, &byte))
        {
            USART1->TDR = byte;
        }
        else
        {
            USART1->CR1 &= ~USART_CR1_TXEIE_TXFNFIE;
        }
    }
}
