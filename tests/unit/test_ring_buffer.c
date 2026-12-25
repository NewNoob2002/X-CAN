#include "unity.h"

#include "ring_buffer.h"

#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

void setUp (void)
{
}

void tearDown (void)
{
}

void test_init_rejects_invalid_arguments_without_modifying_ring (void)
{
    uint8_t storage[16]     = { 0U };
    uint8_t prev_storage[8] = { 0U };
    ring_buffer_t ring;
    uint32_t const bad_caps[] = { 0U, 3U, 5U, 6U, 7U, 12U, 100U, UINT32_MAX };
    size_t idx = 0U;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, prev_storage, 8U));
    atomic_store(&ring.head, 5U);
    atomic_store(&ring.tail, 2U);

    TEST_ASSERT_FALSE(ring_buffer_init(NULL, storage, 8U));
    TEST_ASSERT_FALSE(ring_buffer_init(&ring, NULL, 8U));
    TEST_ASSERT_EQUAL_PTR(prev_storage, ring.p_storage);
    TEST_ASSERT_EQUAL_UINT32(8U, ring.capacity);
    TEST_ASSERT_EQUAL_UINT32(5U, atomic_load(&ring.head));
    TEST_ASSERT_EQUAL_UINT32(2U, atomic_load(&ring.tail));

    for (idx = 0U; idx < (sizeof(bad_caps) / sizeof(bad_caps[0])); idx++)
    {
        TEST_ASSERT_FALSE(ring_buffer_init(&ring, storage, bad_caps[idx]));
        TEST_ASSERT_EQUAL_PTR(prev_storage, ring.p_storage);
        TEST_ASSERT_EQUAL_UINT32(8U, ring.capacity);
        TEST_ASSERT_EQUAL_UINT32(5U, atomic_load(&ring.head));
        TEST_ASSERT_EQUAL_UINT32(2U, atomic_load(&ring.tail));
    }
}

void test_full_capacity_is_usable_including_capacity_one (void)
{
    uint8_t storage8[8]       = { 0U };
    uint8_t const input8[8]   = { 0x10U, 0x21U, 0x32U, 0x43U,
                                  0x54U, 0x65U, 0x76U, 0x87U };
    uint8_t extra             = 0xFFU;
    uint8_t byte_out          = 0U;
    ring_buffer_t ring;
    size_t idx = 0U;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage8, 8U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, input8, 8U));
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, &extra, 1U));

    for (idx = 0U; idx < 8U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_HEX8(input8[idx], byte_out);
    }

    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));

    /* 容量为 1 是最小合法 2 的幂，同样应完整可用。 */
    {
        uint8_t storage1[1] = { 0U };
        uint8_t const one   = 0x5AU;

        TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage1, 1U));
        TEST_ASSERT_TRUE(ring_buffer_write(&ring, &one, 1U));
        TEST_ASSERT_FALSE(ring_buffer_write(&ring, &extra, 1U));
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_HEX8(one, byte_out);
        TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
    }
}

void test_write_is_all_or_nothing_on_overflow (void)
{
    uint8_t storage[8]        = { 0U };
    uint8_t const first[5]    = { 1U, 2U, 3U, 4U, 5U };
    uint8_t const too_big[4]  = { 91U, 92U, 93U, 94U };
    uint8_t const fit[3]      = { 6U, 7U, 8U };
    uint8_t byte_out          = 0U;
    ring_buffer_t ring;
    size_t idx = 0U;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage, 8U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, first, 5U));

    /* 剩余仅 3 字节，写 4 字节和超大长度均不得写入任何字节。 */
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, too_big, 4U));
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, too_big, UINT32_MAX));
    TEST_ASSERT_EQUAL_UINT32(5U, atomic_load(&ring.head));

    /* 原有 3 字节空间仍完整可用。 */
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, fit, 3U));

    for (idx = 0U; idx < 5U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_UINT8(first[idx], byte_out);
    }

    for (idx = 0U; idx < 3U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_UINT8(fit[idx], byte_out);
    }

    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
}

void test_fifo_order_preserved_across_storage_wraparound (void)
{
    uint8_t storage[8]         = { 0U };
    uint8_t const part1[6]     = { 0xA0U, 0xA1U, 0xA2U, 0xA3U, 0xA4U, 0xA5U };
    uint8_t const part2[6]     = { 0xB0U, 0xB1U, 0xB2U, 0xB3U, 0xB4U, 0xB5U };
    uint8_t const expected[8]  = { 0xA4U, 0xA5U, 0xB0U, 0xB1U,
                                   0xB2U, 0xB3U, 0xB4U, 0xB5U };
    uint8_t byte_out           = 0U;
    ring_buffer_t ring;
    size_t idx = 0U;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage, 8U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, part1, 6U));

    for (idx = 0U; idx < 4U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_HEX8(part1[idx], byte_out);
    }

    /* 写索引从 6 跨过 8 回到存储区开头（0..3）。 */
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, part2, 6U));

    for (idx = 0U; idx < 8U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_HEX8(expected[idx], byte_out);
    }

    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
}

void test_index_wraparound_at_2_to_32 (void)
{
    uint8_t storage[8]        = { 0U };
    uint8_t const chunk1[6]   = { 0x11U, 0x22U, 0x33U, 0x44U, 0x55U, 0x66U };
    uint8_t const chunk2[2]   = { 0x77U, 0x88U };
    uint8_t const overflow[3] = { 0xE0U, 0xE1U, 0xE2U };
    uint8_t const expected[8] = { 0x11U, 0x22U, 0x33U, 0x44U,
                                  0x55U, 0x66U, 0x77U, 0x88U };
    uint8_t byte_out          = 0U;
    ring_buffer_t ring;
    size_t idx = 0U;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage, 8U));

    /* 预置自由索引至 0xFFFFFFFD，使后续写入和读取同时跨越 2^32 回绕点。 */
    atomic_store(&ring.head, UINT32_MAX - 2U);
    atomic_store(&ring.tail, UINT32_MAX - 2U);

    TEST_ASSERT_TRUE(ring_buffer_write(&ring, chunk1, 6U));
    TEST_ASSERT_EQUAL_UINT32(3U, atomic_load(&ring.head));

    /* 跨回绕后仅余 2 字节，写 3 字节应整段拒绝，写 2 字节应填满。 */
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, overflow, 3U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, chunk2, 2U));
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, chunk2, 1U));

    for (idx = 0U; idx < 8U; idx++)
    {
        TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
        TEST_ASSERT_EQUAL_HEX8(expected[idx], byte_out);
    }

    TEST_ASSERT_EQUAL_UINT32(5U, atomic_load(&ring.tail));
    TEST_ASSERT_EQUAL_UINT32(5U, atomic_load(&ring.head));
    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
}

void test_zero_length_write_and_null_guards (void)
{
    uint8_t storage[4]      = { 0U };
    uint8_t const fill[4]   = { 1U, 2U, 3U, 4U };
    uint8_t byte_out        = 0xCCU;
    ring_buffer_t ring;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage, 4U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, fill, 0U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, NULL, 0U));
    TEST_ASSERT_EQUAL_UINT32(0U, atomic_load(&ring.head));

    /* 满缓冲时写 0 字节仍应返回 true，且不改动内容。 */
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, fill, 4U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, fill, 0U));
    TEST_ASSERT_TRUE(ring_buffer_write(&ring, NULL, 0U));

    /* 非零长度空指针输入及空控制块应返回 false。 */
    TEST_ASSERT_FALSE(ring_buffer_write(&ring, NULL, 1U));
    TEST_ASSERT_FALSE(ring_buffer_write(NULL, fill, 0U));
    TEST_ASSERT_FALSE(ring_buffer_read_byte(NULL, &byte_out));
    TEST_ASSERT_EQUAL_HEX8(0xCCU, byte_out);
    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, NULL));
}

void test_empty_read_leaves_output_untouched (void)
{
    uint8_t storage[4]      = { 0U };
    uint8_t const sample[2] = { 0x3AU, 0x7CU };
    uint8_t byte_out        = 0xA5U;
    ring_buffer_t ring;

    TEST_ASSERT_TRUE(ring_buffer_init(&ring, storage, 4U));
    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
    TEST_ASSERT_EQUAL_HEX8(0xA5U, byte_out);

    TEST_ASSERT_TRUE(ring_buffer_write(&ring, sample, 2U));
    TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
    TEST_ASSERT_EQUAL_HEX8(0x3AU, byte_out);
    TEST_ASSERT_TRUE(ring_buffer_read_byte(&ring, &byte_out));
    TEST_ASSERT_EQUAL_HEX8(0x7CU, byte_out);

    byte_out = 0x5AU;
    TEST_ASSERT_FALSE(ring_buffer_read_byte(&ring, &byte_out));
    TEST_ASSERT_EQUAL_HEX8(0x5AU, byte_out);
}

/*** end of file ***/
