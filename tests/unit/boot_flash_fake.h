#ifndef XCAN_TEST_BOOT_FLASH_FAKE_H
#define XCAN_TEST_BOOT_FLASH_FAKE_H

/* Ceedling 的生成 runner 也包含此头文件。 */
#ifdef XCAN_BOOT_FLASH_FAKE_IMPLEMENTATION

#include "crc_if.h"
#include "flash_if.h"
#include "unity.h"

#include <setjmp.h>
#include <string.h>

#define FAKE_PAGE_COUNT ((FLASH_END - FLASH_APP_BASE) / FLASH_PAGE_SIZE)

static uint8_t s_flash[FLASH_END - FLASH_APP_BASE];
static bool s_ecc[FAKE_PAGE_COUNT];
static bool s_in_usb_isr;
static uint32_t s_ops;
static uint32_t s_fail_op;
static uint32_t s_cut_after;
static uint32_t s_erase_calls;
static uint32_t s_program_calls;
static uint32_t s_last_erase;
static uint32_t s_last_program_len;
static uint32_t s_crc;
static jmp_buf s_power_cut;
static void (*s_flash_hook)(void);

static void
flash_fake_reset (void)
{
    memset(s_flash, 0xFF, sizeof(s_flash));
    memset(s_ecc, 0, sizeof(s_ecc));
    s_in_usb_isr = false;
    s_ops = 0U;
    s_fail_op = 0U;
    s_cut_after = 0U;
    s_erase_calls = 0U;
    s_program_calls = 0U;
    s_last_erase = 0U;
    s_last_program_len = 0U;
    s_flash_hook = NULL;
}

static bool
flash_fake_begin_op (void)
{
    TEST_ASSERT_FALSE(s_in_usb_isr);
    s_ops++;
    if (NULL != s_flash_hook)
    {
        s_flash_hook();
    }
    return s_ops != s_fail_op;
}

static void
flash_fake_end_op (void)
{
    if (s_ops == s_cut_after)
    {
        longjmp(s_power_cut, 1);
    }
}

bool
flash_read (uint32_t address, void * p_data, uint32_t length)
{
    TEST_ASSERT_TRUE((FLASH_APP_BASE <= address) && (address < FLASH_END)
                     && (length <= FLASH_END - address) && (length > 0U));
    if (!flash_fake_begin_op())
    {
        return false;
    }
    uint32_t offset = address - FLASH_APP_BASE;
    uint32_t last = (offset + length - 1U) / FLASH_PAGE_SIZE;
    for (uint32_t page = offset / FLASH_PAGE_SIZE; page <= last; page++)
    {
        if (s_ecc[page])
        {
            flash_fake_end_op();
            return false;
        }
    }
    memcpy(p_data, &s_flash[offset], length);
    flash_fake_end_op();
    return true;
}

bool
flash_erase_page (uint32_t address)
{
    TEST_ASSERT_TRUE((FLASH_APP_BASE <= address) && (address < FLASH_END));
    TEST_ASSERT_EQUAL_UINT32(0U, address % FLASH_PAGE_SIZE);
    s_erase_calls++;
    s_last_erase = address;
    if (!flash_fake_begin_op())
    {
        return false;
    }
    uint32_t offset = address - FLASH_APP_BASE;
    memset(&s_flash[offset], 0xFF, FLASH_PAGE_SIZE);
    s_ecc[offset / FLASH_PAGE_SIZE] = false;
    flash_fake_end_op();
    return true;
}

bool
flash_program (uint32_t address, void const * p_data, uint32_t length)
{
    TEST_ASSERT_TRUE((FLASH_APP_BASE <= address) && (address < FLASH_END)
                     && (length <= FLASH_END - address) && (length > 0U));
    TEST_ASSERT_EQUAL_UINT32(0U, address % FLASH_PROGRAM_UNIT);
    TEST_ASSERT_EQUAL_UINT32(0U, length % FLASH_PROGRAM_UNIT);
    s_program_calls++;
    s_last_program_len = length;
    uint32_t offset = address - FLASH_APP_BASE;
    uint8_t const * p_bytes = p_data;
    for (uint32_t i = 0U; i < length; i += FLASH_PROGRAM_UNIT)
    {
        if (!flash_fake_begin_op())
        {
            return false;
        }
        for (uint32_t j = i; j < i + FLASH_PROGRAM_UNIT; j++)
        {
            TEST_ASSERT_EQUAL_HEX8(p_bytes[j], s_flash[offset + j] & p_bytes[j]);
            s_flash[offset + j] &= p_bytes[j];
        }
        flash_fake_end_op();
    }
    return true;
}

void
crc32_begin (void)
{
    TEST_ASSERT_FALSE(s_in_usb_isr);
    s_crc = UINT32_MAX;
}

void
crc32_update (void const * p_data, uint32_t length)
{
    TEST_ASSERT_FALSE(s_in_usb_isr);
    uint8_t const * p_bytes = p_data;
    for (uint32_t i = 0U; i < length; i++)
    {
        s_crc ^= p_bytes[i];
        for (uint32_t bit = 0U; bit < 8U; bit++)
        {
            uint32_t polynomial = ((s_crc & 1U) != 0U) ? 0xEDB88320U : 0U;
            s_crc = (s_crc >> 1U) ^ polynomial;
        }
    }
}

uint32_t
crc32_end (void)
{
    TEST_ASSERT_FALSE(s_in_usb_isr);
    return ~s_crc;
}

#endif /* XCAN_BOOT_FLASH_FAKE_IMPLEMENTATION */
#endif /* XCAN_TEST_BOOT_FLASH_FAKE_H */
