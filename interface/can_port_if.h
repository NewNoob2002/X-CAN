#ifndef XCAN_CAN_PORT_IF_H
#define XCAN_CAN_PORT_IF_H

/**
 * CAN 引脚与收发器待机控制，由 bsp 实现，仅供 CAN 驱动在 CAN 所有者任务中调用。
 * 上电默认与 can_port_disconnect() 后的状态相同，即安全态。
 */

/** @brief 把 RX/TX 引脚交给 FDCAN，再让收发器退出待机。调用前 FDCAN 的 TX 须为隐性。 */
void can_port_connect(void);

/** @brief 先让收发器进入待机，再把 TX 恢复为 GPIO 隐性输出。可重复调用。 */
void can_port_disconnect(void);

#endif
