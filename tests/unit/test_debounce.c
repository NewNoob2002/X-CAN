#include "unity.h"

#include "debounce.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void setUp (void)
{
}

void tearDown (void)
{
}

void test_init_rejects_invalid_arguments_and_preserves_state (void)
{
    debounce_t deb;

    TEST_ASSERT_TRUE(debounce_init(&deb, true, 3U));
    TEST_ASSERT_TRUE(debounce_state(&deb));

    TEST_ASSERT_FALSE(debounce_init(NULL, false, 3U));
    TEST_ASSERT_FALSE(debounce_init(&deb, false, 0U));

    /* 非法初始化不得破坏已有有效状态。 */
    TEST_ASSERT_TRUE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(NULL, false));
    TEST_ASSERT_FALSE(debounce_state(NULL));
}

void test_bounce_shorter_than_n_does_not_change_state (void)
{
    debounce_t deb;

    TEST_ASSERT_TRUE(debounce_init(&deb, false, 3U));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));
}

void test_changes_on_exactly_n_consecutive_samples_both_directions (void)
{
    debounce_t deb;

    TEST_ASSERT_TRUE(debounce_init(&deb, false, 3U));

    /* 低到高：前两次不翻转，第 3 次翻转，后续同电平不重复上报变化。 */
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_TRUE(debounce_update(&deb, true));
    TEST_ASSERT_TRUE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_TRUE(debounce_state(&deb));

    /* 高到低：同样需要连续 3 次相反采样。 */
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_TRUE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_TRUE(debounce_state(&deb));
    TEST_ASSERT_TRUE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));
}

void test_threshold_one_tracks_every_level_change_immediately (void)
{
    debounce_t deb;

    TEST_ASSERT_TRUE(debounce_init(&deb, true, 1U));
    TEST_ASSERT_TRUE(debounce_state(&deb));

    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_TRUE(debounce_state(&deb));

    TEST_ASSERT_TRUE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));

    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));

    TEST_ASSERT_TRUE(debounce_update(&deb, true));
    TEST_ASSERT_TRUE(debounce_state(&deb));
}

void test_return_to_stable_level_resets_count_in_both_directions (void)
{
    debounce_t deb;

    TEST_ASSERT_TRUE(debounce_init(&deb, false, 4U));

    /* 累计 3 次后回到稳定值，计数必须归零，再给 3 次仍不得翻转。 */
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));

    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));
    TEST_ASSERT_FALSE(debounce_state(&deb));
    TEST_ASSERT_TRUE(debounce_update(&deb, true));
    TEST_ASSERT_TRUE(debounce_state(&deb));

    /* 反向同样验证归零。 */
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_update(&deb, true));

    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_update(&deb, false));
    TEST_ASSERT_TRUE(debounce_state(&deb));
    TEST_ASSERT_TRUE(debounce_update(&deb, false));
    TEST_ASSERT_FALSE(debounce_state(&deb));
}

/*** end of file ***/
