#include "byte_order.h"

#include <stddef.h>

uint16_t
byte_order_load_le16 (uint8_t const * p_buf)
{
    uint16_t result = 0U;

    if (NULL != p_buf)
    {
        uint32_t byte0 = (uint32_t)p_buf[0];
        uint32_t byte1 = (uint32_t)p_buf[1];

        /* 在 uint32_t 上移位，避免 uint16_t 整数提升为有符号 int。 */
        result = (uint16_t)(byte0 | (byte1 << 8U));
    }

    return result;
}

uint32_t
byte_order_load_le32 (uint8_t const * p_buf)
{
    uint32_t result = 0U;

    if (NULL != p_buf)
    {
        uint32_t byte0 = (uint32_t)p_buf[0];
        uint32_t byte1 = (uint32_t)p_buf[1];
        uint32_t byte2 = (uint32_t)p_buf[2];
        uint32_t byte3 = (uint32_t)p_buf[3];

        /* 全部提升为无符号 uint32_t 后再左移，避免最高位进入符号位触发 UB。 */
        result = byte0
                 | (byte1 << 8U)
                 | (byte2 << 16U)
                 | (byte3 << 24U);
    }

    return result;
}

void
byte_order_store_le16 (uint8_t * p_buf, uint16_t val)
{
    if (NULL != p_buf)
    {
        uint32_t wide_val = (uint32_t)val;

        /* 掩码限定每字节结果在 0x00..0xFF 范围内，截断到 uint8_t 安全。 */
        p_buf[0] = (uint8_t)(wide_val & 0xFFU);
        p_buf[1] = (uint8_t)((wide_val >> 8U) & 0xFFU);
    }
}

void
byte_order_store_le32 (uint8_t * p_buf, uint32_t val)
{
    if (NULL != p_buf)
    {
        /* 掩码限定每字节结果在 0x00..0xFF 范围内，截断到 uint8_t 安全。 */
        p_buf[0] = (uint8_t)(val & 0xFFU);
        p_buf[1] = (uint8_t)((val >> 8U) & 0xFFU);
        p_buf[2] = (uint8_t)((val >> 16U) & 0xFFU);
        p_buf[3] = (uint8_t)((val >> 24U) & 0xFFU);
    }
}

/*** end of file ***/
