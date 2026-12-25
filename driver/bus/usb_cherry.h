#ifndef XCAN_USB_CHERRY_H
#define XCAN_USB_CHERRY_H

#include "usb_if.h"

/*
 * USB_LP 的 NVIC 优先级（数值越小越高）。须 >= configMAX_SYSCALL_INTERRUPT_PRIORITY
 * 对应的 5 才能调用 FromISR 接口；FDCAN 将使用 5，故 USB 取 6。
 */
#define USB_CHERRY_IRQ_PRIORITY 6U

#endif
