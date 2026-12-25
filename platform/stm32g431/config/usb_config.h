#ifndef CHERRYUSB_CONFIG_H
#define CHERRYUSB_CONFIG_H

/* 固件不允许 printf：日志级别低于 ERROR，断言另由 driver/bus/usb_assert.h 接管。 */
#define CONFIG_USB_PRINTF(...)             ((void)0)
#define CONFIG_USB_DBG_LEVEL               (-1)

#define CONFIG_USB_ALIGN_SIZE              4
/* 链接脚本没有 noncacheable 段，G431 也没有数据缓存。 */
#define USB_NOCACHE_RAM_SECTION

#define CONFIG_USBDEV_MAX_BUS              1
#define CONFIG_USBDEV_EP_NUM               8
/* EP0 缓冲须容纳整个 MS OS 2.0 描述符集。 */
#define CONFIG_USBDEV_REQUEST_BUFFER_LEN   512

/* RM0440 §45.3：G4 的 PMA 为 1024 字节，按 2×16 位/字连续寻址。 */
#define CONFIG_USBDEV_FSDEV_PMA_ACCESS     1
#define CONFIG_USB_FSDEV_RAM_SIZE          1024

#endif
