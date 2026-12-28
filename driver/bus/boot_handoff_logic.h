#ifndef XCAN_BOOT_HANDOFF_LOGIC_H
#define XCAN_BOOT_HANDOFF_LOGIC_H

#include <stdbool.h>
#include <stdint.h>

#define BOOT_HANDOFF_WORD_COUNT 4U

typedef struct
{
    bool     request_boot;
    uint32_t failures;
} boot_handoff_state_t;

/**
 * @brief 将跨复位交接状态编码为 4 个带魔数与校验字的备份寄存器值。
 * @param p_state 待编码状态。
 * @param[out] p_words 长度 BOOT_HANDOFF_WORD_COUNT 的输出数组。
 */
void boot_handoff_encode(boot_handoff_state_t const * p_state,
                         uint32_t p_words[BOOT_HANDOFF_WORD_COUNT]);

/**
 * @brief 解码并校验 4 个备份寄存器值；未初始化或损坏时输出 false / 0。
 * @param p_words 长度 BOOT_HANDOFF_WORD_COUNT 的输入数组。
 * @param[out] p_state 解码结果。
 * @return 格式标记与校验字有效返回 true，否则返回 false。
 */
bool boot_handoff_decode(uint32_t const p_words[BOOT_HANDOFF_WORD_COUNT],
                         boot_handoff_state_t * p_state);

#endif
