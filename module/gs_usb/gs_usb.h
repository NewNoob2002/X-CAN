#ifndef XCAN_GS_USB_H
#define XCAN_GS_USB_H

#include "can_if.h"
#include "usb_if.h"

#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

/* 线协议版本与帧长常量（依据 Linux drivers/net/can/usb/gs_usb.c）。 */
#define GS_USB_SW_VERSION         2U
#define GS_USB_HW_VERSION         1U
#define GS_USB_FRAME_LEN_CLASSIC  20U
#define GS_USB_FRAME_LEN_CLASSIC_TS 24U
#define GS_USB_FRAME_LEN_FD       76U
#define GS_USB_FRAME_LEN_FD_TS    80U

/**
 * 中断向 CAN 任务交接的最新启停请求快照。成员仅供实现访问。
 */
typedef struct
{
    bool         b_start;
    bool         b_hw_timestamp;
    bool         b_fd;
    can_config_t config;
} gs_usb_pending_request_t;

/** 请求快照拷贝函数类型（默认执行结构体赋值）。 */
typedef void (*gs_usb_request_copy_fn_t)(gs_usb_pending_request_t * p_dst,
                                         gs_usb_pending_request_t const * p_src);

/**
 * 主机下发帧解码与提交结果。
 */
typedef enum
{
    GS_USB_TX_OK = 0,  /* 已解码并由 can_send() 接收 */
    GS_USB_TX_BUSY,    /* 帧合法但 can_send() 暂无空间，调用方须保留缓冲稍后重试 */
    GS_USB_TX_REJECTED /* 帧非法或通道未启动，已计数并拒绝，调用方应丢弃并重新接收 */
} gs_usb_tx_result_t;

/**
 * gs_usb 协议实例状态，由调用方静态分配。成员仅供实现访问。
 */
typedef struct
{
    /* 以下字段仅由 USB 中断写入，经 pending_seq 原子序号向 CAN 任务发布。 */
    can_timing_t             staged_nominal;
    can_timing_t             staged_data;
    bool                     b_has_nominal;
    bool                     b_has_data;
    gs_usb_pending_request_t pending_req;
    _Atomic uint32_t         pending_seq;

    /* 以下字段由 CAN 所有者任务维护。 */
    uint32_t                 applied_seq;
    gs_usb_request_copy_fn_t copy_request;
    can_config_t             active_config;
    _Atomic uint32_t         active_flags; /* 运行态/FD/时间戳位图，供任务侧读取 */
    _Atomic uint32_t         session_id;   /* 每次启停递增，通知上送侧重置溢出基线 */
    _Atomic uint32_t         rejected_frames;

    /* 以下字段仅由事件编码侧（CAN 事件唯一消费者任务）维护。 */
    uint32_t                 rx_session_id;
    uint32_t                 last_rx_dropped;
    can_state_t              rx_can_state;
} gs_usb_t;

/**
 * @brief 初始化 gs_usb 协议实例。
 *
 * 须在启动 USB 与 CAN 任务之前调用一次。
 *
 * @param[out] p_gs 协议实例指针；为 NULL 时忽略。
 */
void gs_usb_init (gs_usb_t * p_gs);

/**
 * @brief 处理接口 0 的 gs_usb 厂商控制请求。
 *
 * 在 USB 中断上下文执行，不得阻塞且不直接调用 can_start()/can_stop()。
 * MODE 启停请求仅完成校验并登记最新目标状态，由 CAN 所有者任务通过
 * gs_usb_process_control() 异步应用。
 * GET_STATE 始终返回 can_get_status() 的当前控制器真实状态，不因存在
 * 尚未应用的启停请求而伪造状态。
 *
 * @param[in,out] p_gs 协议实例指针。
 * @param p_request USB 厂商控制请求头。
 * @param[in,out] p_data OUT 请求携带主机载荷，IN 请求写入应答载荷。
 * @param[out] p_length IN 请求输出实际写入字节数；OUT 请求不访问。
 * @return 请求合法且处理成功返回 true；否则返回 false（由驱动回 STALL）。
 */
bool gs_usb_on_control (gs_usb_t * p_gs,
                        usb_control_request_t const * p_request,
                        uint8_t * p_data,
                        uint32_t * p_length);

/**
 * @brief 处理 USB 可用状态变化。
 *
 * 在 USB 中断上下文执行。ready 为 false 时登记停止请求，等同于收到停止命令；
 * 已暂存的位时序保留，供主机复位 USB 后直接启动。
 *
 * @param[in,out] p_gs 协议实例指针；为 NULL 时忽略。
 * @param ready true 表示已配置且未挂起；false 表示断开、复位或挂起。
 */
void gs_usb_on_ready (gs_usb_t * p_gs, bool ready);

/**
 * @brief 在 CAN 所有者任务中取走并执行待处理的启停请求。
 *
 * 仅限 CAN 所有者任务调用。连续多次请求（如 STOP 后紧跟 START）会合并为
 * 最新请求并强制执行一次重启，保证清空旧帧。
 *
 * @param[in,out] p_gs 协议实例指针；为 NULL 时忽略。
 */
void gs_usb_process_control (gs_usb_t * p_gs);

/** @brief 从 CAN 所有者任务读取生效配置。 @param p_gs 协议实例。 @param p_config 输出。
 *  @return 会话是否已成功启动。 */
bool gs_usb_active_config (gs_usb_t const * p_gs, can_config_t * p_config);

/**
 * @brief 解码一帧主机批量 OUT 数据并尝试提交给 can_send()。
 *
 * 仅限 CAN 所有者任务调用。支持反压：当帧合法而 can_send() 返回 false 时
 * 返回 GS_USB_TX_BUSY 且不增加拒绝计数，调用方应保留原缓冲稍后重试。
 *
 * @param[in,out] p_gs 协议实例指针。
 * @param p_buf 主机发来的批量帧缓冲。
 * @param length 实收字节数。
 * @return GS_USB_TX_OK、GS_USB_TX_BUSY 或 GS_USB_TX_REJECTED。
 */
gs_usb_tx_result_t gs_usb_submit_host_frame (gs_usb_t * p_gs,
                                             uint8_t const * p_buf,
                                             uint32_t length);

/** @brief 为已拒绝但可识别 echo_id 的主机帧编码完成回送，释放主机发送槽。
 *  @param p_gs 协议实例。 @param p_frame 被拒绝的批量 OUT 帧。 @param frame_length 实收长度。
 *  @param p_buf 批量 IN 缓冲。 @param capacity 缓冲容量。 @param p_length 实际输出长度。
 *  @return 是否产生回送。该回送不表示总线发送成功。 */
bool gs_usb_encode_rejected_echo (gs_usb_t * p_gs, uint8_t const * p_frame, uint32_t frame_length,
                                  uint8_t * p_buf, uint32_t capacity, uint32_t * p_length);

/**
 * @brief 返回当前活动模式下编码单帧所需的最大缓冲区字节数（20/24/76/80）。
 *
 * 调用方在调用 can_receive() 前应先确认输出缓冲不小于此值，避免取走事件后
 * 因容量不足而丢失事件。
 *
 * @param p_gs 协议实例指针；为 NULL 时返回 0。
 * @return 当前模式下的最大编码字节数。
 */
uint32_t gs_usb_max_frame_length (gs_usb_t const * p_gs);

/**
 * @brief 将一个 CAN 事件编码为主机批量 IN 帧。
 *
 * 仅限 CAN 事件的唯一消费者任务调用；本函数不再调用 can_receive()，便于
 * 调用方将同一事件同步交给诊断统计模块。
 * 检测到 can_status_t.rx_dropped 增长时，在本次上送帧的 flags 中置 OVERFLOW
 * 位一次。
 * CAN_EVENT_ERROR 编码为经典 Linux 错误帧（echo_id=0xFFFFFFFF、DLC=8、不带
 * FD 标志）；仅当状态实际变化（或纯状态变化事件）时才置 CAN_ERR_CRTL /
 * CAN_ERR_BUSOFF，避免 Linux gs_usb 驱动误改主机状态。
 * CAN_EVENT_SEND_FAILED 仍按 echo_id=tag 回送，否则 Linux 发送槽会泄漏；
 * Linux 驱动会将其计入已发送（gs_usb 协议限制），真实发送失败次数由控制接口
 * GET_CAN_DIAG.tx_failed 提供。
 *
 * @param[in,out] p_gs 协议实例指针。
 * @param p_event 待编码的 CAN 事件。
 * @param[out] p_buf 输出帧缓冲。
 * @param capacity p_buf 容量（字节）。
 * @param[out] p_length 编码后的帧长（20/24/76/80 字节）。
 * @return 编码成功返回 true；参数、事件类型无效或容量不足返回 false。
 */
bool gs_usb_encode_event (gs_usb_t * p_gs,
                          can_event_t const * p_event,
                          uint8_t * p_buf,
                          uint32_t capacity,
                          uint32_t * p_length);

/**
 * @brief 查询会话编号；每应用一次启停请求递增，可据此识别跨重启滞留的帧。
 *
 * @param p_gs 协议实例指针；为 NULL 时返回 0。
 */
uint32_t gs_usb_session (gs_usb_t const * p_gs);

/** @brief 标记批量 OUT 到达时的模式请求。 @param p_gs 协议实例。
 *  @return 最近登记的启停序号，可在 USB ISR 或 CAN 任务读取。 */
uint32_t gs_usb_requested_seq (gs_usb_t const * p_gs);

/**
 * @brief 查询累计拒绝的非法主机帧数。可在任意上下文调用。
 *
 * @param p_gs 协议实例指针；为 NULL 时返回 0。
 * @return 拒绝计数。
 */
uint32_t gs_usb_rejected_frame_count (gs_usb_t const * p_gs);

#endif /* XCAN_GS_USB_H */

/*** end of file ***/
