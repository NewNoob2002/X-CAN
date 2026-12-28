/*
 * interface/flash_if.h 的 STM32G431（Category 2 单 Bank）实现。
 * 仅链接进 Boot 镜像；本翻译单元同时定义强符号 NMI_Handler，用于在 flash_read()
 * 期间捕获擦写断电遗留的双位 ECC 错误（RM0440 §5.3.2、ES0431 §2.2.2）。
 */
#include "flash_if.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "flash_logic.h"
#include "startup.h"
#include "stm32g431xx.h"

/* RM0440 §5.3.5、§5.7.3：主 Flash 解锁密钥。 */
#define FLASH_KEY1 0x45670123U
#define FLASH_KEY2 0xCDEF89ABU

/* RM0440 §5.7.5：FLASH_SR 全部错误标志（rc_w1）。 */
#define FLASH_SR_ERROR_FLAGS (FLASH_SR_OPERR | FLASH_SR_PROGERR | FLASH_SR_WRPERR \
                              | FLASH_SR_PGAERR | FLASH_SR_SIZERR | FLASH_SR_PGSERR \
                              | FLASH_SR_MISERR | FLASH_SR_FASTERR | FLASH_SR_RDERR \
                              | FLASH_SR_OPTVERR)
#define FLASH_CR_OP_MASK (FLASH_CR_PG | FLASH_CR_PER | FLASH_CR_MER1 | FLASH_CR_FSTPG | FLASH_CR_PNB)

/*
 * DS12589 表 46：页擦除最长 24.47 ms、64 位编程最长 83.35 µs。
 * 单 Bank 执行时取指会停顿直到操作完成；此处仍提供有限轮询上限防止异常卡死。
 */
#define FLASH_ERASE_BSY_POLLS   4000000U
#define FLASH_PROGRAM_BSY_POLLS 200000U
#define FLASH_VERIFY_CHUNK_SIZE 64U

/* NMI 仅在 Boot 主循环调用 flash_read() 时启用捕获，其余来源一律停机。 */
static volatile bool s_ecc_guard_active;
static volatile bool s_ecc_fault;

static void (*s_stall_begin)(void);
static void (*s_stall_end)(void);

void NMI_Handler(void);

void flash_set_stall_hooks(void (*begin)(void), void (*end)(void))
{
    s_stall_begin = begin;
    s_stall_end = end;
}

static void stall_begin(void)
{
    if (s_stall_begin != NULL)
    {
        s_stall_begin();
    }
}

static void stall_end(void)
{
    if (s_stall_end != NULL)
    {
        s_stall_end();
    }
}

/**
 * @brief 有界等待 FLASH_SR.BSY 清零。
 * @param max_polls 最大轮询次数。
 * @return BSY 清零返回 true，超时返回 false。
 */
static bool wait_not_busy(uint32_t max_polls)
{
    for (uint32_t count = max_polls; count != 0U; --count)
    {
        if ((FLASH->SR & FLASH_SR_BSY) == 0U)
        {
            return true;
        }
    }

    return false;
}

/** @brief 解锁主 Flash 控制寄存器（RM0440 §5.3.5、§5.7.3）。 */
static bool flash_unlock(void)
{
    if ((FLASH->CR & FLASH_CR_LOCK) != 0U)
    {
        FLASH->KEYR = FLASH_KEY1;
        FLASH->KEYR = FLASH_KEY2;
    }

    return (FLASH->CR & FLASH_CR_LOCK) == 0U;
}

/** @brief 清除操作模式位并重新上锁（RM0440 §5.7.6）。 */
static void flash_lock(void)
{
    if ((FLASH->CR & FLASH_CR_LOCK) == 0U)
    {
        FLASH->CR &= ~FLASH_CR_OP_MASK;
        FLASH->CR |= FLASH_CR_LOCK;
        __DSB();
    }
}

/**
 * @brief 按 RM0440 §5.7.1 在关闭状态下复位数据缓存；可选同时复位指令缓存。
 *        RM0440 §5.3.7：仅当 I/DCEN=0 时才允许写 I/DCRST。
 */
static void flush_caches(bool flush_icache)
{
    uint32_t const saved = FLASH->ACR;

    FLASH->ACR = saved & ~FLASH_ACR_DCEN;
    (void)FLASH->ACR;
    FLASH->ACR |= FLASH_ACR_DCRST;
    (void)FLASH->ACR;
    FLASH->ACR &= ~FLASH_ACR_DCRST;
    (void)FLASH->ACR;
    if ((saved & FLASH_ACR_DCEN) != 0U)
    {
        FLASH->ACR |= FLASH_ACR_DCEN;
    }

    if (flush_icache)
    {
        FLASH->ACR &= ~FLASH_ACR_ICEN;
        (void)FLASH->ACR;
        FLASH->ACR |= FLASH_ACR_ICRST;
        (void)FLASH->ACR;
        FLASH->ACR &= ~FLASH_ACR_ICRST;
        (void)FLASH->ACR;
        if ((saved & FLASH_ACR_ICEN) != 0U)
        {
            FLASH->ACR |= FLASH_ACR_ICEN;
        }
    }

    __DSB();
    __ISB();
}

/**
 * @brief 读取 Boot 区首字以挤出 Flash 接口的 64 位当前数据缓冲。
 *        RM0440 §5.3.2：若错误地址仍留在当前缓冲中，再次读取可能不再触发 ECC 错误。
 */
static void evict_flash_current_buffer(void)
{
    volatile uint32_t const * const p_boot_word = (volatile uint32_t const *)(uintptr_t)FLASH_BOOT_BASE;
    (void)*p_boot_word;
    __DSB();
}

/**
 * @brief Boot 专用 NMI 处理：仅在 flash_read() 保护窗口内接住双位 ECC 错误。
 *        CSS 时钟故障及其他所有 NMI 来源仍进入 platform_halt()。
 */
void NMI_Handler(void)
{
    /* RM0440 §7.2.9：HSE 时钟故障优先停机，不得被误吞。 */
    if ((RCC->CIFR & RCC_CIFR_CSSF) != 0U)
    {
        platform_halt();
    }

    /* RM0440 §5.3.2、§5.7.7、ES0431 §2.2.2：清除 ECCD/ECCC 后返回调用方。 */
    if (s_ecc_guard_active && ((FLASH->ECCR & FLASH_ECCR_ECCD) != 0U))
    {
        FLASH->ECCR = FLASH_ECCR_ECCD | FLASH_ECCR_ECCC;
        __DSB();
        s_ecc_fault = true;
        return;
    }

    platform_halt();
}

bool flash_read(uint32_t address, void * p_data, uint32_t length)
{
    if (!flash_logic_read_valid(address, length))
    {
        return false;
    }
    if (length == 0U)
    {
        return true;
    }
    if (p_data == NULL)
    {
        return false;
    }

    /* 关闭并复位数据缓存，避免命中旧缓存或把错误数据留在缓存中（RM0440 §5.3.2、§5.7.1）。 */
    bool const dcache_was_enabled = (FLASH->ACR & FLASH_ACR_DCEN) != 0U;
    FLASH->ACR &= ~FLASH_ACR_DCEN;
    (void)FLASH->ACR;
    FLASH->ACR |= FLASH_ACR_DCRST;
    (void)FLASH->ACR;
    FLASH->ACR &= ~FLASH_ACR_DCRST;
    (void)FLASH->ACR;

    /* RM0440 §5.3.2、§5.7.7：仅当 ECCC 与 ECCD 均清除后硬件才会记录新的 ECC 错误。 */
    FLASH->ECCR = FLASH_ECCR_ECCD | FLASH_ECCR_ECCC;
    __DSB();
    evict_flash_current_buffer();
    FLASH->ECCR = FLASH_ECCR_ECCD | FLASH_ECCR_ECCC;
    __DSB();

    s_ecc_fault = false;
    s_ecc_guard_active = true;
    __DMB();

    volatile uint8_t const * const p_src = (volatile uint8_t const *)(uintptr_t)address;
    uint8_t * const p_dst = (uint8_t *)p_data;
    for (uint32_t index = 0U; index < length; ++index)
    {
        p_dst[index] = p_src[index];
        if (s_ecc_fault)
        {
            break;
        }
        /* RM0440 §5.7.7：ECCC 置位会阻止后续 ECCD 更新，检测到单比特纠错即立即清除。 */
        if ((FLASH->ECCR & FLASH_ECCR_ECCC) != 0U)
        {
            FLASH->ECCR = FLASH_ECCR_ECCC;
            __DSB();
        }
    }

    __DSB();
    __ISB();
    s_ecc_guard_active = false;
    __DMB();

    bool const fault = s_ecc_fault || ((FLASH->ECCR & FLASH_ECCR_ECCD) != 0U);
    FLASH->ECCR = FLASH_ECCR_ECCD | FLASH_ECCR_ECCC;
    __DSB();
    if (fault)
    {
        evict_flash_current_buffer();
    }

    FLASH->ACR |= FLASH_ACR_DCRST;
    (void)FLASH->ACR;
    FLASH->ACR &= ~FLASH_ACR_DCRST;
    (void)FLASH->ACR;
    if (dcache_was_enabled)
    {
        FLASH->ACR |= FLASH_ACR_DCEN;
    }
    __DSB();
    __ISB();

    return !fault;
}

bool flash_erase_page(uint32_t address)
{
    uint32_t page = 0U;
    if (!flash_logic_erase_page_index(address, &page))
    {
        return false;
    }

    bool ok = false;
    stall_begin();
    if (wait_not_busy(FLASH_ERASE_BSY_POLLS) && flash_unlock())
    {
        /* RM0440 §5.3.6：擦除前清除残留错误标志，否则硬件置 PGSERR。 */
        FLASH->SR = FLASH_SR_ERROR_FLAGS | FLASH_SR_EOP;
        FLASH->CR = (FLASH->CR & ~FLASH_CR_OP_MASK) | FLASH_CR_PER | (page << FLASH_CR_PNB_Pos);
        FLASH->CR |= FLASH_CR_STRT;
        __DSB();

        if (wait_not_busy(FLASH_ERASE_BSY_POLLS) && ((FLASH->SR & FLASH_SR_ERROR_FLAGS) == 0U))
        {
            ok = true;
        }
        FLASH->SR = FLASH_SR_ERROR_FLAGS | FLASH_SR_EOP;
    }
    flash_lock();
    flush_caches(true);
    stall_end();

    if (!ok)
    {
        return false;
    }

    /* 擦除后经 flash_read() 回读整页确认全为 0xFF（同时检测潜在 ECC 异常）。 */
    uint8_t verify[FLASH_VERIFY_CHUNK_SIZE];
    for (uint32_t offset = 0U; offset < FLASH_PAGE_SIZE; offset += sizeof(verify))
    {
        if (!flash_read(address + offset, verify, sizeof(verify)))
        {
            return false;
        }
        for (uint32_t i = 0U; i < sizeof(verify); ++i)
        {
            if (verify[i] != 0xFFU)
            {
                return false;
            }
        }
    }

    return true;
}

bool flash_program(uint32_t address, void const * p_data, uint32_t length)
{
    if ((p_data == NULL) || !flash_logic_program_valid(address, length))
    {
        return false;
    }

    bool ok = false;
    stall_begin();
    if (wait_not_busy(FLASH_PROGRAM_BSY_POLLS) && flash_unlock())
    {
        /* RM0440 §5.3.7：编程前清除残留错误标志，再置 PG 按 64 位双字写入。 */
        FLASH->SR = FLASH_SR_ERROR_FLAGS | FLASH_SR_EOP;
        FLASH->CR = (FLASH->CR & ~FLASH_CR_OP_MASK) | FLASH_CR_PG;
        __DSB();

        ok = true;
        uint8_t const * const p_src = (uint8_t const *)p_data;
        for (uint32_t offset = 0U; offset < length; offset += FLASH_PROGRAM_UNIT)
        {
            uint32_t word0 = 0U;
            uint32_t word1 = 0U;
            (void)memcpy(&word0, p_src + offset, sizeof(word0));
            (void)memcpy(&word1, p_src + offset + sizeof(word0), sizeof(word1));

            volatile uint32_t * const p_dst = (volatile uint32_t *)(uintptr_t)(address + offset);
            p_dst[0] = word0;
            p_dst[1] = word1;
            __DSB();

            if (!wait_not_busy(FLASH_PROGRAM_BSY_POLLS)
                || ((FLASH->SR & FLASH_SR_ERROR_FLAGS) != 0U))
            {
                ok = false;
                break;
            }
            if ((FLASH->SR & FLASH_SR_EOP) != 0U)
            {
                FLASH->SR = FLASH_SR_EOP;
            }
        }
        FLASH->SR = FLASH_SR_ERROR_FLAGS | FLASH_SR_EOP;
    }
    flash_lock();
    flush_caches(true);
    stall_end();

    if (!ok)
    {
        return false;
    }

    /* 编程后回读并逐字节比对（经 flash_read() 确保不命中旧缓存且无双位 ECC 错误）。 */
    uint8_t const * const p_expected = (uint8_t const *)p_data;
    uint8_t verify[FLASH_VERIFY_CHUNK_SIZE];
    for (uint32_t offset = 0U; offset < length; )
    {
        uint32_t chunk = length - offset;
        if (chunk > sizeof(verify))
        {
            chunk = sizeof(verify);
        }
        if (!flash_read(address + offset, verify, chunk)
            || (memcmp(verify, p_expected + offset, chunk) != 0))
        {
            return false;
        }
        offset += chunk;
    }

    return true;
}
