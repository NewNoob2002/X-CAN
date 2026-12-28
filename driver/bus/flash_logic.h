#ifndef XCAN_FLASH_LOGIC_H
#define XCAN_FLASH_LOGIC_H

#include <stdbool.h>
#include <stdint.h>

#include "flash_if.h"

/**
 * @brief 校验 Flash 读区间是否完全位于 App/配置区且不发生地址溢出。
 * @param address 起始地址，禁止落入 Boot 区。
 * @param length 读取字节数。
 * @return 合法返回 true，否则返回 false。
 */
bool flash_logic_read_valid(uint32_t address, uint32_t length);

/**
 * @brief 校验页擦除地址并换算为硬件页号（RM0440 §5.7.6 PNB[5:0]）。
 * @param address 页首地址，禁止落入 Boot 区。
 * @param[out] p_page 输出页号（24～63）。
 * @return 合法返回 true，否则返回 false。
 */
bool flash_logic_erase_page_index(uint32_t address, uint32_t * p_page);

/**
 * @brief 校验编程地址与长度是否对齐、非零、不溢出且仅位于 App/配置区。
 * @param address 起始地址，须按 FLASH_PROGRAM_UNIT 对齐且禁止落入 Boot 区。
 * @param length 字节数，须非零且为 FLASH_PROGRAM_UNIT 的倍数。
 * @return 合法返回 true，否则返回 false。
 */
bool flash_logic_program_valid(uint32_t address, uint32_t length);

#endif
