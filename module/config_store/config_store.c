#include "config_store.h"

#include "byte_order.h"
#include "crc_if.h"
#include "flash_if.h"

#include <string.h>

#define CONFIG_MAGIC        0x47464358U
#define CONFIG_SEQUENCE     4U
#define CONFIG_PAYLOAD      8U
#define CONFIG_RESERVED     56U
#define CONFIG_CRC          60U
#define CONFIG_RECORD_LEN   64U
#define CONFIG_OTHER_PAGE   (FLASH_CONFIG_BASE + FLASH_PAGE_SIZE)

_Static_assert(FLASH_CONFIG_PAGE_COUNT == 2U, "Config requires two pages");
_Static_assert(CONFIG_PAYLOAD + CONFIG_STORE_DATA_LEN == CONFIG_RESERVED, "Config record layout");
_Static_assert((CONFIG_RECORD_LEN % FLASH_PROGRAM_UNIT) == 0U, "Config programming alignment");

static uint32_t s_target_address;
static uint8_t s_new_record[CONFIG_RECORD_LEN];

/**
 * @brief 校验一个定长 ASCII 字段，保证第一个 0 之后只有填充字节。
 * @param p_bytes 字段首字节。
 * @param length 字段宽度，单位为字节。
 * @return 字段可用于配置记录时为 true。
 */
static bool
validate_string (uint8_t const * p_bytes, uint32_t length)
{
    bool b_padding = false;
    for (uint32_t i = 0U; i < length; i++)
    {
        uint8_t byte = p_bytes[i];
        if (0U == byte)
        {
            b_padding = true;
        }
        else if (b_padding || (byte < 0x20U) || (byte > 0x7EU))
        {
            return false;
        }
    }
    return true;
}

bool
config_store_validate (uint8_t const * p_config)
{
    return (NULL != p_config)
        && (0U == p_config[1]) && (0U == p_config[2]) && (0U == p_config[3])
        && validate_string(&p_config[4], 20U) && validate_string(&p_config[24], 24U);
}

/**
 * @brief 计算记录中 CRC 字段之前的字节的 CRC。
 * @param p_record 64 字节的记录缓冲。
 * @return 记录 CRC-32。
 */
static uint32_t
record_crc (uint8_t const * p_record)
{
    crc32_begin();
    crc32_update(p_record, CONFIG_CRC);
    return crc32_end();
}

/**
 * @brief 读取并校验一页的记录，ECC 失败时缓冲内容无效。
 * @param address 配置页首地址。
 * @param[out] p_record 64 字节的记录缓冲。
 * @return 整条记录有效时为 true。
 */
static bool
read_record (uint32_t address, uint8_t * p_record)
{
    return flash_read(address, p_record, CONFIG_RECORD_LEN)
        && (CONFIG_MAGIC == byte_order_load_le32(p_record))
        && (0U == byte_order_load_le32(&p_record[CONFIG_RESERVED]))
        && config_store_validate(&p_record[CONFIG_PAYLOAD])
        && (byte_order_load_le32(&p_record[CONFIG_CRC]) == record_crc(p_record));
}

/**
 * @brief 选择最新有效记录，供读取和选择写入目标使用。
 * @param[out] p_record 64 字节的记录缓冲。
 * @return 最新有效记录所在页的首地址，均无效时为 0。
 */
static uint32_t
read_current_record (uint8_t * p_record)
{
    uint8_t other[CONFIG_RECORD_LEN];
    bool b_first_valid = read_record(FLASH_CONFIG_BASE, p_record);
    if (read_record(CONFIG_OTHER_PAGE, other))
    {
        if (!b_first_valid)
        {
            memcpy(p_record, other, sizeof(other));
            return CONFIG_OTHER_PAGE;
        }
        /* 用无符号差值判断 int32 的正范围，避免超范围的有符号转换。 */
        uint32_t delta = byte_order_load_le32(&other[CONFIG_SEQUENCE])
                       - byte_order_load_le32(&p_record[CONFIG_SEQUENCE]);
        if ((0U != delta) && (delta <= INT32_MAX))
        {
            memcpy(p_record, other, sizeof(other));
            return CONFIG_OTHER_PAGE;
        }
    }
    return b_first_valid ? FLASH_CONFIG_BASE : 0U;
}

bool
config_store_read (uint8_t * p_config)
{
    uint8_t record[CONFIG_RECORD_LEN];
    if (0U == read_current_record(record))
    {
        memset(p_config, 0, CONFIG_STORE_DATA_LEN);
        return false;
    }
    memcpy(p_config, &record[CONFIG_PAYLOAD], CONFIG_STORE_DATA_LEN);
    return true;
}

bool
config_store_prepare_write (uint8_t const * p_config)
{
    s_target_address = 0U;
    if (!config_store_validate(p_config))
    {
        return false;
    }

    uint32_t current = read_current_record(s_new_record);
    uint32_t sequence = (0U == current) ? 0U
                      : byte_order_load_le32(&s_new_record[CONFIG_SEQUENCE]) + 1U;
    uint32_t target = (FLASH_CONFIG_BASE == current) ? CONFIG_OTHER_PAGE : FLASH_CONFIG_BASE;
    byte_order_store_le32(s_new_record, CONFIG_MAGIC);
    byte_order_store_le32(&s_new_record[CONFIG_SEQUENCE], sequence);
    memcpy(&s_new_record[CONFIG_PAYLOAD], p_config, CONFIG_STORE_DATA_LEN);
    byte_order_store_le32(&s_new_record[CONFIG_RESERVED], 0U);
    byte_order_store_le32(&s_new_record[CONFIG_CRC], record_crc(s_new_record));

    if (!flash_erase_page(target))
    {
        return false;
    }
    s_target_address = target;
    return true;
}

bool
config_store_commit_write (void)
{
    uint32_t target = s_target_address;
    s_target_address = 0U;
    uint8_t record[CONFIG_RECORD_LEN];
    /* 逐字节回读相等即可证明已落盘的记录及 CRC 与准备时一致。 */
    return (0U != target) && flash_program(target, s_new_record, CONFIG_RECORD_LEN)
        && flash_read(target, record, CONFIG_RECORD_LEN)
        && (0 == memcmp(s_new_record, record, sizeof(record)));
}

/*** end of file ***/
