#ifndef XCAN_USB_DESCRIPTORS_H
#define XCAN_USB_DESCRIPTORS_H

#include <stdint.h>

/*
 * 警告：1209:0001 是 pid.codes 的测试 ID，仅限内部测试，严禁随产品发布。
 * 公开发布前必须换成正式分配的 VID/PID。
 */
#define USB_DESC_VID             0x1209U
#define USB_DESC_PID             0x0001U

#define USB_DESC_EP_IN           0x81U
#define USB_DESC_EP_OUT          0x02U
#define USB_DESC_BULK_MPS        64U
#define USB_DESC_INTERFACE_COUNT 2U

/* 取 MS OS 2.0 描述符集的厂商请求：收件人为设备，wIndex = 7。 */
#define USB_DESC_MSOS_VENDOR_CODE 0x20U
#define USB_DESC_MSOS_INDEX       7U

#define USB_DESC_DEVICE_SIZE     18U
#define USB_DESC_CONFIG_SIZE     41U
#define USB_DESC_BOS_SIZE        33U
#define USB_DESC_MSOS_SIZE       338U

/* 96 位 UID 的十六进制字符数。 */
#define USB_DESC_SERIAL_CHARS    24U

extern uint8_t const g_usb_desc_device[USB_DESC_DEVICE_SIZE];
extern uint8_t const g_usb_desc_config[USB_DESC_CONFIG_SIZE];
extern uint8_t const g_usb_desc_bos[USB_DESC_BOS_SIZE];

/** @brief 返回 MS OS 2.0 描述符集，长度为 USB_DESC_MSOS_SIZE。 */
uint8_t const * usb_desc_msos(void);

/** @brief 按 UID 生成序列号字符串，须在枚举开始前调用。 */
void usb_desc_set_serial(uint32_t const uid[3]);

/** @brief 返回字符串描述符内容；索引无效时返回 NULL。索引 0 为 LANGID。 */
char const * usb_desc_string(uint8_t index);

#endif
