#include "boot_handoff_logic.h"

/* 格式标记（"XCB1"）与校验盐，用于识别未初始化（全 0）或掉电损坏（ES0431 §2.2.6）的备份域。 */
#define HANDOFF_MAGIC 0x58434231U
#define HANDOFF_SALT  0xA5A55A5AU

static uint32_t compute_check(uint32_t magic, uint32_t flags, uint32_t failures)
{
    uint32_t mix = magic ^ HANDOFF_SALT;
    mix = (mix * 0x9E3779B9U) ^ (flags + 0x517CC1B7U);
    mix = (mix * 0x85EBCA6BU) ^ failures;
    return ~mix;
}

void boot_handoff_encode(boot_handoff_state_t const * p_state,
                         uint32_t p_words[BOOT_HANDOFF_WORD_COUNT])
{
    uint32_t const flags = p_state->request_boot ? 1U : 0U;
    uint32_t const failures = p_state->failures;

    p_words[0] = HANDOFF_MAGIC;
    p_words[1] = flags;
    p_words[2] = failures;
    p_words[3] = compute_check(HANDOFF_MAGIC, flags, failures);
}

bool boot_handoff_decode(uint32_t const p_words[BOOT_HANDOFF_WORD_COUNT],
                         boot_handoff_state_t * p_state)
{
    p_state->request_boot = false;
    p_state->failures = 0U;

    if ((p_words[0] != HANDOFF_MAGIC) || (p_words[1] > 1U))
    {
        return false;
    }
    if (p_words[3] != compute_check(p_words[0], p_words[1], p_words[2]))
    {
        return false;
    }

    p_state->request_boot = p_words[1] != 0U;
    p_state->failures = p_words[2];
    return true;
}
