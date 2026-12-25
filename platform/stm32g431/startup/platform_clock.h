#ifndef XCAN_PLATFORM_CLOCK_H
#define XCAN_PLATFORM_CLOCK_H

#include <stdint.h>

/**
 * @brief 读取 BSP 提供的当前运行频率，时钟初始化完毕后调用。
 * @return SYSCLK、HCLK 和 PCLK 共同的频率，单位 Hz。
 */
uint32_t platform_clock_hz(void);

#endif
