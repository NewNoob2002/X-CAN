#include "unity.h"

#include <limits.h>
#include <stddef.h>

#include "flash_logic.h"

void setUp(void) { }
void tearDown(void) { }

void test_read_valid_allows_app_and_config_and_rejects_boot_and_overflow(void)
{
    TEST_ASSERT_TRUE(flash_logic_read_valid(FLASH_APP_BASE, 1U));
    TEST_ASSERT_TRUE(flash_logic_read_valid(FLASH_APP_BASE, 0U));
    TEST_ASSERT_TRUE(flash_logic_read_valid(FLASH_APP_BASE, FLASH_END - FLASH_APP_BASE));
    TEST_ASSERT_TRUE(flash_logic_read_valid(FLASH_CONFIG_BASE, FLASH_PAGE_SIZE * FLASH_CONFIG_PAGE_COUNT));
    TEST_ASSERT_TRUE(flash_logic_read_valid(FLASH_END - 1U, 1U));

    /* Boot 区一律拒绝。 */
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_BOOT_BASE, 0U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_BOOT_BASE, 8U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_APP_BASE - 1U, 1U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_APP_BASE - 4U, 8U));

    /* 越界与 uint32_t 溢出拒绝。 */
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_END, 0U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_END, 1U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_END - 1U, 2U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_APP_BASE, (FLASH_END - FLASH_APP_BASE) + 1U));
    TEST_ASSERT_FALSE(flash_logic_read_valid(FLASH_APP_BASE, UINT32_MAX));
    TEST_ASSERT_FALSE(flash_logic_read_valid(0xFFFFFFFCU, 8U));
}

void test_erase_page_index_maps_pages_and_rejects_boot_or_unaligned(void)
{
    uint32_t page = 0U;

    TEST_ASSERT_TRUE(flash_logic_erase_page_index(FLASH_APP_BASE, &page));
    TEST_ASSERT_EQUAL_UINT32(24U, page);

    TEST_ASSERT_TRUE(flash_logic_erase_page_index(FLASH_CONFIG_BASE, &page));
    TEST_ASSERT_EQUAL_UINT32(62U, page);

    TEST_ASSERT_TRUE(flash_logic_erase_page_index(FLASH_END - FLASH_PAGE_SIZE, &page));
    TEST_ASSERT_EQUAL_UINT32(63U, page);

    /* Boot 区、未对齐、越界、空指针一律拒绝。 */
    TEST_ASSERT_FALSE(flash_logic_erase_page_index(FLASH_BOOT_BASE, &page));
    TEST_ASSERT_FALSE(flash_logic_erase_page_index(FLASH_APP_BASE - FLASH_PAGE_SIZE, &page));
    TEST_ASSERT_FALSE(flash_logic_erase_page_index(FLASH_APP_BASE + 8U, &page));
    TEST_ASSERT_FALSE(flash_logic_erase_page_index(FLASH_END, &page));
    TEST_ASSERT_FALSE(flash_logic_erase_page_index(FLASH_APP_BASE, NULL));
}

void test_program_valid_enforces_alignment_nonzero_bounds_and_no_overflow(void)
{
    TEST_ASSERT_TRUE(flash_logic_program_valid(FLASH_APP_BASE, FLASH_PROGRAM_UNIT));
    TEST_ASSERT_TRUE(flash_logic_program_valid(FLASH_APP_BASE, FLASH_END - FLASH_APP_BASE));
    TEST_ASSERT_TRUE(flash_logic_program_valid(FLASH_END - FLASH_PROGRAM_UNIT, FLASH_PROGRAM_UNIT));

    /* Boot 区、零长度、非 8 字节对齐、越界与溢出均拒绝。 */
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_BOOT_BASE, FLASH_PROGRAM_UNIT));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_APP_BASE - FLASH_PROGRAM_UNIT, FLASH_PROGRAM_UNIT));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_APP_BASE, 0U));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_APP_BASE + 4U, FLASH_PROGRAM_UNIT));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_APP_BASE, 4U));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_END - FLASH_PROGRAM_UNIT, 16U));
    TEST_ASSERT_FALSE(flash_logic_program_valid(FLASH_APP_BASE, UINT32_MAX - 7U));
    TEST_ASSERT_FALSE(flash_logic_program_valid(0xFFFFFFF8U, 16U));
}
