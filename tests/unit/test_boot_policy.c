#include "unity.h"

#include "boot_policy.h"

void setUp (void)
{
}

void tearDown (void)
{
}

void test_boot_policy_all_boolean_combinations_and_failure_threshold (void)
{
    static uint32_t const COUNTS[] = { 0U, 1U, 2U, 3U, 4U, UINT32_MAX };
    static bool const START[8] = { false, true, false, false, false, true, false, false };
    static boot_reason_t const REASONS[8] = {
        BOOT_REASON_INVALID_IMAGE, BOOT_REASON_REQUEST, BOOT_REASON_REQUEST, BOOT_REASON_REQUEST,
        BOOT_REASON_INVALID_IMAGE, BOOT_REASON_REQUEST, BOOT_REASON_REQUEST, BOOT_REASON_REQUEST
    };
    for (uint32_t flags = 0U; flags < 8U; flags++)
    {
        for (uint32_t index = 0U; index < sizeof(COUNTS) / sizeof(COUNTS[0]); index++)
        {
            uint32_t count = COUNTS[index];
            boot_policy_result_t result = boot_policy_decide((flags & 4U) != 0U,
                                                             (flags & 2U) != 0U,
                                                             count,
                                                             (flags & 1U) != 0U);
            if ((1U == flags) && (count >= 3U))
            {
                TEST_ASSERT_FALSE(result.b_start_app);
                TEST_ASSERT_EQUAL_INT(BOOT_REASON_START_FAILURES, result.reason);
                TEST_ASSERT_EQUAL_UINT32(0U, result.failures);
            }
            else
            {
                TEST_ASSERT_EQUAL(START[flags], result.b_start_app);
                TEST_ASSERT_EQUAL_INT(REASONS[flags], result.reason);
                uint32_t expected = (0U == flags) ? count : 0U;
                if (START[flags])
                {
                    expected = (1U == flags) ? count + 1U : 1U;
                }
                TEST_ASSERT_EQUAL_UINT32(expected, result.failures);
            }
        }
    }
}
