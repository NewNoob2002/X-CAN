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

/**
 * @brief 等到两次控制传输之间再屏蔽 USB 中断，供 Boot 在擦写 Flash 前调用。
 *
 * CTR_RX 未处理时硬件不应答新的 SETUP（RM0440 §45.5.2），主机连续重试三次即报错，远短于擦一页的时间。
 * 从空闲开始停顿时，下一个 SETUP 仍由硬件应答，其后只是 NAK 等待。
 * 主机中途放弃传输时等待约 20 ms 后照常屏蔽。
 */
void usb_cherry_quiesce(void);

/** @brief 恢复 USB 中断，与 usb_cherry_quiesce() 成对使用。 */
void usb_cherry_resume(void);

#endif
