#ifndef XCAN_UART_LOG_H
#define XCAN_UART_LOG_H

#include <stdbool.h>
#include <stdint.h>

/**
 * @brief 在启动调度器前初始化 115200 8N1 的 USART1 TX。
 * @param pclk_hz APB2 实际频率，单位 Hz。
 */
void uart_log_init(uint32_t pclk_hz);

/**
 * @brief 仅从单一生产者任务入队整条消息，空间不足时计数并立即返回。
 * @param p_message 待发送字节，无须以 NUL 结尾。
 * @param length 消息字节数。
 * @return true 表示已入队，false 表示整条消息已丢弃。
 */
bool uart_log_write(char const * p_message, uint32_t length);

/**
 * @brief 由生产者任务读取累计丢弃消息数。
 * @return 丢弃消息数量，按 uint32_t 自然回绕。
 */
uint32_t uart_log_dropped_count(void);

#endif
