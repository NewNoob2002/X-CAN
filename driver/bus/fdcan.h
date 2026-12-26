#ifndef XCAN_FDCAN_H
#define XCAN_FDCAN_H

#include <stdint.h>

/** @brief 仅由 CAN 所有者任务调用，完成 bus-off 后的物理脱离，不依赖事件消费。 */
void fdcan_service_bus_off(void);

/** @brief 从最近一次成功启动起的 FDCAN IRQ 最大执行周期数，任意上下文可读。
 *  @return DWT CYCCNT 记录的最大周期数。 */
uint32_t fdcan_irq_max_cycles(void);

/** @brief 读取事件环耗尽时的错误事件丢弃次数，任意上下文可读。
 *  @return 最近一次成功启动起的丢弃次数，按 uint32_t 回绕。 */
uint32_t fdcan_error_events_lost(void);

#endif
