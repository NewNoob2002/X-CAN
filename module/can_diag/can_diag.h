#ifndef XCAN_CAN_DIAG_H
#define XCAN_CAN_DIAG_H

#include "can_if.h"

#include <stdbool.h>
#include <stdint.h>

/* 1 秒滑动窗口分为 10 个 100 ms 完整桶 + 1 个最旧过期插值桶，避免稳态锯齿跌落。 */
#define CAN_DIAG_WINDOW_US       1000000U
#define CAN_DIAG_BUCKET_US       100000U
#define CAN_DIAG_BUCKET_COUNT    11U
#define CAN_DIAG_LOAD_PERMILLE_MAX 1000U

/** 单个时间桶内的占用周期与收发帧计数（成员仅供实现访问）。 */
typedef struct
{
    uint64_t bus_cycles;
    uint32_t rx_frames;
    uint32_t tx_frames;
} can_diag_bucket_t;

/**
 * CAN 总线诊断统计实例，由 CAN 所有者任务静态分配并独占访问。成员仅供实现访问。
 */
typedef struct
{
    bool              b_configured;
    bool              b_loopback;
    uint32_t          clock_hz;
    uint64_t          nom_cycles_per_bit;
    uint64_t          data_cycles_per_bit;
    uint32_t          bucket_start_us;
    uint32_t          curr_bucket;
    uint32_t          rx_frames;
    uint32_t          tx_frames;
    can_diag_bucket_t buckets[CAN_DIAG_BUCKET_COUNT];
} can_diag_t;

/** 最近 1 秒窗口负载、累计收发帧数与帧率快照。 */
typedef struct
{
    uint16_t bus_load_permille; /* 0..1000；不含动态填充位，为理论下限估计 */
    uint32_t rx_frames;         /* 最近一次启动至今累计接收帧数，按 uint32_t 回绕 */
    uint32_t tx_frames;         /* 最近一次启动至今累计发送帧数，按 uint32_t 回绕 */
    uint32_t rx_fps;            /* 最近 1 秒接收帧率（帧/秒） */
    uint32_t tx_fps;            /* 最近 1 秒发送帧率（帧/秒） */
} can_diag_stats_t;

/**
 * @brief 初始化诊断统计实例为未配置（停止）状态。
 *
 * @param[out] p_diag 实例指针；为 NULL 时忽略。
 */
void can_diag_init (can_diag_t * p_diag);

/**
 * @brief 在 CAN 通道启动时重置统计参数与滑动窗口。
 *
 * 根据位时序与基准时钟计算每比特占用的时钟周期数，避免先求波特率再除法
 * 引入截断误差。clock_hz 或标称 brp 为 0 时保持未配置状态。
 *
 * @param[out] p_diag 实例指针；为 NULL 时忽略。
 * @param p_config 本次启动的 CAN 配置（位时序与模式标志）。
 * @param clock_hz CAN 位时序基准时钟（Hz）。
 * @param now_us 当前 1 MHz 时间戳（按 uint32_t 回绕）。
 */
void can_diag_reset (can_diag_t * p_diag,
                     can_config_t const * p_config,
                     uint32_t clock_hz,
                     uint32_t now_us);

/**
 * @brief 在 CAN 通道停止时清除活动窗口（负载与帧率归零）。
 *
 * @param[in,out] p_diag 实例指针；为 NULL 时忽略。
 */
void can_diag_stop (can_diag_t * p_diag);

/**
 * @brief 计算单帧的理论标称段与数据段位数（依据 ISO 11898-1:2015，不含动态填充位）。
 *
 * 动态填充位依赖具体位流而无法由接口精确还原，结果仅含协议固定字段与 FD CRC
 * 固定填充位（CRC-17 含 6 位、CRC-21 含 7 位），属于总线占用的理论下限估计。
 *
 * @param p_frame CAN 帧；为 NULL 时两个输出均写 0。
 * @param[out] p_nominal_bits 标称速率传输的位数；允许为 NULL。
 * @param[out] p_data_bits FD BRS 数据速率传输的位数；非 BRS 帧为 0；允许为 NULL。
 */
void can_diag_frame_bits (can_frame_t const * p_frame,
                          uint32_t * p_nominal_bits,
                          uint32_t * p_data_bits);

/**
 * @brief 输入一个 CAN 事件以更新计数与滑动窗口。
 *
 * 仅统计 CAN_EVENT_RECEIVED 与 CAN_EVENT_SENT。CAN_MODE_LOOPBACK 模式下同一帧
 * 会同时产生 SENT 与 RECEIVED 两个事件，总线负载仅在 SENT 时计入，避免重复计算。
 *
 * @param[in,out] p_diag 实例指针；为 NULL 或未配置时忽略。
 * @param p_event CAN 事件指针；为 NULL 时忽略。
 */
void can_diag_on_event (can_diag_t * p_diag, can_event_t const * p_event);

/**
 * @brief 推进窗口到当前时间并读取统计快照。
 *
 * 即使长时间无新事件，推进窗口后负载与帧率也会自然归零。
 *
 * @param[in,out] p_diag 实例指针；为 NULL 或未配置时输出全零。
 * @param now_us 当前 1 MHz 时间戳（按 uint32_t 回绕）。
 * @param[out] p_stats 输出统计快照；为 NULL 时忽略。
 */
void can_diag_get_stats (can_diag_t * p_diag,
                         uint32_t now_us,
                         can_diag_stats_t * p_stats);

#endif /* XCAN_CAN_DIAG_H */

/*** end of file ***/
