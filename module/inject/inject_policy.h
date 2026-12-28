#ifndef XCAN_INJECT_POLICY_H
#define XCAN_INJECT_POLICY_H

#include "usb_if.h"

#include <stdbool.h>
#include <stdint.h>

/** @brief 在 USB 中断和 CAN 任务启用前初始化为上锁状态。 */
void
inject_policy_init (void);

/**
 * @brief 仅由 USB 中断校验、登记请求或编码应答。
 * @param p_request 接口 1 的厂商控制请求。
 * @param[in,out] p_data OUT 载荷或 IN 应答缓冲。
 * @param[out] p_length 应答字节数，拒绝时保持原值。
 * @param now_ms 当前毫秒计数。
 * @param b_can_running CAN 正在运行时为 true。
 * @return 请求有效且已受理时为 true，否则 STALL。
 */
bool
inject_policy_on_control (usb_control_request_t const * p_request,
                          uint8_t * p_data,
                          uint32_t * p_length,
                          uint32_t now_ms,
                          bool b_can_running);

/** @brief 由 USB 中断或任务登记断开上锁，并作废尚未领取的 START。 */
void
inject_policy_on_link_down (void);

/**
 * @brief CAN 任务至少每 100 ms 调用一次，执行驱动操作并发布快照。
 * @param now_ms 当前毫秒计数，与 USB 中断使用同一时基。
 * @param b_can_running CAN 正在运行时为 true。
 * @param bit_time_ns 当前 CAN 标称位时间。
 */
void
inject_policy_poll (uint32_t now_ms, bool b_can_running, uint32_t bit_time_ns);

/** @brief 仅由 CAN 任务在停止 CAN 或复位前调用，同步撤销驱动输出并上锁。 */
void
inject_policy_lock_now (void);

#endif /* XCAN_INJECT_POLICY_H */

/*** end of file ***/
