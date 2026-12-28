#ifndef XCAN_BOARD_CLOCK_H
#define XCAN_BOARD_CLOCK_H

#include <stdbool.h>

typedef enum
{
    HSI_16,
    HSE_PLL_144
} board_clock_source_t;

/** @brief App 从复位时钟启动时配置系统时钟，HSE 或 PLL 失败时使用 HSI16。 */
void board_clock_init(void);

/**
 * @brief 将系统时钟、分频、PLL、HSE 与 Flash 等待周期恢复到复位状态，供 Boot 跳转前调用。
 *        RM0440 §7.4.1：RCC_CR.CSSON 为仅置位（rs）直至系统复位清除；停止 HSE 后硬件自动关闭 CSS 检测器。
 * @return 所有硬件状态确认完成返回 true，任一等待超时返回 false。
 */
bool board_clock_deinit(void);

/**
 * @brief 查询初始化完成后的时钟源。
 * @return HSE_PLL_144 才允许启用 CAN 和 USB。
 */
board_clock_source_t board_clock_source(void);

#endif
