#include "unity.h"

#include "config_store.h"

#define XCAN_BOOT_FLASH_FAKE_IMPLEMENTATION
#include "boot_flash_fake.h"
#include "byte_order.h"

TEST_SOURCE_FILE("byte_order.c")

#define CONFIG_OFFSET      (FLASH_CONFIG_BASE - FLASH_APP_BASE)
#define CONFIG_FIRST_PAGE  (CONFIG_OFFSET / FLASH_PAGE_SIZE)

static uint8_t const OLD_CONFIG[48] = { 1U, 0U, 0U, 0U, 'O', 'l', 'd' };
static uint8_t const NEW_CONFIG[48] = { 2U, 0U, 0U, 0U, 'N', 'e', 'w' };
static uint8_t const FIRST_CONFIG[48] = { 3U, 0U, 0U, 0U, 'F', 'i', 'r', 's', 't' };
static uint8_t const EMPTY_CONFIG[48];

void setUp (void)
{
    flash_fake_reset();
    TEST_ASSERT_FALSE(config_store_prepare_write(NULL));
}

void tearDown (void)
{
}

static bool
write_config (uint8_t const * p_config)
{
    return config_store_prepare_write(p_config) && config_store_commit_write();
}

static void
expect_config (bool b_valid, uint8_t const * p_expected)
{
    uint8_t config[48];
    memset(config, 0xA5, sizeof(config));
    TEST_ASSERT_EQUAL(b_valid, config_store_read(config));
    TEST_ASSERT_EQUAL_HEX8_ARRAY(p_expected, config, sizeof(config));
}

static void
seed_record (uint32_t page, uint32_t sequence, uint8_t const * p_config)
{
    uint8_t * p_record = &s_flash[CONFIG_OFFSET + page * FLASH_PAGE_SIZE];
    byte_order_store_le32(&p_record[0], 0x47464358U);
    byte_order_store_le32(&p_record[4], sequence);
    memcpy(&p_record[8], p_config, 48U);
    byte_order_store_le32(&p_record[56], 0U);
    crc32_begin();
    crc32_update(p_record, 60U);
    byte_order_store_le32(&p_record[60], crc32_end());
}

static void
cut_power_during_write (uint32_t cut_after)
{
    s_ops = 0U;
    s_cut_after = cut_after;
    if (0 == setjmp(s_power_cut))
    {
        (void)write_config(NEW_CONFIG);
        TEST_FAIL_MESSAGE("Configured power cut did not occur");
    }
    s_cut_after = 0U;
    TEST_ASSERT_FALSE(config_store_prepare_write(NULL));
}

void test_config_survives_power_loss_after_each_flash_operation (void)
{
    /* 两次读取、一次擦除、八次双字编程、一次回读。 */
    for (uint32_t cut = 1U; cut <= 12U; cut++)
    {
        flash_fake_reset();
        TEST_ASSERT_TRUE(write_config(FIRST_CONFIG));
        TEST_ASSERT_TRUE(write_config(OLD_CONFIG));
        cut_power_during_write(cut);
        expect_config(true, (cut < 11U) ? OLD_CONFIG : NEW_CONFIG);
    }
}

void test_config_still_has_old_record_when_erase_program_or_verify_fails (void)
{
    for (uint32_t failure = 3U; failure <= 12U; failure++)
    {
        flash_fake_reset();
        TEST_ASSERT_TRUE(write_config(FIRST_CONFIG));
        TEST_ASSERT_TRUE(write_config(OLD_CONFIG));
        s_ops = 0U;
        s_fail_op = failure;
        TEST_ASSERT_FALSE(write_config(NEW_CONFIG));
        TEST_ASSERT_FALSE(config_store_commit_write());
        TEST_ASSERT_EQUAL_HEX8_ARRAY(OLD_CONFIG, &s_flash[CONFIG_OFFSET + FLASH_PAGE_SIZE + 8U], 48U);
        if (failure == 12U)
        {
            /* 回读出错时模拟目标页不可读取，旧记录仍通过全部校验。 */
            s_ecc[CONFIG_FIRST_PAGE] = true;
        }
        expect_config(true, OLD_CONFIG);
    }
}

void test_config_sequence_wraps_in_both_page_orders (void)
{
    seed_record(0U, UINT32_MAX - 1U, FIRST_CONFIG);
    seed_record(1U, UINT32_MAX, OLD_CONFIG);
    expect_config(true, OLD_CONFIG);
    TEST_ASSERT_TRUE(write_config(NEW_CONFIG));
    TEST_ASSERT_EQUAL_UINT32(0U, byte_order_load_le32(&s_flash[CONFIG_OFFSET + 4U]));
    expect_config(true, NEW_CONFIG);
    TEST_ASSERT_TRUE(write_config(FIRST_CONFIG));
    TEST_ASSERT_EQUAL_UINT32(1U, byte_order_load_le32(&s_flash[CONFIG_OFFSET + FLASH_PAGE_SIZE + 4U]));
    expect_config(true, FIRST_CONFIG);

    seed_record(0U, UINT32_MAX, OLD_CONFIG);
    seed_record(1U, 0U, NEW_CONFIG);
    expect_config(true, NEW_CONFIG);
}

void test_config_ignores_and_reuses_ecc_pages (void)
{
    for (uint32_t bad_page = 0U; bad_page < 2U; bad_page++)
    {
        flash_fake_reset();
        seed_record(0U, 0U, FIRST_CONFIG);
        seed_record(1U, 1U, OLD_CONFIG);
        s_ecc[CONFIG_FIRST_PAGE + bad_page] = true;
        expect_config(true, (0U == bad_page) ? OLD_CONFIG : FIRST_CONFIG);
        TEST_ASSERT_TRUE(write_config(NEW_CONFIG));
        TEST_ASSERT_EQUAL_HEX32(FLASH_CONFIG_BASE + bad_page * FLASH_PAGE_SIZE, s_last_erase);
        TEST_ASSERT_FALSE(s_ecc[CONFIG_FIRST_PAGE + bad_page]);
        expect_config(true, NEW_CONFIG);
    }

    s_ecc[CONFIG_FIRST_PAGE] = true;
    s_ecc[CONFIG_FIRST_PAGE + 1U] = true;
    expect_config(false, EMPTY_CONFIG);
    TEST_ASSERT_TRUE(write_config(NEW_CONFIG));
    expect_config(true, NEW_CONFIG);
}

void test_config_checks_reserved_ascii_padding_and_full_length_strings (void)
{
    uint8_t config[48] = { 0U };
    TEST_ASSERT_TRUE(config_store_validate(config));
    memset(&config[4], 0x20, 20U);
    memset(&config[24], 0x7E, 24U);
    TEST_ASSERT_TRUE(config_store_validate(config));

    for (uint32_t i = 1U; i <= 3U; i++)
    {
        config[i] = 1U;
        TEST_ASSERT_FALSE(config_store_validate(config));
        config[i] = 0U;
    }
    uint32_t const starts[] = { 4U, 24U };
    uint8_t const illegal[] = { 0U, 0x1FU, 0x7FU, 0xFFU };
    for (uint32_t field = 0U; field < 2U; field++)
    {
        uint32_t offset = starts[field];
        uint8_t original = config[offset];
        for (uint32_t i = 0U; i < sizeof(illegal); i++)
        {
            config[offset] = illegal[i];
            TEST_ASSERT_FALSE(config_store_validate(config));
            TEST_ASSERT_FALSE(write_config(config));
        }
        config[offset] = original;
    }
    TEST_ASSERT_EQUAL_UINT32(0U, s_ops);
}

void test_config_ignores_bad_crc_reserved_or_invalid_payload_even_if_newer (void)
{
    seed_record(0U, 20U, OLD_CONFIG);
    seed_record(1U, 21U, NEW_CONFIG);
    uint8_t * p_record = &s_flash[CONFIG_OFFSET + FLASH_PAGE_SIZE];
    p_record[60] ^= 1U;
    expect_config(true, OLD_CONFIG);

    seed_record(1U, 21U, NEW_CONFIG);
    p_record[56] = 1U;
    crc32_begin();
    crc32_update(p_record, 60U);
    byte_order_store_le32(&p_record[60], crc32_end());
    expect_config(true, OLD_CONFIG);

    uint8_t config[48] = { 1U, 0U, 0U, 0U, 'A', 0U, 'B' };
    seed_record(1U, 21U, config);
    expect_config(true, OLD_CONFIG);
}
