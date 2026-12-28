#ifndef XCAN_BOOT_HANDOFF_IF_H
#define XCAN_BOOT_HANDOFF_IF_H

#include <stdbool.h>
#include <stdint.h>

/**
 * Boot 与 App 之间跨系统复位保留的状态，存于 TAMP 备份寄存器。
 * 上电复位后内容不可信：格式标记不符时，读取结果须为 false / 0。
 */

/** @brief 打开备份域写访问。每次启动在其他函数之前调用一次，Boot 与 App 相同。 */
void boot_handoff_init(void);

/** @brief 登记“下次复位停在 Boot”。 */
void boot_handoff_request_boot(void);
/** @brief 读取并清除该登记。仅 Boot 调用。 */
bool boot_handoff_take_request(void);

/** @brief 连续启动 App 而未被确认健康的次数。 */
uint32_t boot_handoff_failures(void);
/** @brief 设置该次数。Boot 在跳转前加一；App 确认健康时写 0。 */
void boot_handoff_set_failures(uint32_t failures);

#endif
