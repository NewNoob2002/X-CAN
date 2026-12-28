#ifndef XCAN_CAN_TASK_H
#define XCAN_CAN_TASK_H

#include <stdbool.h>
#include <stdint.h>

/** system 任务提供、控制请求在 USB 中断内读取的状态。 */
typedef struct
{
    uint32_t uptime_ms;
    uint32_t log_dropped;
    bool     termination_on;
} can_task_health_t;

/** 供日志与健康检查使用的 USB 状态。 */
typedef struct
{
    bool     ready;
    bool     init_ok;
    bool     init_failed;
    uint32_t changes; /* 可用状态变化次数 */
} can_task_usb_state_t;

/**
 * @brief 保存启动参数并创建 CAN 所有者任务。仅在调度器启动前调用一次。
 * @param p_unique_id 96 位芯片唯一 ID。
 * @param usb_enabled 仅当 48 MHz 时钟由 HSE 锁定时为 true。
 */
void can_task_create(uint32_t const p_unique_id[3], bool usb_enabled);

/** @brief 发布状态快照，仅由 system 任务调用。 */
void can_task_publish_health(can_task_health_t const * p_health);

/** @brief 读取 USB 状态，可在任意任务调用。 */
void can_task_usb_state(can_task_usb_state_t * p_state);

/** @brief 查询 CAN 初始化结果是否失败，可在 system 任务读取。 @return 是否失败。 */
bool can_task_init_failed(void);

/** @brief system 任务读取并清除 CAN 活动。 @param p_rx RX 活动。 @param p_tx TX 活动。 */
void can_task_take_activity(bool * p_rx, bool * p_tx);

/** @brief 读取 CAN 任务主循环进展计数（自然回绕），供 system 任务判活。 */
uint32_t can_task_heartbeat(void);

#endif
