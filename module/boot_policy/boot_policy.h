#ifndef XCAN_BOOT_POLICY_H
#define XCAN_BOOT_POLICY_H

#include <stdbool.h>
#include <stdint.h>

/* 取值与 docs/protocol/boot.md 一致，仅停在 Boot 时使用。 */
typedef enum
{
    BOOT_REASON_REQUEST = 0,
    BOOT_REASON_INVALID_IMAGE = 1,
    BOOT_REASON_START_FAILURES = 2
} boot_reason_t;

typedef struct
{
    bool b_start_app;
    boot_reason_t reason;
    uint32_t failures;
} boot_policy_result_t;

/**
 * @brief 判定本次启动去向及备份寄存器应写入的失败次数。
 * @param b_power_on 本次复位为 BOR 时置位。
 * @param b_requested 已取出留在 Boot 的登记时置位。
 * @param failures 备份寄存器中未确认健康的启动次数。
 * @param b_image_valid App 镜像通过校验时置位。
 * @return 跳转决策、停留原因和应写回的计数。
 */
boot_policy_result_t boot_policy_decide (bool b_power_on,
                                        bool b_requested,
                                        uint32_t failures,
                                        bool b_image_valid);

#endif /* XCAN_BOOT_POLICY_H */

/*** end of file ***/
