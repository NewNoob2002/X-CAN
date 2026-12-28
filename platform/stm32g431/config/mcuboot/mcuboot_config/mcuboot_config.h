#ifndef XCAN_MCUBOOT_CONFIG_H
#define XCAN_MCUBOOT_CONFIG_H

/* 只使用 MCUboot 的镜像校验代码。单槽配置避免引入交换逻辑。 */
#define MCUBOOT_SINGLE_APPLICATION_SLOT
#define MCUBOOT_IMAGE_NUMBER 1

#define MCUBOOT_SIGN_EC256
#define MCUBOOT_USE_TINYCRYPT
#define MCUBOOT_SHA256
/* 非保护 TLV 只允许校验所需的类型。 */
#define MCUBOOT_USE_TLV_ALLOW_LIST 1

/* 关键比较采用双重编码与重复判断，降低单次故障绕过签名的机会。 */
#define MCUBOOT_FIH_PROFILE_MEDIUM

/* App 分区 38 页。MCUboot 用它限制扇区数组，本项目不使用该数组。 */
#define MCUBOOT_MAX_IMG_SECTORS 38
#define MCUBOOT_BOOT_MAX_ALIGN  8

/* 跳转前才启动看门狗，校验期间无需喂狗。 */
#define MCUBOOT_WATCHDOG_FEED() \
    do                          \
    {                           \
    } while (0)

#endif
