#ifndef XCAN_CONFIG_STORE_H
#define XCAN_CONFIG_STORE_H

#include <stdbool.h>
#include <stdint.h>

#define CONFIG_STORE_DATA_LEN 48U

/**
 * @brief 在 Boot 主循环读取最新配置。
 * @param[out] p_config 48 字节缓冲；无有效记录时清零。
 * @return 有有效配置时为 true。
 */
bool config_store_read (uint8_t * p_config);

/**
 * @brief 校验配置载荷中的保留字节和两个 ASCII 字段。
 * @param p_config 48 字节配置载荷。
 * @return 符合线协议时为 true。
 */
bool config_store_validate (uint8_t const * p_config);

/**
 * @brief 在 Boot 主循环准备新记录，最多擦除一页。新的准备操作会取代任何未提交的记录。
 * @param p_config 48 字节配置载荷，返回前已复制。
 * @return 擦除成功且可以提交时为 true。
 */
bool config_store_prepare_write (uint8_t const * p_config);

/**
 * @brief 在 Boot 主循环编程并回读已准备的记录，最多编程一块。
 * @return 有待提交记录且编程和回读成功时为 true。
 */
bool config_store_commit_write (void);

#endif /* XCAN_CONFIG_STORE_H */

/*** end of file ***/
