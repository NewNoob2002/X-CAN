#ifndef XCAN_WATCHDOG_IF_H
#define XCAN_WATCHDOG_IF_H

/** 标称超时。LSI 有偏差，喂狗间隔不得超过它的四分之一。 */
#define WATCHDOG_TIMEOUT_MS 4000U

/** @brief 启动独立看门狗，之后只有复位能停止。仅 Boot 在跳转 App 前调用。 */
void watchdog_start(void);
/** @brief 喂狗。看门狗未启动时无作用，因此 App 可以无条件调用。 */
void watchdog_feed(void);

#endif
