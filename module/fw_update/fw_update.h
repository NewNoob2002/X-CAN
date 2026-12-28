#ifndef XCAN_FW_UPDATE_H
#define XCAN_FW_UPDATE_H

#include "image_if.h"
#include "usb_if.h"

#include <stdbool.h>
#include <stdint.h>

#define FW_UPDATE_UID_LEN      12U
#define FW_UPDATE_CONFIG_LEN   48U

typedef struct
{
    uint8_t boot_major;
    uint8_t boot_minor;
    uint8_t boot_patch;
    uint8_t boot_reason;
    uint8_t device_id[FW_UPDATE_UID_LEN];
    bool b_development_key;
    bool b_app_valid;
    image_version_t app_version;

    /* 仅主循环可调用。配置读取失败时返回 false，输出内容忽略。 */
    bool (*config_read)(uint8_t * p_config);
    bool (*config_validate)(uint8_t const * p_config);
    /* 准备阶段至多擦一页，提交阶段至多编程一块并回读。 */
    bool (*config_prepare_write)(uint8_t const * p_config);
    bool (*config_commit_write)(void);
} fw_update_params_t;

typedef enum
{
    FW_UPDATE_REBOOT_NONE = 0,
    FW_UPDATE_REBOOT_NORMAL,
    FW_UPDATE_REBOOT_STAY
} fw_update_reboot_t;

/**
 * @brief 在启用 USB 中断前初始化 Boot 协议和配置快照。
 * @param p_params 初始化信息，所有配置回调均须有效；返回后可释放参数。
 */
void fw_update_init (fw_update_params_t const * p_params);

/**
 * @brief 在 USB 中断内接收 Boot 接口请求，参数契约与 usb_callbacks_t.on_control 一致。
 * @param p_request USB 请求，驱动已校验厂商接口类型及 wIndex 高字节。
 * @param[in,out] p_data 永久归 USB 驱动的控制传输缓冲。
 * @param[out] p_length 处理成功时的应答长度，单位为字节。
 * @return 应答成功，或操作已登记时为 true。
 */
bool fw_update_on_control (usb_control_request_t const * p_request,
                           uint8_t * p_data,
                           uint32_t * p_length);

/** @brief 在 USB 中断内登记断开或总线复位造成的中止。 */
void fw_update_on_disconnect (void);

/**
 * @brief 主循环执行一个步骤，每次最多擦除一页或编程一块。
 * @return 已登记的复位意图，调用者负责实际复位。
 */
fw_update_reboot_t fw_update_poll (void);

#endif /* XCAN_FW_UPDATE_H */

/*** end of file ***/
