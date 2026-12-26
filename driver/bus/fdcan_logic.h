#ifndef XCAN_FDCAN_LOGIC_H
#define XCAN_FDCAN_LOGIC_H

#include <stdatomic.h>

#include "can_if.h"

#define FDCAN_EVENT_CAPACITY 128U
#define FDCAN_TX_SLOTS 3U
/* Active→Warning→Passive→Warning→Active，再到 Warning→Passive→Bus-off，共 7 次。
 * 反复越过阈值的总次数无上界。3 个在途完成各占 1 席，RX 与协议明细最多占 118 席。 */
#define FDCAN_STATE_RESERVE 7U
#define FDCAN_ORDINARY_LIMIT (FDCAN_EVENT_CAPACITY - FDCAN_TX_SLOTS - FDCAN_STATE_RESERVE)
#define FDCAN_FRAME_WORDS 18U
#define FDCAN_ELEMENT_MARKER_SHIFT 24U

#define FDCAN_MODE_MASK (CAN_MODE_LISTEN_ONLY | CAN_MODE_LOOPBACK | CAN_MODE_ONE_SHOT \
                       | CAN_MODE_FD | CAN_MODE_BUS_ERRORS)

typedef struct
{
    atomic_uint head;
    atomic_uint tail;
    can_event_t events[FDCAN_EVENT_CAPACITY];
} fdcan_ring_t;

/** @brief 清空事件环，调用者须独占生产端和消费端。 @param p_ring 事件环。 */
void fdcan_ring_reset(fdcan_ring_t * p_ring);
/** @brief 查看能否为新 TX 请求预留完成槽。 @param p_ring 事件环。 @param in_flight 在途请求数。
 *  @return 是否尚有一席，同时保留状态变化的余量。 */
bool fdcan_ring_can_reserve_tx(fdcan_ring_t const * p_ring, uint32_t in_flight);
/** @brief 取得下一个写槽位。 @param p_ring 事件环。 @param limit 此事件可用的占用上限。
 *  @return 槽位，达到上限时为 NULL。 */
can_event_t * fdcan_ring_claim(fdcan_ring_t * p_ring, uint32_t limit);
/** @brief 发布刚写好的事件。 @param p_ring 事件环。 */
void fdcan_ring_publish(fdcan_ring_t * p_ring);
/** @brief 复制并释放最早发布的事件。 @param p_ring 事件环。 @param p_event 输出事件。
 *  @return 是否取到事件。 */
bool fdcan_ring_pop(fdcan_ring_t * p_ring, can_event_t * p_event);

/** @brief 验证位时序并计算 TDC。 @param p_config 启动配置。 @param p_tdco TDC 偏移，0 为关闭。
 *  @return 配置是否有效。 */
bool fdcan_validate_config(can_config_t const * p_config, uint32_t * p_tdco);
/** @brief 验证待发帧并换算 DLC。 @param p_frame 待发帧。 @param modes 当前模式。
 *  @param p_dlc DLC 输出。 @return 帧是否有效。 */
bool fdcan_tx_dlc(can_frame_t const * p_frame, uint32_t modes, uint32_t * p_dlc);
/** @brief 写入待发帧和 Tx 事件标记。 @param p_element 消息 RAM 元素。
 *  @param p_frame 已验证的待发帧。 @param dlc DLC。 @param marker Tx 事件标记。 */
void fdcan_encode_frame(volatile uint32_t * p_element, can_frame_t const * p_frame,
                        uint32_t dlc, uint8_t marker);
/** @brief 解码接收元素。 @param p_element 消息 RAM 元素。 @param p_frame 输出帧。
 *  @return 硬件时间戳低 16 位。 */
uint16_t fdcan_decode_frame(volatile uint32_t const * p_element, can_frame_t * p_frame);
/** @brief 对齐到最近过去的时间戳周期。 @param now 读取时的 32 位时间。
 *  @param captured 过去 65536 µs 内的硬件采样。 @return 扩展的 32 位时间。 */
uint32_t fdcan_extend_timestamp(uint32_t now, uint16_t captured);
/** @brief 转换 LEC/DLEC。 @param code 三位硬件错误码。 @return 协议错误类型。 */
can_error_type_t fdcan_decode_lec(uint32_t code);
/** @brief 从 DAR 状态提取失败槽。 @param adding 待提交位。 @param cancelled 取消完成位。
 *  @param occurred 发送成功位。 @return 失败槽位掩码。 */
uint32_t fdcan_dar_failed(uint32_t adding, uint32_t cancelled, uint32_t occurred);

#endif
