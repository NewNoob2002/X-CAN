#ifndef XCAN_USB_IF_H
#define XCAN_USB_IF_H

#include <stdbool.h>
#include <stdint.h>

#define USB_CONTROL_DATA_MAX 128U
/* 单次批量传输上限；所有合法数据帧均小于此值且不是 64 的倍数，总以短包结束。 */
#define USB_BULK_TRANSFER_MAX 128U

typedef enum
{
    USB_INTERFACE_CAN = 0,    /* gs_usb，含一对批量端点 */
    USB_INTERFACE_CONTROL = 1 /* X-CAN 控制，仅用控制传输，无端点 */
} usb_interface_t;

/** 收件人为接口的厂商请求。 */
typedef struct
{
    uint8_t interface_number; /* wIndex 低字节 */
    uint8_t request;          /* bRequest */
    uint16_t value;           /* wValue */
    uint16_t length;          /* wLength */
    bool device_to_host;
} usb_control_request_t;

/** 回调均在 USB 中断内执行，必须简短且不得阻塞。init 后内容不得改变。 */
typedef struct
{
    /**
     * 处理一个厂商请求。OUT 请求在数据收齐后调用，p_data 含 length 字节。
     * IN 请求向 p_data 写入不超过 min(length, USB_CONTROL_DATA_MAX) 字节，并置 *p_length。
     * 返回 false 时以 STALL 拒绝；length 大于 0 的 IN 请求若返回 0 字节，同样以 STALL 拒绝。
     */
    bool (*on_control)(usb_control_request_t const * p_request, uint8_t * p_data, uint32_t * p_length);
    /**
     * 可用状态变化。已配置且未挂起时为 true；复位、断开、取消配置和挂起时为 false。
     * 没有 VBUS 检测，拔线表现为挂起。
     * 变为 false 时未完成的批量传输全部作废（主机可能已收发其中一部分），缓冲归还调用方，不再有对应的完成回调。
     */
    void (*on_ready)(bool ready);
    /** usb_bulk_receive() 的一次传输结束，length 为实收字节数。 */
    void (*on_bulk_received)(uint32_t length);
    /** usb_bulk_send() 的一次传输结束，缓冲已归还。 */
    void (*on_bulk_sent)(void);
} usb_callbacks_t;

/**
 * @brief 启动 USB 设备并接通上拉。仅调用一次，要求 48 MHz 时钟已由 HSE 锁定。
 * @param p_callbacks 回调表，须始终有效。成员均不得为 NULL，没有批量端点的 Boot 可省略两个批量回调。
 * @return 参数无效或硬件启动失败时返回 false，此时上拉保持断开。
 */
bool usb_init(usb_callbacks_t const * p_callbacks);

/**
 * @brief 开始接收一次主机传输，仅限任务上下文，且只有一个调用者。
 *        未调用时端点保持 NAK，由此形成反压。端点被主机 halt 时仍可调用，清除后继续；发送同理。
 * @param p_data 接收缓冲，完成或 on_ready(false) 前归驱动所有。
 * @param capacity 容量，须为 64 的倍数且不超过 USB_BULK_TRANSFER_MAX。
 * @return 未就绪、已有接收未完成或参数无效时返回 false，不接管缓冲。
 */
bool usb_bulk_receive(uint8_t * p_data, uint32_t capacity);

/**
 * @brief 开始向主机发送一次传输，仅限任务上下文，且只有一个调用者。
 * @param p_data 发送缓冲，完成或 on_ready(false) 前归驱动所有且不得修改。
 * @param length 字节数，1 至 USB_BULK_TRANSFER_MAX，不得为 64 的倍数。
 * @return 未就绪、已有发送未完成或参数无效时返回 false，不接管缓冲。
 */
bool usb_bulk_send(uint8_t const * p_data, uint32_t length);

#endif
