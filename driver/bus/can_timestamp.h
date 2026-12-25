#ifndef XCAN_CAN_TIMESTAMP_H
#define XCAN_CAN_TIMESTAMP_H

#include <stdint.h>

/**
 * @brief 以 TIM3 启动 1 MHz 时间戳；须在任何 can_timestamp_us() 之前调用一次。
 * @param timer_hz TIM3 内核时钟，须为 1 MHz 的整数倍。
 */
void can_timestamp_init(uint32_t timer_hz);

#endif
