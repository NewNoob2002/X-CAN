/*
 * interface/boot_handoff_if.h 的 STM32G431 TAMP 备份寄存器实现。
 * 占用 TAMP_BKP0R～TAMP_BKP3R（RM0440 §38.6.8），跨系统复位保留；
 * 上电复位或电压跌落导致的内容损坏（ES0431 §2.2.6）经魔数与校验字拦截为 false / 0。
 */
#include "boot_handoff_if.h"

#include <stdbool.h>
#include <stdint.h>

#include "boot_handoff_logic.h"
#include "stm32g431xx.h"

static boot_handoff_state_t read_state(void)
{
    uint32_t const words[BOOT_HANDOFF_WORD_COUNT] = {
        TAMP->BKP0R,
        TAMP->BKP1R,
        TAMP->BKP2R,
        TAMP->BKP3R,
    };
    boot_handoff_state_t state;
    (void)boot_handoff_decode(words, &state);
    return state;
}

static void write_state(boot_handoff_state_t const * p_state)
{
    uint32_t words[BOOT_HANDOFF_WORD_COUNT];
    boot_handoff_encode(p_state, words);

    TAMP->BKP0R = words[0];
    TAMP->BKP1R = words[1];
    TAMP->BKP2R = words[2];
    TAMP->BKP3R = words[3];
    __DSB();
}

void boot_handoff_init(void)
{
    /*
     * RM0440 §6.1.3、§6.4.1、§7.4.17、§38.3.2–§38.3.3：
     * 使能 PWR 与 RTC/TAMP APB 时钟并置 PWR_CR1.DBP 解除备份寄存器写保护。
     * 不选择 LSI 作为 RTC 时钟，同时规避 ES0431 §2.2.3。
     */
    RCC->APB1ENR1 |= RCC_APB1ENR1_PWREN | RCC_APB1ENR1_RTCAPBEN;
    (void)RCC->APB1ENR1;
    PWR->CR1 |= PWR_CR1_DBP;
    (void)PWR->CR1;
}

void boot_handoff_request_boot(void)
{
    boot_handoff_state_t state = read_state();
    state.request_boot = true;
    write_state(&state);
}

bool boot_handoff_take_request(void)
{
    boot_handoff_state_t state = read_state();
    if (!state.request_boot)
    {
        return false;
    }

    state.request_boot = false;
    write_state(&state);
    return true;
}

uint32_t boot_handoff_failures(void)
{
    return read_state().failures;
}

void boot_handoff_set_failures(uint32_t failures)
{
    boot_handoff_state_t state = read_state();
    state.failures = failures;
    write_state(&state);
}
