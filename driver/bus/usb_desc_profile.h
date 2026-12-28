#ifndef XCAN_USB_DESC_PROFILE_H
#define XCAN_USB_DESC_PROFILE_H

#include <stdbool.h>
#include <stdint.h>

#define USB_DESC_BULK_MPS         64U

/* 取 MS OS 2.0 描述符集的厂商请求：收件人为设备，wIndex = 7。 */
#define USB_DESC_MSOS_VENDOR_CODE 0x20U
#define USB_DESC_MSOS_INDEX       7U

#define USB_DESC_DEVICE_SIZE      18U
#define USB_DESC_BOS_SIZE         33U

/* 96 位 UID 的十六进制字符数。 */
#define USB_DESC_SERIAL_CHARS     24U

/**
 * 供 usb_cherry 与 usb_setup_filter 在链接期选定的 USB 描述符配置。
 * App 链接 usb_descriptors.c（双接口、一对批量端点）；
 * Boot 链接 usb_descriptors_boot.c（单接口、无端点）。
 */
typedef struct
{
    uint8_t const * p_device;
    uint8_t const * p_config;
    uint8_t const * p_bos;
    uint16_t        bos_size;
    uint8_t const * p_msos;
    uint16_t        msos_size;
    uint8_t         interface_count;
    bool            has_bulk_endpoints;
    uint8_t         ep_in;
    uint8_t         ep_out;
} usb_desc_profile_t;

/** @brief 返回当前镜像链接的描述符配置（App 或 Boot）。 */
usb_desc_profile_t const * usb_desc_profile(void);

/** @brief 按 UID 生成序列号字符串，须在枚举开始前调用。 */
void usb_desc_set_serial(uint32_t const uid[3]);

/** @brief 返回字符串描述符内容；索引无效时返回 NULL。索引 0 为 LANGID。 */
char const * usb_desc_string(uint8_t index);

#endif
