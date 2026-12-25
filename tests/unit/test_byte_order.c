#include "unity.h"

#include "byte_order.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

void setUp (void)
{
}

void tearDown (void)
{
}

void test_load_le16_exact_byte_layout (void)
{
    uint8_t const buf_sample[2] = { 0x34U, 0x12U };
    uint8_t const buf_msb[2]    = { 0x01U, 0x80U };

    TEST_ASSERT_EQUAL_HEX16(0x1234U, byte_order_load_le16(buf_sample));
    TEST_ASSERT_EQUAL_HEX16(0x8001U, byte_order_load_le16(buf_msb));
}

void test_load_le32_exact_byte_layout (void)
{
    uint8_t const buf_sample[4] = { 0x78U, 0x56U, 0x34U, 0x12U };
    uint8_t const buf_msb[4]    = { 0x01U, 0x02U, 0x03U, 0x80U };

    TEST_ASSERT_EQUAL_HEX32(0x12345678U, byte_order_load_le32(buf_sample));
    TEST_ASSERT_EQUAL_HEX32(0x80030201U, byte_order_load_le32(buf_msb));
}

void test_store_le16_exact_byte_layout_and_guards (void)
{
    uint8_t buf[4]              = { 0xAAU, 0x00U, 0x00U, 0x55U };
    uint8_t const expected[4]   = { 0xAAU, 0xCDU, 0xABU, 0x55U };

    byte_order_store_le16(&buf[1], 0xABCDU);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, buf, sizeof(expected));
}

void test_store_le32_exact_byte_layout_and_guards (void)
{
    uint8_t buf[6]              = { 0xAAU, 0x00U, 0x00U, 0x00U, 0x00U, 0x55U };
    uint8_t const expected[6]   = { 0xAAU, 0xEFU, 0xBEU, 0xADU, 0xDEU, 0x55U };

    byte_order_store_le32(&buf[1], 0xDEADBEEFU);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, buf, sizeof(expected));
}

void test_unaligned_offsets_load_and_store (void)
{
    uint8_t raw[12];
    size_t offset = 0U;

    /* 覆盖 0..3 全部偏移，确保奇数与非 4 字节对齐地址读写安全且不越界。 */
    for (offset = 0U; offset < 4U; offset++)
    {
        uint8_t guard = 0xA5U;
        memset(raw, guard, sizeof(raw));

        byte_order_store_le16(&raw[offset + 1U], 0x9E37U);
        TEST_ASSERT_EQUAL_HEX8(guard, raw[offset]);
        TEST_ASSERT_EQUAL_HEX8(0x37U, raw[offset + 1U]);
        TEST_ASSERT_EQUAL_HEX8(0x9EU, raw[offset + 2U]);
        TEST_ASSERT_EQUAL_HEX8(guard, raw[offset + 3U]);
        TEST_ASSERT_EQUAL_HEX16(0x9E37U, byte_order_load_le16(&raw[offset + 1U]));

        memset(raw, guard, sizeof(raw));
        byte_order_store_le32(&raw[offset + 1U], 0xF1E2D3C4U);
        TEST_ASSERT_EQUAL_HEX8(guard, raw[offset]);
        TEST_ASSERT_EQUAL_HEX8(0xC4U, raw[offset + 1U]);
        TEST_ASSERT_EQUAL_HEX8(0xD3U, raw[offset + 2U]);
        TEST_ASSERT_EQUAL_HEX8(0xE2U, raw[offset + 3U]);
        TEST_ASSERT_EQUAL_HEX8(0xF1U, raw[offset + 4U]);
        TEST_ASSERT_EQUAL_HEX8(guard, raw[offset + 5U]);
        TEST_ASSERT_EQUAL_HEX32(0xF1E2D3C4U, byte_order_load_le32(&raw[offset + 1U]));
    }
}

void test_round_trip_and_boundary_values_le16 (void)
{
    uint16_t const cases[] = {
        0x0000U,
        0x0001U,
        0x00FFU,
        0x0100U,
        0x7FFFU,
        0x8000U,
        0xFF00U,
        0xA55AU,
        UINT16_MAX
    };
    size_t idx = 0U;

    for (idx = 0U; idx < (sizeof(cases) / sizeof(cases[0])); idx++)
    {
        uint8_t buf[2] = { 0U, 0U };

        byte_order_store_le16(buf, cases[idx]);
        TEST_ASSERT_EQUAL_HEX16(cases[idx], byte_order_load_le16(buf));
    }
}

void test_round_trip_and_boundary_values_le32 (void)
{
    uint32_t const cases[] = {
        0x00000000U,
        0x00000001U,
        0x000000FFU,
        0x0000FF00U,
        0x00FF0000U,
        0xFF000000U,
        0x7FFFFFFFU,
        0x80000000U,
        0x12345678U,
        0xDEADBEEFU,
        UINT32_MAX
    };
    size_t idx = 0U;

    for (idx = 0U; idx < (sizeof(cases) / sizeof(cases[0])); idx++)
    {
        uint8_t buf[4] = { 0U, 0U, 0U, 0U };

        byte_order_store_le32(buf, cases[idx]);
        TEST_ASSERT_EQUAL_HEX32(cases[idx], byte_order_load_le32(buf));
    }
}

void test_null_pointers_are_handled_safely (void)
{
    TEST_ASSERT_EQUAL_HEX16(0U, byte_order_load_le16(NULL));
    TEST_ASSERT_EQUAL_HEX32(0U, byte_order_load_le32(NULL));
    byte_order_store_le16(NULL, 0x1234U);
    byte_order_store_le32(NULL, 0x12345678U);
}

/*** end of file ***/
