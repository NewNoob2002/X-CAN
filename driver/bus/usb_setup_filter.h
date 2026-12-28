#ifndef XCAN_USB_SETUP_FILTER_H
#define XCAN_USB_SETUP_FILTER_H

#include <stdbool.h>
#include <stdint.h>

#include "usb_desc_profile.h"

/**
 * @brief 按当前镜像描述符配置，在请求进入 CherryUSB 核心前拦截不安全或不正确的 SETUP 包。
 * @param p_setup 8 字节 SETUP 包。
 * @return false 表示应直接 STALL。
 */
bool usb_setup_allowed(uint8_t const p_setup[8]);

/**
 * @brief 按指定描述符配置校验 SETUP 包（便于主机单测同时覆盖 App 与 Boot 配置）。
 * @param p_setup 8 字节 SETUP 包。
 * @param p_profile 描述符配置。
 * @return false 表示应直接 STALL。
 */
bool usb_setup_allowed_for_profile(uint8_t const p_setup[8],
                                   usb_desc_profile_t const * p_profile);

#endif
