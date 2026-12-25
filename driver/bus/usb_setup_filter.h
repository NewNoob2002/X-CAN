#ifndef XCAN_USB_SETUP_FILTER_H
#define XCAN_USB_SETUP_FILTER_H

#include <stdbool.h>
#include <stdint.h>

/**
 * @brief 在请求进入 CherryUSB 核心之前拦截它处理不安全或不正确的 SETUP 包。
 * @param p_setup 8 字节 SETUP 包。
 * @return false 表示应直接 STALL。
 */
bool usb_setup_allowed(uint8_t const p_setup[8]);

#endif
