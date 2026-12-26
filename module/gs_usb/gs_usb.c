#include "gs_usb.h"

#include "byte_order.h"

#include <stddef.h>
#include <string.h>

/* Linux drivers/net/can/usb/gs_usb.c 线协议常量。 */
#define GS_USB_BREQ_HOST_FORMAT    0U
#define GS_USB_BREQ_BITTIMING      1U
#define GS_USB_BREQ_MODE           2U
#define GS_USB_BREQ_BT_CONST       4U
#define GS_USB_BREQ_DEVICE_CONFIG  5U
#define GS_USB_BREQ_TIMESTAMP      6U
#define GS_USB_BREQ_DATA_BITTIMING 10U
#define GS_USB_BREQ_BT_CONST_EXT   11U
#define GS_USB_BREQ_GET_STATE      14U

#define GS_USB_HOST_FORMAT_LE      0x0000BEEFU

#define GS_CAN_MODE_RESET          0U
#define GS_CAN_MODE_START          1U

#define GS_CAN_STATE_ERROR_ACTIVE  0U
#define GS_CAN_STATE_ERROR_WARNING 1U
#define GS_CAN_STATE_ERROR_PASSIVE 2U
#define GS_CAN_STATE_BUS_OFF       3U
#define GS_CAN_STATE_STOPPED       4U

#define GS_CAN_FEATURE_LISTEN_ONLY   (1U << 0)
#define GS_CAN_FEATURE_LOOP_BACK     (1U << 1)
#define GS_CAN_FEATURE_ONE_SHOT      (1U << 3)
#define GS_CAN_FEATURE_HW_TIMESTAMP  (1U << 4)
#define GS_CAN_FEATURE_FD            (1U << 8)
#define GS_CAN_FEATURE_BT_CONST_EXT  (1U << 10)
#define GS_CAN_FEATURE_BERR_REPORTING (1U << 12)
#define GS_CAN_FEATURE_GET_STATE     (1U << 13)

#define GS_CAN_FLAG_OVERFLOW       (1U << 0)
#define GS_CAN_FLAG_FD             (1U << 1)
#define GS_CAN_FLAG_BRS            (1U << 2)
#define GS_CAN_FLAG_ESI            (1U << 3)
#define GS_CAN_HOST_FLAGS_MASK     (GS_CAN_FLAG_FD | GS_CAN_FLAG_BRS | GS_CAN_FLAG_ESI)

#define GS_HOST_FRAME_ECHO_ID_RX   0xFFFFFFFFU
#define GS_USB_HEADER_LEN          12U

/* Linux SocketCAN can_id 标志位与掩码（linux/can.h）。 */
#define LINUX_CAN_EFF_FLAG         0x80000000U
#define LINUX_CAN_RTR_FLAG         0x40000000U
#define LINUX_CAN_ERR_FLAG         0x20000000U
#define LINUX_CAN_SFF_MASK         0x000007FFU
#define LINUX_CAN_EFF_MASK         0x1FFFFFFFU

/* Linux SocketCAN 错误帧常量（include/uapi/linux/can/error.h）。 */
#define LINUX_CAN_ERR_DLC                8U
#define LINUX_CAN_ERR_CRTL               0x00000004U
#define LINUX_CAN_ERR_PROT               0x00000008U
#define LINUX_CAN_ERR_ACK                0x00000020U
#define LINUX_CAN_ERR_BUSOFF             0x00000040U
#define LINUX_CAN_ERR_BUSERROR           0x00000080U
#define LINUX_CAN_ERR_CNT                0x00000200U

#define LINUX_CAN_ERR_CRTL_RX_WARNING    0x04U
#define LINUX_CAN_ERR_CRTL_TX_WARNING    0x08U
#define LINUX_CAN_ERR_CRTL_RX_PASSIVE    0x10U
#define LINUX_CAN_ERR_CRTL_TX_PASSIVE    0x20U
#define LINUX_CAN_ERR_CRTL_ACTIVE        0x40U

#define LINUX_CAN_ERR_PROT_FORM          0x02U
#define LINUX_CAN_ERR_PROT_STUFF         0x04U
#define LINUX_CAN_ERR_PROT_BIT0          0x08U
#define LINUX_CAN_ERR_PROT_BIT1          0x10U
#define LINUX_CAN_ERR_PROT_TX            0x80U

#define LINUX_CAN_ERR_PROT_LOC_CRC_SEQ   0x08U

#define LINUX_CAN_ERR_WARNING_THRESHOLD  96U
#define LINUX_CAN_ERR_PASSIVE_THRESHOLD  128U

/* 控制请求固定长度。 */
#define GS_LEN_HOST_FORMAT         4U
#define GS_LEN_DEVICE_CONFIG       12U
#define GS_LEN_BT_CONST            40U
#define GS_LEN_BT_CONST_EXT        72U
#define GS_LEN_BITTIMING           20U
#define GS_LEN_MODE                8U
#define GS_LEN_TIMESTAMP           4U
#define GS_LEN_GET_STATE           12U

/* active_flags 内部位定义。 */
#define ACTIVE_FLAG_RUNNING        (1U << 0)
#define ACTIVE_FLAG_FD             (1U << 1)
#define ACTIVE_FLAG_HW_TIMESTAMP   (1U << 2)

_Static_assert(GS_LEN_BT_CONST_EXT <= USB_CONTROL_DATA_MAX,
               "BT_CONST_EXT exceeds USB control buffer limit");
_Static_assert(GS_USB_FRAME_LEN_FD_TS <= USB_BULK_TRANSFER_MAX,
               "CAN FD timestamp frame exceeds USB bulk limit");

static uint8_t const FD_DLC_TO_LEN[16] = {
    0U, 1U, 2U, 3U, 4U, 5U, 6U, 7U,
    8U, 12U, 16U, 20U, 24U, 32U, 48U, 64U
};

/**
 * @brief 默认的待处理请求拷贝实现。
 *
 * @param[out] p_dst 目标请求副本。
 * @param p_src 源待处理请求。
 */
static void
copy_request_default (gs_usb_pending_request_t * p_dst,
                      gs_usb_pending_request_t const * p_src)
{
    *p_dst = *p_src;
}

/**
 * @brief 根据 CAN 能力表计算上报给主机的 gs_usb 能力位图。
 *
 * 仅上报本固件真实支持的能力，绝不上报 IDENTIFY/USER_ID/TERMINATION/PAD_PKTS。
 *
 * @param p_caps CAN 能力表指针。
 * @return gs_usb feature 位图。
 */
static uint32_t
build_feature_mask (can_capabilities_t const * p_caps)
{
    uint32_t features = GS_CAN_FEATURE_HW_TIMESTAMP | GS_CAN_FEATURE_GET_STATE;

    if (0U != (p_caps->modes & CAN_MODE_LISTEN_ONLY))
    {
        features |= GS_CAN_FEATURE_LISTEN_ONLY;
    }

    if (0U != (p_caps->modes & CAN_MODE_LOOPBACK))
    {
        features |= GS_CAN_FEATURE_LOOP_BACK;
    }

    if (0U != (p_caps->modes & CAN_MODE_ONE_SHOT))
    {
        features |= GS_CAN_FEATURE_ONE_SHOT;
    }

    if (0U != (p_caps->modes & CAN_MODE_FD))
    {
        features |= GS_CAN_FEATURE_FD | GS_CAN_FEATURE_BT_CONST_EXT;
    }

    if (0U != (p_caps->modes & CAN_MODE_BUS_ERRORS))
    {
        features |= GS_CAN_FEATURE_BERR_REPORTING;
    }

    return features;
}

/**
 * @brief 计算 MODE_START 请求允许携带的 flags 位图。
 *
 * BT_CONST_EXT 与 GET_STATE 仅为查询能力位，不属于通道启动模式标志。
 *
 * @param p_caps CAN 能力表指针。
 * @return 允许在 MODE_START 中置位的 flags 掩码。
 */
static uint32_t
build_start_flags_mask (can_capabilities_t const * p_caps)
{
    uint32_t allowed = GS_CAN_FEATURE_HW_TIMESTAMP;

    if (0U != (p_caps->modes & CAN_MODE_LISTEN_ONLY))
    {
        allowed |= GS_CAN_FEATURE_LISTEN_ONLY;
    }

    if (0U != (p_caps->modes & CAN_MODE_LOOPBACK))
    {
        allowed |= GS_CAN_FEATURE_LOOP_BACK;
    }

    if (0U != (p_caps->modes & CAN_MODE_ONE_SHOT))
    {
        allowed |= GS_CAN_FEATURE_ONE_SHOT;
    }

    if (0U != (p_caps->modes & CAN_MODE_FD))
    {
        allowed |= GS_CAN_FEATURE_FD;
    }

    if (0U != (p_caps->modes & CAN_MODE_BUS_ERRORS))
    {
        allowed |= GS_CAN_FEATURE_BERR_REPORTING;
    }

    return allowed;
}

/**
 * @brief 校验位时序是否落在能力表限定范围内。
 *
 * @param p_timing 待校验位时序。
 * @param p_limits 硬件位时序上下限。
 * @return 全部参数合法返回 true，否则返回 false。
 */
static bool
is_timing_valid (can_timing_t const * p_timing,
                 can_timing_limits_t const * p_limits)
{
    if ((NULL == p_timing) || (NULL == p_limits))
    {
        return false;
    }

    /* 防止 brp_step 为 0 触发除零，并防御非法上下限。 */
    if ((0U == p_limits->brp_step)
        || (p_limits->tseg1_min > p_limits->tseg1_max)
        || (p_limits->tseg2_min > p_limits->tseg2_max)
        || (p_limits->brp_min > p_limits->brp_max))
    {
        return false;
    }

    /* 防 prop_seg + phase_seg1 32 位无符号加法回绕。 */
    if (p_timing->prop_seg > (UINT32_MAX - p_timing->phase_seg1))
    {
        return false;
    }

    uint32_t tseg1 = p_timing->prop_seg + p_timing->phase_seg1;

    if ((tseg1 < p_limits->tseg1_min) || (tseg1 > p_limits->tseg1_max))
    {
        return false;
    }

    if ((p_timing->phase_seg2 < p_limits->tseg2_min)
        || (p_timing->phase_seg2 > p_limits->tseg2_max))
    {
        return false;
    }

    if ((0U == p_timing->sjw)
        || (p_timing->sjw > p_limits->sjw_max)
        || (p_timing->sjw > p_timing->phase_seg2))
    {
        return false;
    }

    if ((0U == p_timing->brp)
        || (p_timing->brp < p_limits->brp_min)
        || (p_timing->brp > p_limits->brp_max))
    {
        return false;
    }

    if (0U != ((p_timing->brp - p_limits->brp_min) % p_limits->brp_step))
    {
        return false;
    }

    return true;
}

/**
 * @brief 将 20 字节小端载荷解码为 can_timing_t。
 *
 * @param p_data 指向 20 字节载荷。
 * @param[out] p_timing 解码结果。
 */
static void
decode_timing (uint8_t const * p_data, can_timing_t * p_timing)
{
    p_timing->prop_seg   = byte_order_load_le32(&p_data[0]);
    p_timing->phase_seg1 = byte_order_load_le32(&p_data[4]);
    p_timing->phase_seg2 = byte_order_load_le32(&p_data[8]);
    p_timing->sjw        = byte_order_load_le32(&p_data[12]);
    p_timing->brp        = byte_order_load_le32(&p_data[16]);
}

/**
 * @brief 将位时序上限（8 个 uint32_t）按小端序写入 32 字节缓冲区。
 *
 * @param[out] p_out 目标缓冲区（至少 32 字节）。
 * @param p_limits 位时序上限。
 */
static void
encode_timing_limits (uint8_t * p_out, can_timing_limits_t const * p_limits)
{
    byte_order_store_le32(&p_out[0], p_limits->tseg1_min);
    byte_order_store_le32(&p_out[4], p_limits->tseg1_max);
    byte_order_store_le32(&p_out[8], p_limits->tseg2_min);
    byte_order_store_le32(&p_out[12], p_limits->tseg2_max);
    byte_order_store_le32(&p_out[16], p_limits->sjw_max);
    byte_order_store_le32(&p_out[20], p_limits->brp_min);
    byte_order_store_le32(&p_out[24], p_limits->brp_max);
    byte_order_store_le32(&p_out[28], p_limits->brp_step);
}

/**
 * @brief 将内部 can_state_t 显式映射为 Linux gs_can_state 线协议枚举值。
 *
 * @param state CAN 控制器状态。
 * @return 对应的 gs_can_state 线值。
 */
static uint32_t
map_can_state (can_state_t state)
{
    uint32_t wire_state = GS_CAN_STATE_STOPPED;

    switch (state)
    {
        case CAN_STATE_ERROR_ACTIVE:
            wire_state = GS_CAN_STATE_ERROR_ACTIVE;
            break;
        case CAN_STATE_ERROR_WARNING:
            wire_state = GS_CAN_STATE_ERROR_WARNING;
            break;
        case CAN_STATE_ERROR_PASSIVE:
            wire_state = GS_CAN_STATE_ERROR_PASSIVE;
            break;
        case CAN_STATE_BUS_OFF:
            wire_state = GS_CAN_STATE_BUS_OFF;
            break;
        case CAN_STATE_STOPPED:
        default:
            wire_state = GS_CAN_STATE_STOPPED;
            break;
    }

    return wire_state;
}

/**
 * @brief 在 USB 中断上下文发布最新启停请求给 CAN 所有者任务。
 *
 * 正确性说明（单核、中断可打断任务、任务不可打断中断、USB 中断不自嵌套）：
 * 1. 本函数仅在 USB 中断中执行，不会被任务打断，因此 pending_req 整体写入
 *    与 pending_seq 递增在任务视角下总是成对完整发生的。
 * 2. 先写入 pending_req，再用 memory_order_release 存储递增后的 pending_seq，
 *    禁止编译器和总线把结构体写入重排到序号发布之后。
 * 3. 任务侧拷贝前后各读一次 pending_seq 并以 seq_cst 栅栏隔开拷贝与复核；
 *    若拷贝期间被本中断打断，pending_seq 必然改变，任务丢弃半拷贝并重试。
 * 4. 连续的 STOP + START 会把 pending_req 覆盖为 START 并持续递增序号；
 *    任务侧只要见到序号变化就执行 can_start()（其契约规定已启动时先停止
 *    并清空两向缓冲），因此合并后仍表现为完整重启，不会漏掉重启。
 *
 * @param[in,out] p_gs 协议实例指针。
 * @param p_req 待发布的新请求。
 */
static void
publish_pending_request (gs_usb_t * p_gs, gs_usb_pending_request_t const * p_req)
{
    uint32_t next_seq = atomic_load_explicit(&p_gs->pending_seq,
                                             memory_order_relaxed)
                        + 1U;

    p_gs->pending_req = *p_req;
    atomic_store_explicit(&p_gs->pending_seq, next_seq, memory_order_release);
}

/**
 * @brief 处理 GS_USB_BREQ_MODE 请求（仅校验并登记，不直接操作 CAN 硬件）。
 *
 * @param[in,out] p_gs 协议实例指针。
 * @param p_data 8 字节请求载荷。
 * @return 参数合法返回 true，否则返回 false。
 */
static bool
handle_mode_request (gs_usb_t * p_gs, uint8_t const * p_data)
{
    uint32_t mode  = byte_order_load_le32(&p_data[0]);
    uint32_t flags = byte_order_load_le32(&p_data[4]);
    gs_usb_pending_request_t req;

    memset(&req, 0, sizeof(req));

    if (GS_CAN_MODE_RESET == mode)
    {
        req.b_start = false;
        publish_pending_request(p_gs, &req);
        return true;
    }

    if (GS_CAN_MODE_START != mode)
    {
        return false;
    }

    can_capabilities_t const * p_caps = can_capabilities();

    if (!p_caps->available)
    {
        return false;
    }

    if (0U != (flags & ~build_start_flags_mask(p_caps)))
    {
        return false;
    }

    if (!p_gs->b_has_nominal
        || !is_timing_valid(&p_gs->staged_nominal, &p_caps->nominal))
    {
        return false;
    }

    bool b_fd = (0U != (flags & GS_CAN_FEATURE_FD));

    if (b_fd
        && (!p_gs->b_has_data
            || !is_timing_valid(&p_gs->staged_data, &p_caps->data)))
    {
        return false;
    }

    req.b_start        = true;
    req.b_hw_timestamp = (0U != (flags & GS_CAN_FEATURE_HW_TIMESTAMP));
    req.b_fd           = b_fd;
    req.config.nominal = p_gs->staged_nominal;

    if (0U != (flags & GS_CAN_FEATURE_LISTEN_ONLY))
    {
        req.config.modes |= CAN_MODE_LISTEN_ONLY;
    }

    if (0U != (flags & GS_CAN_FEATURE_LOOP_BACK))
    {
        req.config.modes |= CAN_MODE_LOOPBACK;
    }

    if (0U != (flags & GS_CAN_FEATURE_ONE_SHOT))
    {
        req.config.modes |= CAN_MODE_ONE_SHOT;
    }

    if (b_fd)
    {
        req.config.modes |= CAN_MODE_FD;
        req.config.data   = p_gs->staged_data;
    }

    if (0U != (flags & GS_CAN_FEATURE_BERR_REPORTING))
    {
        req.config.modes |= CAN_MODE_BUS_ERRORS;
    }

    publish_pending_request(p_gs, &req);
    return true;
}

/**
 * @brief 将 CAN FD 字节长度转换为 4 位 DLC 编码（向上取整到合法长度）。
 *
 * @param len 数据字节数（0..64）。
 * @return 对应的 DLC（0..15）。
 */
static uint8_t
fd_len_to_dlc (uint8_t len)
{
    uint8_t dlc = 0U;

    if (len <= 8U)
    {
        dlc = len;
    }
    else if (len <= 12U)
    {
        dlc = 9U;
    }
    else if (len <= 16U)
    {
        dlc = 10U;
    }
    else if (len <= 20U)
    {
        dlc = 11U;
    }
    else if (len <= 24U)
    {
        dlc = 12U;
    }
    else if (len <= 32U)
    {
        dlc = 13U;
    }
    else if (len <= 48U)
    {
        dlc = 14U;
    }
    else
    {
        dlc = 15U;
    }

    return dlc;
}

/**
 * @brief 递增拒绝帧计数（单写者，供控制协议任意上下文读取）。
 *
 * @param[in,out] p_gs 协议实例指针。
 */
static void
increment_rejected_count (gs_usb_t * p_gs)
{
    uint32_t count = atomic_load_explicit(&p_gs->rejected_frames,
                                          memory_order_relaxed);
    atomic_store_explicit(&p_gs->rejected_frames,
                          count + 1U,
                          memory_order_relaxed);
}

/**
 * @brief 递增会话编号，通知上送侧重置 rx_dropped 比较基线。
 *
 * @param[in,out] p_gs 协议实例指针。
 */
static void
bump_session_id (gs_usb_t * p_gs)
{
    uint32_t session = atomic_load_explicit(&p_gs->session_id,
                                            memory_order_relaxed);
    atomic_store_explicit(&p_gs->session_id,
                          session + 1U,
                          memory_order_release);
}

void
gs_usb_init (gs_usb_t * p_gs)
{
    if (NULL != p_gs)
    {
        memset(p_gs, 0, sizeof(*p_gs));
        atomic_init(&p_gs->pending_seq, 0U);
        atomic_init(&p_gs->active_flags, 0U);
        atomic_init(&p_gs->session_id, 0U);
        atomic_init(&p_gs->rejected_frames, 0U);
        p_gs->copy_request = copy_request_default;
        p_gs->rx_can_state = CAN_STATE_ERROR_ACTIVE;
    }
}

bool
gs_usb_on_control (gs_usb_t * p_gs,
                   usb_control_request_t const * p_request,
                   uint8_t * p_data,
                   uint32_t * p_length)
{
    if ((NULL == p_gs) || (NULL == p_request))
    {
        return false;
    }

    if ((uint8_t)USB_INTERFACE_CAN != p_request->interface_number)
    {
        return false;
    }

    if (p_request->device_to_host)
    {
        if ((NULL == p_data) || (NULL == p_length))
        {
            return false;
        }
    }
    else
    {
        if (NULL == p_data)
        {
            return false;
        }
    }

    switch (p_request->request)
    {
        case GS_USB_BREQ_HOST_FORMAT:
        {
            /* wValue 不校验：Linux 传 1，Python gs_usb 库对 DEVICE_CONFIG 传 0。 */
            if (p_request->device_to_host
                || (GS_LEN_HOST_FORMAT != p_request->length))
            {
                return false;
            }

            return GS_USB_HOST_FORMAT_LE == byte_order_load_le32(p_data);
        }

        case GS_USB_BREQ_DEVICE_CONFIG:
        {
            if (!p_request->device_to_host
                || (GS_LEN_DEVICE_CONFIG != p_request->length))
            {
                return false;
            }

            p_data[0] = 0U; /* reserved1 */
            p_data[1] = 0U; /* reserved2 */
            p_data[2] = 0U; /* reserved3 */
            p_data[3] = 0U; /* icount: 0 表示 1 个通道 */
            byte_order_store_le32(&p_data[4], GS_USB_SW_VERSION);
            byte_order_store_le32(&p_data[8], GS_USB_HW_VERSION);
            *p_length = GS_LEN_DEVICE_CONFIG;
            return true;
        }

        case GS_USB_BREQ_BT_CONST:
        {
            if (!p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_BT_CONST != p_request->length))
            {
                return false;
            }

            can_capabilities_t const * p_caps = can_capabilities();
            byte_order_store_le32(&p_data[0], build_feature_mask(p_caps));
            byte_order_store_le32(&p_data[4], p_caps->clock_hz);
            encode_timing_limits(&p_data[8], &p_caps->nominal);
            *p_length = GS_LEN_BT_CONST;
            return true;
        }

        case GS_USB_BREQ_BT_CONST_EXT:
        {
            if (!p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_BT_CONST_EXT != p_request->length))
            {
                return false;
            }

            can_capabilities_t const * p_caps = can_capabilities();

            if (0U == (p_caps->modes & CAN_MODE_FD))
            {
                return false;
            }

            byte_order_store_le32(&p_data[0], build_feature_mask(p_caps));
            byte_order_store_le32(&p_data[4], p_caps->clock_hz);
            encode_timing_limits(&p_data[8], &p_caps->nominal);
            encode_timing_limits(&p_data[40], &p_caps->data);
            *p_length = GS_LEN_BT_CONST_EXT;
            return true;
        }

        case GS_USB_BREQ_BITTIMING:
        {
            if (p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_BITTIMING != p_request->length))
            {
                return false;
            }

            can_capabilities_t const * p_caps = can_capabilities();
            can_timing_t timing;
            decode_timing(p_data, &timing);

            if (!is_timing_valid(&timing, &p_caps->nominal))
            {
                return false;
            }

            p_gs->staged_nominal = timing;
            p_gs->b_has_nominal  = true;
            return true;
        }

        case GS_USB_BREQ_DATA_BITTIMING:
        {
            if (p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_BITTIMING != p_request->length))
            {
                return false;
            }

            can_capabilities_t const * p_caps = can_capabilities();

            if (0U == (p_caps->modes & CAN_MODE_FD))
            {
                return false;
            }

            can_timing_t timing;
            decode_timing(p_data, &timing);

            if (!is_timing_valid(&timing, &p_caps->data))
            {
                return false;
            }

            p_gs->staged_data = timing;
            p_gs->b_has_data  = true;
            return true;
        }

        case GS_USB_BREQ_MODE:
        {
            if (p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_MODE != p_request->length))
            {
                return false;
            }

            return handle_mode_request(p_gs, p_data);
        }

        case GS_USB_BREQ_TIMESTAMP:
        {
            if (!p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_TIMESTAMP != p_request->length))
            {
                return false;
            }

            byte_order_store_le32(p_data, can_timestamp_us());
            *p_length = GS_LEN_TIMESTAMP;
            return true;
        }

        case GS_USB_BREQ_GET_STATE:
        {
            if (!p_request->device_to_host
                || (0U != p_request->value)
                || (GS_LEN_GET_STATE != p_request->length))
            {
                return false;
            }

            /* 直接返回控制器当前真实状态，不因存在未应用的启停请求而伪造。 */
            can_status_t status;
            can_get_status(&status);
            byte_order_store_le32(&p_data[0], map_can_state(status.state));
            byte_order_store_le32(&p_data[4], status.rx_errors);
            byte_order_store_le32(&p_data[8], status.tx_errors);
            *p_length = GS_LEN_GET_STATE;
            return true;
        }

        default:
            return false;
    }
}

void
gs_usb_on_ready (gs_usb_t * p_gs, bool ready)
{
    if ((NULL != p_gs) && !ready)
    {
        gs_usb_pending_request_t stop_req;

        memset(&stop_req, 0, sizeof(stop_req));
        stop_req.b_start = false;
        /* 保留已暂存的位时序：Python gs_usb 库先设位时序，再复位 USB，然后启动。 */
        publish_pending_request(p_gs, &stop_req);
    }
}

void
gs_usb_process_control (gs_usb_t * p_gs)
{
    if (NULL == p_gs)
    {
        return;
    }

    for (;;)
    {
        uint32_t seq_before = atomic_load_explicit(&p_gs->pending_seq,
                                                   memory_order_acquire);

        if (seq_before == p_gs->applied_seq)
        {
            break;
        }

        gs_usb_pending_request_t req_copy;
        p_gs->copy_request(&req_copy, &p_gs->pending_req);

        /*
         * seq_cst 栅栏阻止结构体读取下沉到复核 pending_seq 之后。
         * 若拷贝期间被 USB 中断打断，中断已递增 pending_seq，此处必然不等。
         */
        atomic_thread_fence(memory_order_seq_cst);
        uint32_t seq_after = atomic_load_explicit(&p_gs->pending_seq,
                                                  memory_order_acquire);

        if (seq_before != seq_after)
        {
            continue;
        }

        /*
         * 先将 applied_seq 记为本次快照对应的 seq_before，再执行 can_start/can_stop。
         * 若执行期间又被新中断打断，下轮循环必会观测到 pending_seq != applied_seq。
         */
        p_gs->applied_seq = seq_before;
        /* 在更改硬件之前使旧会话的诊断快照失效。 */
        bump_session_id(p_gs);

        if (req_copy.b_start)
        {
            if (can_start(&req_copy.config))
            {
                p_gs->active_config = req_copy.config;
                uint32_t flags = ACTIVE_FLAG_RUNNING;

                if (req_copy.b_fd)
                {
                    flags |= ACTIVE_FLAG_FD;
                }

                if (req_copy.b_hw_timestamp)
                {
                    flags |= ACTIVE_FLAG_HW_TIMESTAMP;
                }

                atomic_store_explicit(&p_gs->active_flags,
                                      flags,
                                      memory_order_release);
            }
            else
            {
                atomic_store_explicit(&p_gs->active_flags,
                                      0U,
                                      memory_order_release);
            }
        }
        else
        {
            atomic_store_explicit(&p_gs->active_flags, 0U, memory_order_release);
            can_stop();
        }
    }
}

bool
gs_usb_active_config (gs_usb_t const * p_gs, can_config_t * p_config)
{
    if (0U == (atomic_load_explicit(&p_gs->active_flags, memory_order_relaxed) & ACTIVE_FLAG_RUNNING))
    {
        return false;
    }
    *p_config = p_gs->active_config;
    return true;
}

gs_usb_tx_result_t
gs_usb_submit_host_frame (gs_usb_t * p_gs,
                          uint8_t const * p_buf,
                          uint32_t length)
{
    if ((NULL == p_gs) || (NULL == p_buf))
    {
        if (NULL != p_gs)
        {
            increment_rejected_count(p_gs);
        }
        return GS_USB_TX_REJECTED;
    }

    uint32_t active = atomic_load_explicit(&p_gs->active_flags,
                                           memory_order_relaxed);

    if ((0U == (active & ACTIVE_FLAG_RUNNING)) || (0U != (p_gs->active_config.modes & CAN_MODE_LISTEN_ONLY)))
    {
        increment_rejected_count(p_gs);
        return GS_USB_TX_REJECTED;
    }

    bool b_fd_enabled = (0U != (active & ACTIVE_FLAG_FD));

    /* Python gs_usb 库在启用时间戳后，下发帧也带 4 字节时间戳，其内容忽略。 */
    bool b_classic_len = (GS_USB_FRAME_LEN_CLASSIC == length)
                         || (GS_USB_FRAME_LEN_CLASSIC_TS == length);
    bool b_fd_len      = (GS_USB_FRAME_LEN_FD == length)
                         || (GS_USB_FRAME_LEN_FD_TS == length);

    if (!b_classic_len && !b_fd_len)
    {
        increment_rejected_count(p_gs);
        return GS_USB_TX_REJECTED;
    }

    uint32_t echo_id = byte_order_load_le32(&p_buf[0]);
    uint32_t can_id  = byte_order_load_le32(&p_buf[4]);
    uint8_t  can_dlc = p_buf[8];
    uint8_t  channel = p_buf[9];
    uint8_t  flags   = p_buf[10];

    if ((0U != channel)
        || (GS_HOST_FRAME_ECHO_ID_RX == echo_id)
        || (0U != (can_id & LINUX_CAN_ERR_FLAG))
        || (0U != (flags & (uint8_t)(~GS_CAN_HOST_FLAGS_MASK))))
    {
        increment_rejected_count(p_gs);
        return GS_USB_TX_REJECTED;
    }

    bool b_is_eff = (0U != (can_id & LINUX_CAN_EFF_FLAG));
    bool b_is_rtr = (0U != (can_id & LINUX_CAN_RTR_FLAG));
    bool b_is_fd  = (0U != (flags & GS_CAN_FLAG_FD));
    uint32_t raw_id = can_id & LINUX_CAN_EFF_MASK;

    if (!b_is_eff && (raw_id > LINUX_CAN_SFF_MASK))
    {
        increment_rejected_count(p_gs);
        return GS_USB_TX_REJECTED;
    }

    can_frame_t frame;
    memset(&frame, 0, sizeof(frame));
    frame.id = raw_id;

    if (b_is_eff)
    {
        frame.flags |= CAN_FRAME_EXTENDED;
    }

    if (b_is_fd)
    {
        if (!b_fd_enabled
            || b_is_rtr
            || (can_dlc > 15U)
            || !b_fd_len)
        {
            increment_rejected_count(p_gs);
            return GS_USB_TX_REJECTED;
        }

        frame.flags |= CAN_FRAME_FD;

        if (0U != (flags & GS_CAN_FLAG_BRS))
        {
            frame.flags |= CAN_FRAME_BRS;
        }

        if (0U != (flags & GS_CAN_FLAG_ESI))
        {
            frame.flags |= CAN_FRAME_ESI;
        }

        frame.length = FD_DLC_TO_LEN[can_dlc];

        if (frame.length > 0U)
        {
            memcpy(frame.data, &p_buf[GS_USB_HEADER_LEN], (size_t)frame.length);
        }
    }
    else
    {
        if ((0U != (flags & (GS_CAN_FLAG_BRS | GS_CAN_FLAG_ESI)))
            || (can_dlc > 8U))
        {
            increment_rejected_count(p_gs);
            return GS_USB_TX_REJECTED;
        }

        /*
         * 经典模式只接受经典帧长；FD 模式下 Linux gs_usb 驱动对经典帧
         * 仍按 hf_size_tx=76 字节发送，因此两种帧长都接受。
         */
        if (!b_fd_enabled && !b_classic_len)
        {
            increment_rejected_count(p_gs);
            return GS_USB_TX_REJECTED;
        }

        frame.length = can_dlc;

        if (b_is_rtr)
        {
            frame.flags |= CAN_FRAME_REMOTE;
        }
        else if (frame.length > 0U)
        {
            memcpy(frame.data, &p_buf[GS_USB_HEADER_LEN], (size_t)frame.length);
        }
        else
        {
            /* 零长度经典数据帧无需拷贝载荷。 */
        }
    }

    if (!can_send(&frame, echo_id))
    {
        return GS_USB_TX_BUSY;
    }

    return GS_USB_TX_OK;
}

bool
gs_usb_encode_rejected_echo (gs_usb_t * p_gs, uint8_t const * p_frame, uint32_t frame_length,
                             uint8_t * p_buf, uint32_t capacity, uint32_t * p_length)
{
    if ((frame_length < GS_USB_HEADER_LEN) || (p_frame[9] != 0U))
    {
        return false;
    }
    uint32_t const echo_id = byte_order_load_le32(p_frame);
    if (echo_id == GS_HOST_FRAME_ECHO_ID_RX)
    {
        return false;
    }

    /* Linux 从 echo_id 取回原 skb。用空的经典帧回送，避免复用非法载荷或标志。 */
    can_event_t const echo = {
        .type = CAN_EVENT_SEND_FAILED,
        .tag = echo_id,
        .timestamp_us = can_timestamp_us(),
    };
    return gs_usb_encode_event(p_gs, &echo, p_buf, capacity, p_length);
}

/**
 * @brief 按 Linux error.h 与 gs_usb.c(gs_update_state) 约定编码 CAN_EVENT_ERROR。
 *
 * @param[in,out] p_gs 协议实例指针（更新 rx_can_state 跟踪）。
 * @param p_err CAN 错误事件载荷。
 * @param[out] p_can_id 编码后的 SocketCAN 错误帧 can_id。
 * @param[out] p_err_data 8 字节错误帧数据区（调用前已清零）。
 */
static void
encode_error_event (gs_usb_t * p_gs,
                    can_error_t const * p_err,
                    uint32_t * p_can_id,
                    uint8_t p_err_data[LINUX_CAN_ERR_DLC])
{
    uint32_t can_id = LINUX_CAN_ERR_FLAG | LINUX_CAN_ERR_CNT;

    /*
     * Linux gs_usb 驱动的 gs_update_state() 见到 CAN_ERR_CRTL 时会按 data[1]
     * 改写 dev->can.state 并递增状态计数；仅有协议错误而状态未变时绝不置
     * CAN_ERR_CRTL 或 CAN_ERR_BUSOFF，否则会误改主机状态或重复计数。
     */
    bool b_report_state = (CAN_ERROR_NONE == p_err->protocol)
                          || (p_err->state != p_gs->rx_can_state);

    if (b_report_state)
    {
        switch (p_err->state)
        {
            case CAN_STATE_BUS_OFF:
                can_id |= LINUX_CAN_ERR_BUSOFF;
                break;

            case CAN_STATE_ERROR_WARNING:
                can_id |= LINUX_CAN_ERR_CRTL;

                if (p_err->tx_errors >= LINUX_CAN_ERR_WARNING_THRESHOLD)
                {
                    p_err_data[1] |= LINUX_CAN_ERR_CRTL_TX_WARNING;
                }

                if (p_err->rx_errors >= LINUX_CAN_ERR_WARNING_THRESHOLD)
                {
                    p_err_data[1] |= LINUX_CAN_ERR_CRTL_RX_WARNING;
                }

                /*
                 * 若读取错误计数前计数已短暂回落至阈值以下，仍须置 TX/RX 之一，
                 * 否则 gs_update_state() 会落入 else 分支误判回 ERROR_ACTIVE。
                 */
                if (0U == p_err_data[1])
                {
                    p_err_data[1] = (p_err->rx_errors > p_err->tx_errors)
                                    ? LINUX_CAN_ERR_CRTL_RX_WARNING
                                    : LINUX_CAN_ERR_CRTL_TX_WARNING;
                }
                break;

            case CAN_STATE_ERROR_PASSIVE:
                can_id |= LINUX_CAN_ERR_CRTL;

                if (p_err->tx_errors >= LINUX_CAN_ERR_PASSIVE_THRESHOLD)
                {
                    p_err_data[1] |= LINUX_CAN_ERR_CRTL_TX_PASSIVE;
                }

                if (p_err->rx_errors >= LINUX_CAN_ERR_PASSIVE_THRESHOLD)
                {
                    p_err_data[1] |= LINUX_CAN_ERR_CRTL_RX_PASSIVE;
                }

                /* 硬件 REC 仅 7 位饱和（如 M_CAN REC=127 且 RP=1）时同样保底区分。 */
                if (0U == p_err_data[1])
                {
                    p_err_data[1] = (p_err->rx_errors > p_err->tx_errors)
                                    ? LINUX_CAN_ERR_CRTL_RX_PASSIVE
                                    : LINUX_CAN_ERR_CRTL_TX_PASSIVE;
                }
                break;

            case CAN_STATE_ERROR_ACTIVE:
                can_id |= LINUX_CAN_ERR_CRTL;
                p_err_data[1] = LINUX_CAN_ERR_CRTL_ACTIVE;
                break;

            case CAN_STATE_STOPPED:
            default:
                break;
        }

        p_gs->rx_can_state = p_err->state;
    }

    switch (p_err->protocol)
    {
        case CAN_ERROR_NONE:
            break;

        case CAN_ERROR_STUFF:
            can_id |= LINUX_CAN_ERR_PROT | LINUX_CAN_ERR_BUSERROR;
            p_err_data[2] |= LINUX_CAN_ERR_PROT_STUFF;
            if (p_err->transmitting)
            {
                p_err_data[2] |= LINUX_CAN_ERR_PROT_TX;
            }
            break;

        case CAN_ERROR_FORM:
            can_id |= LINUX_CAN_ERR_PROT | LINUX_CAN_ERR_BUSERROR;
            p_err_data[2] |= LINUX_CAN_ERR_PROT_FORM;
            if (p_err->transmitting)
            {
                p_err_data[2] |= LINUX_CAN_ERR_PROT_TX;
            }
            break;

        case CAN_ERROR_ACK:
            can_id |= LINUX_CAN_ERR_ACK | LINUX_CAN_ERR_BUSERROR;
            break;

        case CAN_ERROR_BIT_RECESSIVE:
            can_id |= LINUX_CAN_ERR_PROT | LINUX_CAN_ERR_BUSERROR;
            p_err_data[2] |= LINUX_CAN_ERR_PROT_BIT1;
            if (p_err->transmitting)
            {
                p_err_data[2] |= LINUX_CAN_ERR_PROT_TX;
            }
            break;

        case CAN_ERROR_BIT_DOMINANT:
            can_id |= LINUX_CAN_ERR_PROT | LINUX_CAN_ERR_BUSERROR;
            p_err_data[2] |= LINUX_CAN_ERR_PROT_BIT0;
            if (p_err->transmitting)
            {
                p_err_data[2] |= LINUX_CAN_ERR_PROT_TX;
            }
            break;

        case CAN_ERROR_CRC:
            can_id |= LINUX_CAN_ERR_PROT | LINUX_CAN_ERR_BUSERROR;
            p_err_data[3] = LINUX_CAN_ERR_PROT_LOC_CRC_SEQ;
            if (p_err->transmitting)
            {
                p_err_data[2] |= LINUX_CAN_ERR_PROT_TX;
            }
            break;

        default:
            break;
    }

    p_err_data[6] = p_err->tx_errors;
    p_err_data[7] = p_err->rx_errors;
    *p_can_id     = can_id;
}

uint32_t
gs_usb_max_frame_length (gs_usb_t const * p_gs)
{
    if (NULL == p_gs)
    {
        return 0U;
    }

    uint32_t active = atomic_load_explicit(&p_gs->active_flags,
                                           memory_order_acquire);
    bool b_fd_mode  = (0U != (active & ACTIVE_FLAG_FD));
    bool b_hw_ts    = (0U != (active & ACTIVE_FLAG_HW_TIMESTAMP));

    if (b_fd_mode)
    {
        return b_hw_ts ? GS_USB_FRAME_LEN_FD_TS : GS_USB_FRAME_LEN_FD;
    }

    return b_hw_ts ? GS_USB_FRAME_LEN_CLASSIC_TS : GS_USB_FRAME_LEN_CLASSIC;
}

bool
gs_usb_encode_event (gs_usb_t * p_gs,
                     can_event_t const * p_event,
                     uint8_t * p_buf,
                     uint32_t capacity,
                     uint32_t * p_length)
{
    if ((NULL == p_gs)
        || (NULL == p_event)
        || (NULL == p_buf)
        || (NULL == p_length))
    {
        return false;
    }

    bool b_is_error = false;

    switch (p_event->type)
    {
        case CAN_EVENT_RECEIVED:
        case CAN_EVENT_SENT:
        case CAN_EVENT_SEND_FAILED:
            break;

        case CAN_EVENT_ERROR:
            b_is_error = true;
            break;

        default:
            return false;
    }

    uint32_t active  = atomic_load_explicit(&p_gs->active_flags,
                                            memory_order_acquire);
    uint32_t session = atomic_load_explicit(&p_gs->session_id,
                                            memory_order_acquire);
    bool b_hw_ts     = (0U != (active & ACTIVE_FLAG_HW_TIMESTAMP));
    /* 错误帧始终按经典帧编码（DLC=8、不带 FD 标志）。 */
    bool b_is_fd     = !b_is_error && (0U != (p_event->frame.flags & CAN_FRAME_FD));
    uint32_t out_len = b_is_fd
                       ? (b_hw_ts ? GS_USB_FRAME_LEN_FD_TS : GS_USB_FRAME_LEN_FD)
                       : (b_hw_ts ? GS_USB_FRAME_LEN_CLASSIC_TS : GS_USB_FRAME_LEN_CLASSIC);

    if (capacity < out_len)
    {
        return false;
    }

    if (session != p_gs->rx_session_id)
    {
        p_gs->rx_session_id   = session;
        p_gs->last_rx_dropped = 0U;
        p_gs->rx_can_state    = CAN_STATE_ERROR_ACTIVE;
    }

    uint8_t wire_flags = 0U;
    can_status_t status;
    can_get_status(&status);

    if (status.rx_dropped != p_gs->last_rx_dropped)
    {
        p_gs->last_rx_dropped = status.rx_dropped;
        wire_flags |= GS_CAN_FLAG_OVERFLOW;
    }

    uint32_t echo_id     = GS_HOST_FRAME_ECHO_ID_RX;
    uint32_t wire_can_id = 0U;
    uint8_t  wire_dlc    = 0U;

    memset(p_buf, 0, (size_t)out_len);

    if (b_is_error)
    {
        wire_dlc = LINUX_CAN_ERR_DLC;
        encode_error_event(p_gs,
                           &p_event->error,
                           &wire_can_id,
                           &p_buf[GS_USB_HEADER_LEN]);

        if (b_hw_ts)
        {
            byte_order_store_le32(&p_buf[GS_USB_FRAME_LEN_CLASSIC],
                                  p_event->timestamp_us);
        }
    }
    else
    {
        /*
         * CAN_EVENT_SEND_FAILED 必须回送原 echo_id，否则 Linux gs_usb 驱动的
         * 发送槽（echo_skb）会永久泄漏。Linux 驱动会将其计为已发送，这是
         * gs_usb 线协议限制；真实发送失败次数由控制接口 GET_CAN_DIAG.tx_failed 提供。
         */
        if ((CAN_EVENT_SENT == p_event->type)
            || (CAN_EVENT_SEND_FAILED == p_event->type))
        {
            echo_id = p_event->tag;
        }

        if (0U != (p_event->frame.flags & CAN_FRAME_EXTENDED))
        {
            wire_can_id = (p_event->frame.id & LINUX_CAN_EFF_MASK) | LINUX_CAN_EFF_FLAG;
        }
        else
        {
            wire_can_id = p_event->frame.id & LINUX_CAN_SFF_MASK;
        }

        if (b_is_fd)
        {
            uint8_t data_len = (p_event->frame.length <= CAN_DATA_MAX)
                               ? p_event->frame.length
                               : (uint8_t)CAN_DATA_MAX;

            wire_flags |= GS_CAN_FLAG_FD;

            if (0U != (p_event->frame.flags & CAN_FRAME_BRS))
            {
                wire_flags |= GS_CAN_FLAG_BRS;
            }

            if (0U != (p_event->frame.flags & CAN_FRAME_ESI))
            {
                wire_flags |= GS_CAN_FLAG_ESI;
            }

            wire_dlc = fd_len_to_dlc(data_len);

            if (data_len > 0U)
            {
                memcpy(&p_buf[GS_USB_HEADER_LEN],
                       p_event->frame.data,
                       (size_t)data_len);
            }

            if (b_hw_ts)
            {
                byte_order_store_le32(&p_buf[GS_USB_FRAME_LEN_FD],
                                      p_event->timestamp_us);
            }
        }
        else
        {
            uint8_t data_len = (p_event->frame.length <= 8U)
                               ? p_event->frame.length
                               : 8U;

            wire_dlc = data_len;

            if (0U != (p_event->frame.flags & CAN_FRAME_REMOTE))
            {
                wire_can_id |= LINUX_CAN_RTR_FLAG;
            }
            else if (data_len > 0U)
            {
                memcpy(&p_buf[GS_USB_HEADER_LEN],
                       p_event->frame.data,
                       (size_t)data_len);
            }
            else
            {
                /* 零长度经典帧数据区已清零。 */
            }

            if (b_hw_ts)
            {
                byte_order_store_le32(&p_buf[GS_USB_FRAME_LEN_CLASSIC],
                                      p_event->timestamp_us);
            }
        }
    }

    byte_order_store_le32(&p_buf[0], echo_id);
    byte_order_store_le32(&p_buf[4], wire_can_id);
    p_buf[8]  = wire_dlc;
    p_buf[9]  = 0U; /* channel */
    p_buf[10] = wire_flags;
    p_buf[11] = 0U; /* reserved */

    *p_length = out_len;
    return true;
}

uint32_t
gs_usb_requested_seq (gs_usb_t const * p_gs)
{
    return atomic_load_explicit(&p_gs->pending_seq, memory_order_acquire);
}

uint32_t
gs_usb_session (gs_usb_t const * p_gs)
{
    return (NULL != p_gs) ? atomic_load_explicit(&p_gs->session_id,
                                                 memory_order_relaxed)
                          : 0U;
}

uint32_t
gs_usb_rejected_frame_count (gs_usb_t const * p_gs)
{
    uint32_t count = 0U;

    if (NULL != p_gs)
    {
        count = atomic_load_explicit(&p_gs->rejected_frames,
                                     memory_order_relaxed);
    }

    return count;
}

/*** end of file ***/
