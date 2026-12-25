#include "unity.h"

#include "usb_setup_filter.h"

void setUp(void) { }
void tearDown(void) { }

static bool allowed(uint8_t type, uint8_t request, uint16_t value, uint16_t index, uint16_t length)
{
    uint8_t const setup[8] = {
        type, request, (uint8_t)value, (uint8_t)(value >> 8), (uint8_t)index,
        (uint8_t)(index >> 8), (uint8_t)length, (uint8_t)(length >> 8),
    };
    return usb_setup_allowed(setup);
}

void test_enumeration_requests_pass(void)
{
    TEST_ASSERT_TRUE(allowed(0x80U, 6U, 0x0100U, 0U, 18U));
    TEST_ASSERT_TRUE(allowed(0x00U, 9U, 1U, 0U, 0U));
    TEST_ASSERT_TRUE(allowed(0x81U, 10U, 0U, 1U, 1U));
    TEST_ASSERT_TRUE(allowed(0x02U, 1U, 0U, 0x81U, 0U));
    TEST_ASSERT_TRUE(allowed(0x82U, 0U, 0U, 0x02U, 2U));
    TEST_ASSERT_TRUE(allowed(0xC0U, 0x20U, 0U, 7U, 338U));
}

void test_out_data_is_limited(void)
{
    TEST_ASSERT_TRUE(allowed(0x41U, 1U, 0U, 0U, 128U));
    TEST_ASSERT_FALSE(allowed(0x41U, 1U, 0U, 0U, 129U));
    TEST_ASSERT_TRUE(allowed(0xC1U, 1U, 0U, 0U, 4096U));
}

void test_requests_unsafe_in_upstream_core_are_stalled(void)
{
    TEST_ASSERT_FALSE(allowed(0x01U, 11U, 0U, 0U, 0U));    /* SET_INTERFACE */
    TEST_ASSERT_FALSE(allowed(0x81U, 10U, 0U, 200U, 1U));  /* 接口号越界 */
    TEST_ASSERT_FALSE(allowed(0x81U, 6U, 0x2200U, 0U, 9U)); /* 无类描述符 */
    TEST_ASSERT_FALSE(allowed(0x02U, 3U, 0U, 0x0FU, 0U));  /* 端点号越界 */
    TEST_ASSERT_FALSE(allowed(0x02U, 3U, 0U, 0U, 0U));     /* EP0 halt */
    TEST_ASSERT_FALSE(allowed(0x02U, 3U, 1U, 0x81U, 0U));
    TEST_ASSERT_FALSE(allowed(0x21U, 0U, 0U, 0U, 0U));     /* 类请求 */
}
