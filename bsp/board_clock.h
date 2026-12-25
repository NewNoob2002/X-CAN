#ifndef XCAN_BOARD_CLOCK_H
#define XCAN_BOARD_CLOCK_H

typedef enum
{
    HSI_16,
    HSE_PLL_144
} board_clock_source_t;

/** @brief App 从复位时钟启动时配置系统时钟，HSE 或 PLL 失败时使用 HSI16。 */
void board_clock_init(void);

/**
 * @brief 查询初始化完成后的时钟源。
 * @return HSE_PLL_144 才允许启用 CAN 和 USB。
 */
board_clock_source_t board_clock_source(void);

#endif
