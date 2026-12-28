#include "unity.h"

#include "boot_handoff_logic.h"

void setUp(void) { }
void tearDown(void) { }

void test_round_trip_preserves_request_and_failures(void)
{
    uint32_t words[BOOT_HANDOFF_WORD_COUNT] = { 0U };
    boot_handoff_state_t in = { .request_boot = true, .failures = 2U };
    boot_handoff_state_t out = { 0 };

    boot_handoff_encode(&in, words);
    TEST_ASSERT_TRUE(boot_handoff_decode(words, &out));
    TEST_ASSERT_TRUE(out.request_boot);
    TEST_ASSERT_EQUAL_UINT32(2U, out.failures);

    in.request_boot = false;
    in.failures = 0U;
    boot_handoff_encode(&in, words);
    TEST_ASSERT_TRUE(boot_handoff_decode(words, &out));
    TEST_ASSERT_FALSE(out.request_boot);
    TEST_ASSERT_EQUAL_UINT32(0U, out.failures);
}

void test_uninitialized_or_erased_registers_decode_as_false_zero(void)
{
    uint32_t const zeros[BOOT_HANDOFF_WORD_COUNT] = { 0U, 0U, 0U, 0U };
    uint32_t const ones[BOOT_HANDOFF_WORD_COUNT] = { 0xFFFFFFFFU, 0xFFFFFFFFU, 0xFFFFFFFFU, 0xFFFFFFFFU };
    boot_handoff_state_t out = { .request_boot = true, .failures = 99U };

    TEST_ASSERT_FALSE(boot_handoff_decode(zeros, &out));
    TEST_ASSERT_FALSE(out.request_boot);
    TEST_ASSERT_EQUAL_UINT32(0U, out.failures);

    out.request_boot = true;
    out.failures = 7U;
    TEST_ASSERT_FALSE(boot_handoff_decode(ones, &out));
    TEST_ASSERT_FALSE(out.request_boot);
    TEST_ASSERT_EQUAL_UINT32(0U, out.failures);
}

void test_any_single_bit_corruption_decodes_as_false_zero(void)
{
    uint32_t base[BOOT_HANDOFF_WORD_COUNT];
    boot_handoff_state_t const in = { .request_boot = true, .failures = 3U };
    boot_handoff_encode(&in, base);

    for (uint32_t w = 0U; w < BOOT_HANDOFF_WORD_COUNT; ++w)
    {
        for (uint32_t bit = 0U; bit < 32U; ++bit)
        {
            uint32_t words[BOOT_HANDOFF_WORD_COUNT] = { base[0], base[1], base[2], base[3] };
            boot_handoff_state_t out = { .request_boot = true, .failures = 42U };
            words[w] ^= (1U << bit);

            TEST_ASSERT_FALSE(boot_handoff_decode(words, &out));
            TEST_ASSERT_FALSE(out.request_boot);
            TEST_ASSERT_EQUAL_UINT32(0U, out.failures);
        }
    }
}
