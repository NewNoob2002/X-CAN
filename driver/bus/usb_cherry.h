#ifndef XCAN_USB_CHERRY_H
#define XCAN_USB_CHERRY_H

#include <stdbool.h>

#include "usb_if.h"

/*
 * USB_LP 的 NVIC 优先级（数值越小越高）。须 >= configMAX_SYSCALL_INTERRUPT_PRIORITY
 * 对应的 5 才能调用 FromISR 接口；FDCAN 将使用 5，故 USB 取 6。
 */
#define USB_CHERRY_IRQ_PRIORITY 6U

/**
 * @brief 查询最近一次被接受的 OUT 厂商控制请求的 EP0 IN 状态阶段是否仍在等待主机取走。
 * @return true 表示 EP0 状态阶段尚未结束。
 */
bool usb_cherry_ep0_status_pending(void);

/** @brief 关闭 USB 中断并断开 D+ 上拉（RM0440 §45.6.6），供系统复位前干净脱离总线。 */
void usb_cherry_disconnect(void);

#endif
