#ifndef XCAN_CAN_IF_H
#define XCAN_CAN_IF_H

#include <stdbool.h>
#include <stdint.h>

#define CAN_DATA_MAX 64U

#define CAN_FRAME_EXTENDED (1U << 0) /* 29 位标识符 */
#define CAN_FRAME_REMOTE   (1U << 1) /* 仅经典帧 */
#define CAN_FRAME_FD       (1U << 2)
#define CAN_FRAME_BRS      (1U << 3) /* 仅 FD 帧 */
#define CAN_FRAME_ESI      (1U << 4) /* 仅 FD 帧 */

#define CAN_MODE_LISTEN_ONLY (1U << 0)
#define CAN_MODE_LOOPBACK    (1U << 1) /* 控制器内部回环，不驱动总线 */
#define CAN_MODE_ONE_SHOT    (1U << 2)
#define CAN_MODE_FD          (1U << 3)
#define CAN_MODE_BUS_ERRORS  (1U << 4) /* 每次协议错误都产生 CAN_EVENT_ERROR */

typedef struct
{
    uint32_t id;    /* 不含任何标志位 */
    uint8_t flags;  /* CAN_FRAME_* */
    uint8_t length; /* 数据字节数而非 DLC 编码；远程帧为请求长度 */
    uint8_t data[CAN_DATA_MAX];
} can_frame_t;

typedef struct
{
    uint32_t tseg1_min; /* tseg1 = prop_seg + phase_seg1 */
    uint32_t tseg1_max;
    uint32_t tseg2_min;
    uint32_t tseg2_max;
    uint32_t sjw_max;
    uint32_t brp_min;
    uint32_t brp_max;
    uint32_t brp_step;
} can_timing_limits_t;

typedef struct
{
    bool available;    /* false 表示本固件没有 CAN 后端，禁止启动 */
    uint32_t modes;    /* 支持的 CAN_MODE_* */
    uint32_t clock_hz; /* 位时序基准时钟 */
    can_timing_limits_t nominal;
    can_timing_limits_t data;
} can_capabilities_t;

typedef struct
{
    uint32_t prop_seg;
    uint32_t phase_seg1;
    uint32_t phase_seg2;
    uint32_t sjw;
    uint32_t brp;
} can_timing_t;

typedef struct
{
    uint32_t modes; /* CAN_MODE_* */
    can_timing_t nominal;
    can_timing_t data; /* 仅 CAN_MODE_FD 时有效 */
} can_config_t;

typedef enum
{
    CAN_STATE_ERROR_ACTIVE,
    CAN_STATE_ERROR_WARNING,
    CAN_STATE_ERROR_PASSIVE,
    CAN_STATE_BUS_OFF, /* 不自动恢复，保持到下一次 can_start() 或 can_stop() */
    CAN_STATE_STOPPED
} can_state_t;

/** 协议错误类型，也用作 can_status_t::protocol_errors 的下标。 */
typedef enum
{
    CAN_ERROR_NONE,
    CAN_ERROR_STUFF,
    CAN_ERROR_FORM,
    CAN_ERROR_ACK,
    CAN_ERROR_BIT_RECESSIVE, /* 发隐性读到显性 */
    CAN_ERROR_BIT_DOMINANT,  /* 发显性读到隐性 */
    CAN_ERROR_CRC,
    CAN_ERROR_COUNT
} can_error_type_t;

/** 除 state 与错误计数外，计数均从最近一次 can_start() 起，按 uint32_t 回绕。 */
typedef struct
{
    can_state_t state;
    uint32_t rx_errors; /* REC */
    uint32_t tx_errors; /* TEC */
    uint32_t rx_dropped; /* 最近一次 can_start() 至今因缓冲满或硬件 FIFO 溢出而丢弃的接收帧数 */
    uint32_t tx_failed;  /* CAN_EVENT_SEND_FAILED 的次数 */
    uint32_t bus_off_count;
    uint32_t protocol_errors[CAN_ERROR_COUNT]; /* 下标 CAN_ERROR_NONE 不使用 */
} can_status_t;

typedef enum
{
    CAN_EVENT_RECEIVED,
    CAN_EVENT_SENT,
    CAN_EVENT_SEND_FAILED, /* 单次发送模式下未能发出 */
    CAN_EVENT_ERROR        /* 状态变化；启用 CAN_MODE_BUS_ERRORS 时还包括协议错误 */
} can_event_type_t;

typedef struct
{
    can_state_t state;
    can_error_type_t protocol; /* 仅由状态变化引起时为 CAN_ERROR_NONE */
    bool in_data_phase;        /* 错误发生在 FD 高速数据段 */
    bool transmitting;         /* 出错时控制器正在发送 */
    uint8_t rx_errors;
    uint8_t tx_errors;
} can_error_t;

typedef struct
{
    can_event_type_t type;
    uint32_t tag;          /* 仅 SENT 与 SEND_FAILED，等于 can_send() 的 tag */
    uint32_t timestamp_us; /* 与 can_timestamp_us() 同源 */
    union
    {
        can_frame_t frame; /* RECEIVED、SENT、SEND_FAILED，均为完整帧 */
        can_error_t error; /* CAN_EVENT_ERROR */
    };
} can_event_t;

/** 有新事件或发送空间释放时在中断内调用，必须简短，可调用 FromISR 类接口。 */
typedef void (*can_notify_fn_t)(void);

/**
 * @brief 初始化驱动并保持停止，不影响总线。仅在 CAN 所有者任务中调用一次，先于其他函数。
 * @return 参数为 NULL 或硬件初始化失败时返回 false；此后 can_start() 一律失败。
 */
bool can_init(can_notify_fn_t notify);

/** @brief 读取固定能力表。可在任意上下文调用，不返回 NULL。 */
can_capabilities_t const * can_capabilities(void);

/**
 * @brief 按配置启动。仅由 CAN 所有者任务调用；已启动时先停止并清空两向缓冲。
 * @return 无后端或配置超出能力时返回 false，并保持停止。
 */
bool can_start(can_config_t const * p_config);

/** @brief 脱离总线，停止并清空两向缓冲。仅由 CAN 所有者任务调用，可重复调用。 */
void can_stop(void);

/**
 * @brief 提交一帧发送，不阻塞。仅由 CAN 所有者任务调用。帧按提交顺序发出。
 *        只听模式和 bus-off 时一律返回 false。每个已接受的帧恰好产生一个 SENT 或
 *        SEND_FAILED 事件，除非其间发生停止、重启或 bus-off。
 * @param tag 由调用方定义，随 CAN_EVENT_SENT 原样返回。
 * @return 未启动或暂无空间时返回 false，该帧未被接受。
 */
bool can_send(can_frame_t const * p_frame, uint32_t tag);

/**
 * @brief 取出最早的一个事件，不阻塞。仅由 CAN 所有者任务调用。
 * @return 无事件时返回 false，且不修改 p_event。
 */
bool can_receive(can_event_t * p_event);

/** @brief 读取状态快照。可在任意上下文调用。 */
void can_get_status(can_status_t * p_status);

/** @brief 读取 1 MHz 自由运行时间戳，按 uint32_t 回绕。可在任意上下文调用。 */
uint32_t can_timestamp_us(void);

#endif
