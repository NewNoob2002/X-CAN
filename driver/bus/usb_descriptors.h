#ifndef XCAN_USB_DESCRIPTORS_H
#define XCAN_USB_DESCRIPTORS_H

#include <stdint.h>

#include "usb_desc_profile.h"

/*
 * 警告：1209:0001 是 pid.codes 的测试 ID，仅限内部测试，严禁随产品发布。
 * 公开发布前必须换成正式分配的 VID/PID。
 */
#define USB_DESC_VID             0x1209U
#define USB_DESC_PID             0x0001U

#define USB_DESC_EP_IN           0x81U
#define USB_DESC_EP_OUT          0x02U
#define USB_DESC_INTERFACE_COUNT 2U

#define USB_DESC_CONFIG_SIZE     41U
#define USB_DESC_MSOS_SIZE       338U

extern uint8_t const g_usb_desc_device[USB_DESC_DEVICE_SIZE];
extern uint8_t const g_usb_desc_config[USB_DESC_CONFIG_SIZE];
extern uint8_t const g_usb_desc_bos[USB_DESC_BOS_SIZE];

/** @brief 返回 MS OS 2.0 描述符集，长度为 USB_DESC_MSOS_SIZE。 */
uint8_t const * usb_desc_msos(void);

#endif
