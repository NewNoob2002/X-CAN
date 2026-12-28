#ifndef XCAN_IMAGE_IF_H
#define XCAN_IMAGE_IF_H

#include <stdbool.h>
#include <stdint.h>

/* 镜像头占用的字节数，其后紧接向量表。与 app.ld 及签名参数一致。 */
#define APP_HEADER_SIZE 0x200U

/** MCUboot 镜像头中的版本。 */
typedef struct
{
    uint8_t major;
    uint8_t minor;
    uint16_t revision;
    uint32_t build;
} image_version_t;

/**
 * @brief 校验 App 区镜像：头部字段、边界、向量表、SHA-256 与 ECDSA-P256 签名。仅由 Boot 主循环调用。
 * @param[out] p_version 仅在返回 true 时有效。
 * @return 只有全部检查通过才返回 true；Flash 读错误按校验失败处理。
 */
bool image_verify(image_version_t * p_version);

/** @brief Boot 内置的是仓库公开的开发公钥时返回 true，此类 Boot 不得出货。 */
bool image_uses_development_key(void);

#endif
