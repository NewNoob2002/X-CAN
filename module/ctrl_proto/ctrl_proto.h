#ifndef XCAN_CTRL_PROTO_H
#define XCAN_CTRL_PROTO_H

#include "usb_if.h"

#include <stdbool.h>
#include <stdint.h>

#define CTRL_PROTO_VERSION             1U

/* 接口 1 厂商控制请求编号（详见 docs/protocol/control.md）。 */
#define CTRL_PROTO_REQ_GET_INFO        0x01U
#define CTRL_PROTO_REQ_GET_STATUS      0x02U
#define CTRL_PROTO_REQ_ENTER_BOOT      0x10U
#define CTRL_PROTO_REQ_INJECT_BASE     0x20U

/* 固定载荷长度（字节）。 */
#define CTRL_PROTO_DEVICE_ID_LEN       12U
#define CTRL_PROTO_INFO_LEN            24U
#define CTRL_PROTO_STATUS_LEN          20U

/* 能力位图定义：本版本仅支持 GET_INFO 与 GET_STATUS，保留扩展位恒为 0。 */
#define CTRL_PROTO_CAP_ENTER_BOOT      (1U << 0)
#define CTRL_PROTO_CAP_INJECT          (1U << 1)
#define CTRL_PROTO_CAP_SUPPORTED_MASK  0U

/* GET_STATUS 中 can_state 的线协议枚举值。 */
#define CTRL_PROTO_CAN_STATE_ERROR_ACTIVE   0U
#define CTRL_PROTO_CAN_STATE_ERROR_WARNING  1U
#define CTRL_PROTO_CAN_STATE_ERROR_PASSIVE  2U
#define CTRL_PROTO_CAN_STATE_BUS_OFF        3U
#define CTRL_PROTO_CAN_STATE_STOPPED        4U

/**
 * 设备静态信息，由集成层提供常量快照。
 */
typedef struct
{
    uint8_t  fw_major;
    uint8_t  fw_minor;
    uint8_t  fw_patch;
    uint8_t  hw_revision;
    uint32_t capabilities; /* 输出时按 CTRL_PROTO_CAP_SUPPORTED_MASK 过滤 */
    uint8_t  device_id[CTRL_PROTO_DEVICE_ID_LEN];
} ctrl_proto_info_t;

/**
 * 设备运行状态快照，由集成层采集后传入。
 */
typedef struct
{
    uint32_t uptime_ms;
    bool     b_termination_on;
    bool     b_clock_fault;
    uint8_t  can_state; /* CTRL_PROTO_CAN_STATE_* */
    uint32_t can_rx_dropped;
    uint32_t usb_rx_rejected;
    uint32_t log_dropped;
} ctrl_proto_status_t;

/**
 * @brief 处理接口 1 的 X-CAN 厂商控制请求。
 *
 * 在 USB 中断上下文执行，无内部状态且不依赖其他模块。
 * wValue 必须为 0；IN 请求的 wLength 小于载荷长度时按 USB 惯例返回截断前缀。
 * 保留编号（0x10 ENTER_BOOT 及 0x20 起的注入请求）本版本一律返回 false（STALL）。
 *
 * @param p_request USB 厂商控制请求头。
 * @param[out] p_data IN 请求输出缓冲；当最终返回长度为 0 时不访问。
 * @param[out] p_length 实际写入 p_data 的字节数。
 * @param p_info GET_INFO 所需的静态设备信息；其他请求可为 NULL。
 * @param p_status GET_STATUS 所需的状态快照；其他请求可为 NULL。
 * @return 请求合法且处理成功返回 true；否则返回 false（由驱动回 STALL）。
 */
bool ctrl_proto_on_control (usb_control_request_t const * p_request,
                            uint8_t * p_data,
                            uint32_t * p_length,
                            ctrl_proto_info_t const * p_info,
                            ctrl_proto_status_t const * p_status);

#endif /* XCAN_CTRL_PROTO_H */

/*** end of file ***/
