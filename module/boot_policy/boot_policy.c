#include "boot_policy.h"

#define BOOT_FAILURE_LIMIT 3U

boot_policy_result_t
boot_policy_decide (bool b_power_on, bool b_requested, uint32_t failures, bool b_image_valid)
{
    if (b_power_on)
    {
        failures = 0U;
    }

    if (b_requested)
    {
        return (boot_policy_result_t){ false, BOOT_REASON_REQUEST, 0U };
    }
    if (!b_image_valid)
    {
        /* 失败次数属于已失效的镜像，重新写入的镜像应有完整的启动机会。 */
        return (boot_policy_result_t){ false, BOOT_REASON_INVALID_IMAGE, 0U };
    }
    if (failures >= BOOT_FAILURE_LIMIT)
    {
        return (boot_policy_result_t){ false, BOOT_REASON_START_FAILURES, 0U };
    }

    return (boot_policy_result_t){ true, BOOT_REASON_REQUEST, failures + 1U };
}

/*** end of file ***/
