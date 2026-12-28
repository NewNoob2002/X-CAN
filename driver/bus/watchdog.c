/*
 * interface/watchdog_if.h 的 STM32G431 独立看门狗（IWDG）实现（RM0440 第 35 章）。
 *
 * 超时范围（DS12589 Rev 6 表 44 LSI 频率特性）：
 *  - 分频 PR = /64（IWDG_PR = 0b100），重载 RLR = 1999（计 2000 拍）。
 *  - 标称 f_LSI = 32.0 kHz → 2000 × 64 / 32000 = 4000 ms（WATCHDOG_TIMEOUT_MS）。
 *  - 全温全压 f_LSI ∈ [29.5, 34.0] kHz（VDD 1.62–3.6 V，TA -40～125 °C）：
 *      最短超时（34.0 kHz）≈ 3765 ms；最长超时（29.5 kHz）≈ 4339 ms。
 *  - 契约要求喂狗间隔 ≤ WATCHDOG_TIMEOUT_MS / 4 = 1000 ms，远小于最短超时 3765 ms。
 */
#include "watchdog_if.h"

#include <stdint.h>

#include "stm32g431xx.h"

/* RM0440 §35.4.1：IWDG_KR 密钥。 */
#define IWDG_KEY_START  0x0000CCCCU
#define IWDG_KEY_UNLOCK 0x00005555U
#define IWDG_KEY_RELOAD 0x0000AAAAU

/* RM0440 §35.4.2、§35.4.3：PR=0b100（/64），RLR=1999（标称 4000 ms）。 */
#define IWDG_PRESCALER_DIV64 IWDG_PR_PR_2
#define IWDG_RELOAD_4000MS   1999U

/* RM0440 §35.4.4：PR/RLR 跨时钟域同步最多 5 个 LSI 周期（约 170 µs）；取宽松有界上限。 */
#define IWDG_SYNC_POLLS 500000U

_Static_assert(WATCHDOG_TIMEOUT_MS == 4000U, "IWDG reload constant matches 4000 ms nominal");

void watchdog_start(void)
{
    /* RM0440 §35.3.6、§47.16.4：调试器暂停内核时冻结 IWDG 计数。 */
    DBGMCU->APB1FZR1 |= DBGMCU_APB1FZR1_DBG_IWDG_STOP;

    /* RM0440 §35.3.2（无窗口模式）：启动 → 解锁 → 写 PR/RLR → 等 SR 清零 → 重载。 */
    IWDG->KR = IWDG_KEY_START;
    IWDG->KR = IWDG_KEY_UNLOCK;
    IWDG->PR = IWDG_PRESCALER_DIV64;
    IWDG->RLR = IWDG_RELOAD_4000MS;

    for (uint32_t count = IWDG_SYNC_POLLS; count != 0U; --count)
    {
        if (IWDG->SR == 0U)
        {
            break;
        }
    }

    IWDG->KR = IWDG_KEY_RELOAD;
}

void watchdog_feed(void)
{
    /* RM0440 §35.4.1：写 0xAAAA 仅重载，不会在未启动时意外开启 IWDG。 */
    IWDG->KR = IWDG_KEY_RELOAD;
}
