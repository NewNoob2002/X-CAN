#include "can_diag.h"

#include <stddef.h>
#include <string.h>

/*
 * ISO 11898-1:2015 帧结构理论位数（不含动态填充位，为总线占用下限估计）：
 *
 * 1. 经典 CAN（§10.4.2）：
 *    - 标准帧（CBFF，11 位 ID）：
 *      SOF(1) + ID(11) + RTR(1) + IDE(1) + r0(1) + DLC(4) + Data(8*N)
 *      + CRC(15) + CRC_DEL(1) + ACK(1) + ACK_DEL(1) + EOF(7) + IFS(3)
 *      = 47 + 8*N（远程帧 RTR=1 时无数据段，恒为 47 位）。
 *    - 扩展帧（CEFF，29 位 ID）：
 *      相比标准帧多 SRR(1) + ExtID(18) + r1(1) = 20 位，
 *      = 67 + 8*N（远程帧 RTR=1 时恒为 67 位）。
 *
 * 2. CAN FD（§10.4.2、§10.4.6）：
 *    - 标称段头（SOF 至 BRS）：
 *      FBFF(11 位 ID)：SOF(1)+ID(11)+RRS(1)+IDE(1)+FDF(1)+res(1)+BRS(1) = 17 位；
 *      FEFF(29 位 ID)：增加 SRR(1)+ExtID(18) = 36 位。
 *    - 标称段尾（ACK 至 IFS）：ACK(1)+ACK_DEL(1)+EOF(7)+IFS(3) = 12 位。
 *      合计标称位：FBFF = 29 位，FEFF = 48 位。
 *    - 数据段（ESI 至 CRC_DEL；BRS=1 按数据速率传输，BRS=0 按标称速率传输）：
 *      BRS 在采样点切入数据速率、CRC_DEL 在采样点切回标称速率，两处切换边界互补，
 *      整位近似记 BRS 为 1 个标称位、CRC_DEL 为 1 个数据位。
 *      ESI(1) + DLC(4) + Data(8*N) + StuffCount(4) + CRC + FixedStuffBits + CRC_DEL(1)：
 *      * N <= 16（CRC-17）：StuffCount(4)+CRC(17) 共 21 位，前导及每 4 位插入 1 位固定填充，
 *        共 6 个固定填充位 -> 数据段 = 1+4+8*N+4+17+6+1 = 33 + 8*N 位。
 *      * N >  16（CRC-21）：StuffCount(4)+CRC(21) 共 25 位，共 7 个固定填充位
 *        -> 数据段 = 1+4+8*N+4+21+7+1 = 38 + 8*N 位。
 */
#define CLASSIC_STD_OVERHEAD_BITS  47U
#define CLASSIC_EXT_OVERHEAD_BITS  67U
#define FD_STD_NOMINAL_BITS        29U
#define FD_EXT_NOMINAL_BITS        48U
#define FD_DATA_CRC17_OVERHEAD     33U
#define FD_DATA_CRC21_OVERHEAD     38U
#define FD_CRC17_MAX_BYTES         16U

static uint64_t
sat_add_u64 (uint64_t a, uint64_t b)
{
    return (a > (UINT64_MAX - b)) ? UINT64_MAX : (a + b);
}

static uint64_t
sat_mul_u64 (uint64_t a, uint64_t b)
{
    if ((0U == a) || (0U == b))
    {
        return 0U;
    }

    return (a > (UINT64_MAX / b)) ? UINT64_MAX : (a * b);
}

static uint32_t
sat_add_u32 (uint32_t a, uint32_t b)
{
    return (a > (UINT32_MAX - b)) ? UINT32_MAX : (a + b);
}

/**
 * @brief 将 CAN FD 载荷长度向上对齐至合法 DLC 线长（0..8, 12, 16, 20, 24, 32, 48, 64）。
 *
 * @param len 帧中声明的数据长度。
 * @return 实际在线路上传输的数据字节数。
 */
static uint8_t
fd_wire_data_bytes (uint8_t len)
{
    if (len <= 8U)
    {
        return len;
    }

    if (len <= 12U)
    {
        return 12U;
    }

    if (len <= 16U)
    {
        return 16U;
    }

    if (len <= 20U)
    {
        return 20U;
    }

    if (len <= 24U)
    {
        return 24U;
    }

    if (len <= 32U)
    {
        return 32U;
    }

    if (len <= 48U)
    {
        return 48U;
    }

    return 64U;
}

/**
 * @brief 由位时序计算 1 比特占用的 CAN 内核时钟周期数（防溢出）。
 *
 * @param p_timing 位时序配置。
 * @return 每比特时钟周期数；brp 为 0 时返回 0。
 */
static uint64_t
timing_cycles_per_bit (can_timing_t const * p_timing)
{
    if ((NULL == p_timing) || (0U == p_timing->brp))
    {
        return 0U;
    }

    uint64_t tq = 1ULL
                  + (uint64_t)p_timing->prop_seg
                  + (uint64_t)p_timing->phase_seg1
                  + (uint64_t)p_timing->phase_seg2;

    return sat_mul_u64((uint64_t)p_timing->brp, tq);
}

/**
 * @brief 将滑动窗口推进至 now_us，清空已过期的时间桶。
 *
 * @param[in,out] p_diag 诊断实例指针。
 * @param now_us 当前 1 MHz 时间戳（按 uint32_t 回绕）。
 */
static void
advance_window (can_diag_t * p_diag, uint32_t now_us)
{
    /* 若 now_us 略落后于当前桶起点（1 秒窗口内），不回退窗口。 */
    uint32_t behind = p_diag->bucket_start_us - now_us;

    if ((behind > 0U) && (behind <= CAN_DIAG_WINDOW_US))
    {
        return;
    }

    uint32_t elapsed = now_us - p_diag->bucket_start_us;
    uint32_t steps   = elapsed / CAN_DIAG_BUCKET_US;

    if (0U == steps)
    {
        return;
    }

    if (steps >= CAN_DIAG_BUCKET_COUNT)
    {
        memset(p_diag->buckets, 0, sizeof(p_diag->buckets));
        p_diag->curr_bucket     = 0U;
        p_diag->bucket_start_us = now_us;
        return;
    }

    for (uint32_t i = 0U; i < steps; i++)
    {
        p_diag->curr_bucket = (p_diag->curr_bucket + 1U) % CAN_DIAG_BUCKET_COUNT;
        memset(&p_diag->buckets[p_diag->curr_bucket],
               0,
               sizeof(p_diag->buckets[0]));
    }

    p_diag->bucket_start_us += steps * CAN_DIAG_BUCKET_US;
}

/**
 * @brief 计算单帧在线路上占用的 CAN 内核时钟周期数（饱和防溢出）。
 *
 * @param p_diag 已配置的诊断实例。
 * @param p_frame CAN 帧。
 * @return 该帧理论占用的时钟周期数。
 */
static uint64_t
frame_bus_cycles (can_diag_t const * p_diag, can_frame_t const * p_frame)
{
    uint32_t nom_bits  = 0U;
    uint32_t data_bits = 0U;

    can_diag_frame_bits(p_frame, &nom_bits, &data_bits);

    uint64_t nom_cycles  = sat_mul_u64((uint64_t)nom_bits,
                                       p_diag->nom_cycles_per_bit);
    uint64_t data_cycles = sat_mul_u64((uint64_t)data_bits,
                                       p_diag->data_cycles_per_bit);

    return sat_add_u64(nom_cycles, data_cycles);
}

/**
 * @brief 向单个时间桶累加总线占用周期，并以 1 秒满载（clock_hz）封顶。
 *
 * 封顶后单桶 bus_cycles <= clock_hz <= UINT32_MAX，可保证最旧桶插值运算
 * bus_cycles * keep_us (<= 4.29e14) 绝不溢出 uint64_t。
 *
 * @param[in,out] p_bucket 目标时间桶。
 * @param cycles 本帧占用的时钟周期数。
 * @param cap_cycles 封顶周期数（clock_hz）。
 */
static void
add_bucket_cycles (can_diag_bucket_t * p_bucket,
                   uint64_t cycles,
                   uint64_t cap_cycles)
{
    uint64_t sum = sat_add_u64(p_bucket->bus_cycles, cycles);

    p_bucket->bus_cycles = (sum > cap_cycles) ? cap_cycles : sum;
}

void
can_diag_init (can_diag_t * p_diag)
{
    if (NULL != p_diag)
    {
        memset(p_diag, 0, sizeof(*p_diag));
    }
}

void
can_diag_reset (can_diag_t * p_diag,
                can_config_t const * p_config,
                uint32_t clock_hz,
                uint32_t now_us)
{
    if (NULL == p_diag)
    {
        return;
    }

    memset(p_diag, 0, sizeof(*p_diag));

    if ((NULL == p_config) || (0U == clock_hz))
    {
        return;
    }

    uint64_t nom_cycles = timing_cycles_per_bit(&p_config->nominal);

    if (0U == nom_cycles)
    {
        return;
    }

    uint64_t data_cycles = nom_cycles;

    if (0U != (p_config->modes & CAN_MODE_FD))
    {
        uint64_t fd_cycles = timing_cycles_per_bit(&p_config->data);

        if (fd_cycles > 0U)
        {
            data_cycles = fd_cycles;
        }
    }

    p_diag->b_configured        = true;
    p_diag->b_loopback          = (0U != (p_config->modes & CAN_MODE_LOOPBACK));
    p_diag->clock_hz            = clock_hz;
    p_diag->nom_cycles_per_bit  = nom_cycles;
    p_diag->data_cycles_per_bit = data_cycles;
    p_diag->bucket_start_us     = now_us;
    p_diag->curr_bucket         = 0U;
}

void
can_diag_stop (can_diag_t * p_diag)
{
    if (NULL != p_diag)
    {
        p_diag->b_configured = false;
        memset(p_diag->buckets, 0, sizeof(p_diag->buckets));
        p_diag->curr_bucket = 0U;
    }
}

void
can_diag_frame_bits (can_frame_t const * p_frame,
                     uint32_t * p_nominal_bits,
                     uint32_t * p_data_bits)
{
    uint32_t nom_bits  = 0U;
    uint32_t data_bits = 0U;

    if (NULL != p_frame)
    {
        bool b_ext = (0U != (p_frame->flags & CAN_FRAME_EXTENDED));
        bool b_fd  = (0U != (p_frame->flags & CAN_FRAME_FD));

        if (b_fd)
        {
            uint8_t  data_bytes   = fd_wire_data_bytes(p_frame->length);
            uint32_t fd_nom       = b_ext ? FD_EXT_NOMINAL_BITS : FD_STD_NOMINAL_BITS;
            uint32_t fd_data_ovhd = (data_bytes <= FD_CRC17_MAX_BYTES)
                                    ? FD_DATA_CRC17_OVERHEAD
                                    : FD_DATA_CRC21_OVERHEAD;
            uint32_t fd_data      = fd_data_ovhd + ((uint32_t)data_bytes * 8U);

            if (0U != (p_frame->flags & CAN_FRAME_BRS))
            {
                nom_bits  = fd_nom;
                data_bits = fd_data;
            }
            else
            {
                nom_bits  = fd_nom + fd_data;
                data_bits = 0U;
            }
        }
        else
        {
            uint32_t overhead = b_ext ? CLASSIC_EXT_OVERHEAD_BITS
                                      : CLASSIC_STD_OVERHEAD_BITS;

            if (0U != (p_frame->flags & CAN_FRAME_REMOTE))
            {
                nom_bits = overhead;
            }
            else
            {
                uint8_t data_bytes = (p_frame->length <= 8U) ? p_frame->length : 8U;
                nom_bits = overhead + ((uint32_t)data_bytes * 8U);
            }

            data_bits = 0U;
        }
    }

    if (NULL != p_nominal_bits)
    {
        *p_nominal_bits = nom_bits;
    }

    if (NULL != p_data_bits)
    {
        *p_data_bits = data_bits;
    }
}

void
can_diag_on_event (can_diag_t * p_diag, can_event_t const * p_event)
{
    if ((NULL == p_diag) || (NULL == p_event) || !p_diag->b_configured)
    {
        return;
    }

    uint32_t ts_us      = p_event->timestamp_us;
    uint32_t behind     = p_diag->bucket_start_us - ts_us;
    uint32_t target_idx = CAN_DIAG_BUCKET_COUNT;

    if ((behind > 0U) && (behind <= CAN_DIAG_WINDOW_US))
    {
        /* 事件时间戳略早于当前桶起点，归入对应的历史桶而不回退窗口。 */
        uint32_t back_steps = 1U + ((behind - 1U) / CAN_DIAG_BUCKET_US);

        if (back_steps < CAN_DIAG_BUCKET_COUNT)
        {
            target_idx = (p_diag->curr_bucket + CAN_DIAG_BUCKET_COUNT - back_steps)
                         % CAN_DIAG_BUCKET_COUNT;
        }
    }
    else
    {
        advance_window(p_diag, ts_us);
        target_idx = p_diag->curr_bucket;
    }

    switch (p_event->type)
    {
        case CAN_EVENT_RECEIVED:
            p_diag->rx_frames++;
            if (target_idx < CAN_DIAG_BUCKET_COUNT)
            {
                can_diag_bucket_t * p_b = &p_diag->buckets[target_idx];
                p_b->rx_frames = sat_add_u32(p_b->rx_frames, 1U);

                /*
                 * 内部回环模式下同一帧会同时触发 SENT 与 RECEIVED 两个事件，
                 * 总线占用仅在 SENT 计入一次，避免负载翻倍。
                 */
                if (!p_diag->b_loopback)
                {
                    add_bucket_cycles(p_b,
                                      frame_bus_cycles(p_diag, &p_event->frame),
                                      (uint64_t)p_diag->clock_hz);
                }
            }
            break;

        case CAN_EVENT_SENT:
            p_diag->tx_frames++;
            if (target_idx < CAN_DIAG_BUCKET_COUNT)
            {
                can_diag_bucket_t * p_b = &p_diag->buckets[target_idx];
                p_b->tx_frames = sat_add_u32(p_b->tx_frames, 1U);
                add_bucket_cycles(p_b,
                                  frame_bus_cycles(p_diag, &p_event->frame),
                                  (uint64_t)p_diag->clock_hz);
            }
            break;

        case CAN_EVENT_SEND_FAILED:
        case CAN_EVENT_ERROR:
        default:
            break;
    }
}

void
can_diag_get_stats (can_diag_t * p_diag,
                    uint32_t now_us,
                    can_diag_stats_t * p_stats)
{
    if (NULL == p_stats)
    {
        return;
    }

    memset(p_stats, 0, sizeof(*p_stats));

    if ((NULL == p_diag) || !p_diag->b_configured)
    {
        return;
    }

    advance_window(p_diag, now_us);

    uint32_t behind = p_diag->bucket_start_us - now_us;
    uint32_t rem_us = ((behind > 0U) && (behind <= CAN_DIAG_WINDOW_US))
                      ? 0U
                      : (now_us - p_diag->bucket_start_us);

    if (rem_us > CAN_DIAG_BUCKET_US)
    {
        rem_us = CAN_DIAG_BUCKET_US;
    }

    uint64_t keep_us      = (uint64_t)(CAN_DIAG_BUCKET_US - rem_us);
    uint32_t oldest_idx   = (p_diag->curr_bucket + 1U) % CAN_DIAG_BUCKET_COUNT;
    uint64_t total_cycles = 0U;
    uint64_t total_rx_fps = 0U;
    uint64_t total_tx_fps = 0U;

    for (uint32_t i = 0U; i < CAN_DIAG_BUCKET_COUNT; i++)
    {
        can_diag_bucket_t const * p_b = &p_diag->buckets[i];

        if (i == oldest_idx)
        {
            uint64_t part_cycles = (p_b->bus_cycles * keep_us) / CAN_DIAG_BUCKET_US;
            uint64_t part_rx     = ((uint64_t)p_b->rx_frames * keep_us) / CAN_DIAG_BUCKET_US;
            uint64_t part_tx     = ((uint64_t)p_b->tx_frames * keep_us) / CAN_DIAG_BUCKET_US;

            total_cycles = sat_add_u64(total_cycles, part_cycles);
            total_rx_fps = sat_add_u64(total_rx_fps, part_rx);
            total_tx_fps = sat_add_u64(total_tx_fps, part_tx);
        }
        else
        {
            total_cycles = sat_add_u64(total_cycles, p_b->bus_cycles);
            total_rx_fps = sat_add_u64(total_rx_fps, (uint64_t)p_b->rx_frames);
            total_tx_fps = sat_add_u64(total_tx_fps, (uint64_t)p_b->tx_frames);
        }
    }

    uint16_t load_permille = 0U;

    if (total_cycles >= (uint64_t)p_diag->clock_hz)
    {
        load_permille = CAN_DIAG_LOAD_PERMILLE_MAX;
    }
    else
    {
        /* total_cycles < clock_hz <= UINT32_MAX，乘 1000 绝不溢出 uint64_t。 */
        load_permille = (uint16_t)((total_cycles * 1000ULL)
                                   / (uint64_t)p_diag->clock_hz);
    }

    p_stats->bus_load_permille = load_permille;
    p_stats->rx_frames         = p_diag->rx_frames;
    p_stats->tx_frames         = p_diag->tx_frames;
    p_stats->rx_fps            = (total_rx_fps > (uint64_t)UINT32_MAX)
                                 ? UINT32_MAX
                                 : (uint32_t)total_rx_fps;
    p_stats->tx_fps            = (total_tx_fps > (uint64_t)UINT32_MAX)
                                 ? UINT32_MAX
                                 : (uint32_t)total_tx_fps;
}

/*** end of file ***/
