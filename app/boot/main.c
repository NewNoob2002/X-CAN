#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#include "board_clock.h"
#include "board_io.h"
#include "boot_handoff_if.h"
#include "boot_policy.h"
#include "config_store.h"
#include "flash_if.h"
#include "fw_update.h"
#include "image_if.h"
#include "launch.h"
#include "led_if.h"
#include "startup.h"
#include "usb_cherry.h"
#include "usb_if.h"
#include "version.h"
#include "watchdog_if.h"

/* 复位前等待主机取走 EP0 状态阶段的上限，以及断开上拉后保证主机识别断开的时间。 */
#define STATUS_STAGE_TIMEOUT_MS 200U
#define USB_DETACH_MS           20U

_Static_assert(CONFIG_STORE_DATA_LEN == FW_UPDATE_CONFIG_LEN, "Config payload sizes must match");
_Static_assert(sizeof(((platform_reset_info_t *)0)->unique_id) == FW_UPDATE_UID_LEN, "UID sizes must match");

/** @brief USB 中断内：不可用即中止升级，恢复可用无需处理。 */
static void on_usb_ready(bool ready)
{
    if (!ready)
    {
        fw_update_on_disconnect();
    }
}

/** @brief 等主机收完应答并脱离总线后复位。 */
static _Noreturn void reboot(bool stay_in_boot)
{
    for (uint32_t elapsed = 0U; usb_cherry_ep0_status_pending() && (elapsed < STATUS_STAGE_TIMEOUT_MS); ++elapsed)
    {
        platform_delay_ms(1U);
    }
    usb_cherry_disconnect();
    platform_delay_ms(USB_DETACH_MS);
    if (stay_in_boot)
    {
        boot_handoff_request_boot();
    }
    platform_system_reset();
}

/** @brief 恢复复位时钟后跳转 App。调用前失败次数必须已经写入。 */
static _Noreturn void start_app(void)
{
    if (!board_clock_deinit())
    {
        /* 失败次数已加一，反复失败最终会停在 Boot。 */
        platform_system_reset();
    }
    watchdog_start();
    platform_launch(FLASH_APP_BASE + APP_HEADER_SIZE);
}

/** @brief 提供 USB 升级与配置服务，只能以系统复位离开。 */
static _Noreturn void serve(platform_reset_info_t const * p_reset, boot_reason_t reason,
                            bool app_valid, image_version_t const * p_app_version)
{
    static usb_callbacks_t const callbacks = {
        .on_control = fw_update_on_control,
        .on_ready = on_usb_ready,
    };
    fw_update_params_t params = {
        .boot_major = XCAN_BOOT_VERSION_MAJOR,
        .boot_minor = XCAN_BOOT_VERSION_MINOR,
        .boot_patch = XCAN_BOOT_VERSION_PATCH,
        .boot_reason = (uint8_t)reason,
        .b_development_key = image_uses_development_key(),
        .b_app_valid = app_valid,
        .app_version = *p_app_version,
        .config_read = config_store_read,
        .config_validate = config_store_validate,
        .config_prepare_write = config_store_prepare_write,
        .config_commit_write = config_store_commit_write,
    };
    (void)memcpy(params.device_id, p_reset->unique_id, sizeof(params.device_id));
    fw_update_init(&params);
    flash_set_stall_hooks(usb_cherry_quiesce, usb_cherry_resume);

    /* 状态灯常亮表示停在 Boot（App 为闪烁）；错误灯表示 USB 不可用，只能用 SWD 恢复。 */
    led_set(LED_STATUS, true);
    led_set(LED_ERROR, !usb_init(&callbacks));
    platform_irq_enable();

    for (;;)
    {
        fw_update_reboot_t const request = fw_update_poll();
        if (request != FW_UPDATE_REBOOT_NONE)
        {
            reboot(request == FW_UPDATE_REBOOT_STAY);
        }
    }
}

int main(void)
{
    platform_reset_info_t const reset = platform_read_reset_info();
    board_clock_init();
    board_io_init();
    boot_handoff_init();

    image_version_t app_version = { 0 };
    bool const app_valid = image_verify(&app_version);
    if (!app_valid)
    {
        app_version = (image_version_t){ 0 };
    }

    boot_policy_result_t const decision = boot_policy_decide(reset.power_on, boot_handoff_take_request(),
                                                             boot_handoff_failures(), app_valid);
    boot_handoff_set_failures(decision.failures);
    if (decision.b_start_app)
    {
        start_app();
    }
    serve(&reset, decision.reason, app_valid, &app_version);
}
