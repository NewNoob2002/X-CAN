#ifndef XCAN_USB_CAN_LINK_H
#define XCAN_USB_CAN_LINK_H

#include <stdbool.h>
#include <stdint.h>

#include "gs_usb.h"
#include "usb_if.h"

/* 帧暂无法提交（CAN 无空间或发送启动失败）时的重试间隔。 */
#define USB_CAN_LINK_RETRY_MS 1U

/**
 * gs_usb 批量端点与 CAN 之间的收发状态机。成员仅供实现访问。
 *
 * 交接规则：USB 回调在中断内执行，任务无法打断它；任务访问“共享”成员时用
 * osal_critical_enter() 屏蔽该中断。缓冲归属：rx_posted/tx_posted 为真时归驱动。
 */
typedef struct
{
    gs_usb_t * p_gs;

    /* 中断与任务共享。 */
    bool     ready;
    bool     rx_posted;
    bool     tx_posted;
    uint32_t rx_length; /* 已完成、任务尚未取走的接收长度；0 表示无 */
    uint32_t epoch;     /* 每次变为不可用时递增，用于识别作废的帧 */

    /* 仅 CAN 任务访问。 */
    uint32_t held_length; /* 待提交给 CAN 的主机帧长度；0 表示无 */
    uint32_t held_epoch;
    uint32_t held_session;
    bool     held_was_busy;
    uint32_t tx_length; /* 已编码、尚未交给驱动的上送帧长度；0 表示无 */
    uint32_t tx_epoch;
    uint32_t tx_session;

    uint8_t rx_buffer[USB_BULK_TRANSFER_MAX];
    uint8_t tx_buffer[USB_BULK_TRANSFER_MAX];
} usb_can_link_t;

/** @brief 在启动 USB 之前初始化。p_gs 须始终有效。 */
void usb_can_link_init(usb_can_link_t * p_link, gs_usb_t * p_gs);

/** @brief USB 中断内调用：对应 usb_callbacks_t::on_ready。 */
void usb_can_link_on_ready(usb_can_link_t * p_link, bool ready);

/** @brief USB 中断内调用：对应 usb_callbacks_t::on_bulk_received。 */
void usb_can_link_on_bulk_received(usb_can_link_t * p_link, uint32_t length);

/** @brief USB 中断内调用：对应 usb_callbacks_t::on_bulk_sent。 */
void usb_can_link_on_bulk_sent(usb_can_link_t * p_link);

/**
 * @brief CAN 任务执行一轮：应用启停、主机→CAN、CAN→主机、挂接收。
 * @return 建议的最长等待毫秒数；OSAL_WAIT_FOREVER 表示只需等待通知。
 */
uint32_t usb_can_link_step(usb_can_link_t * p_link);

#endif
