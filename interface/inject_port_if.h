#ifndef XCAN_INJECT_PORT_IF_H
#define XCAN_INJECT_PORT_IF_H

/* 注入相关引脚，由 bsp 实现、注入驱动调用。原理图第 4 页：ARM 与 INJECT 同时为高才拉低 TXD。 */

/** @brief PA0 设为模拟输入（COMP3_INP），PA1 与 PC5 保持低电平输出。 */
void inject_port_init(void);

/** @brief 将 PA1 交给 TIM2_CH2，随后置 ARM。调用时定时器输出必须为低。 */
void inject_port_arm(void);

/** @brief 先撤 ARM，再将 PA1 收回为低电平输出。可在任意上下文重复调用。 */
void inject_port_disarm(void);

#endif
