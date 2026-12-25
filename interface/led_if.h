#ifndef XCAN_LED_IF_H
#define XCAN_LED_IF_H

#include <stdbool.h>

typedef enum
{
    LED_CAN_TX,
    LED_CAN_RX,
    LED_STATUS,
    LED_ERROR,
    LED_COUNT
} led_id_t;

/**
 * @brief 设置指示灯。电平极性由实现处理，仅限任务上下文调用。
 * @param led 指示灯编号，超出范围时忽略。
 * @param on true 为点亮。
 */
void led_set(led_id_t led, bool on);

#endif
