#include "unity.h"

#include "app_health.h"

static app_health_t s_health;

void setUp(void)
{
    app_health_init(&s_health);
}

void tearDown(void) { }

void test_feeds_only_when_both_tasks_progress_and_within_interval_limit(void)
{
    uint32_t heartbeat = 1U;
    uint32_t last_feed_ms = 0U;
    uint32_t feeds = 0U;

    /* 模拟空闲 CAN 任务每 100 ms 醒来一次、system 任务每 10 ms 运行一次，持续 5 秒。 */
    for (uint32_t now_ms = 10U; now_ms <= 5000U; now_ms += 10U)
    {
        if ((now_ms % 100U) == 0U)
        {
            ++heartbeat;
        }
        app_health_action_t const act = app_health_update(&s_health, &(app_health_input_t){
            .now_ms = now_ms,
            .can_heartbeat = heartbeat,
            .clock_fault = false,
            .usb_init_ok = true,
            .usb_init_failed = false,
            .can_init_failed = false,
        });
        if (act.feed_watchdog)
        {
            if (feeds > 0U)
            {
                uint32_t const delta = now_ms - last_feed_ms;
                TEST_ASSERT_GREATER_OR_EQUAL_UINT32(APP_HEALTH_FEED_INTERVAL_MS, delta);
                TEST_ASSERT_LESS_OR_EQUAL_UINT32(WATCHDOG_TIMEOUT_MS / 4U, delta);
            }
            last_feed_ms = now_ms;
            ++feeds;
        }
        TEST_ASSERT_FALSE(act.confirm_health);
    }
    TEST_ASSERT_GREATER_OR_EQUAL_UINT32(15U, feeds);
}

void test_can_stall_stops_watchdog_feed_and_resets_confirm_window(void)
{
    /* 初始运行 3 秒，正常喂狗。 */
    uint32_t heartbeat = 1U;
    for (uint32_t now_ms = 10U; now_ms <= 3000U; now_ms += 10U)
    {
        if ((now_ms % 100U) == 0U)
        {
            ++heartbeat;
        }
        (void)app_health_update(&s_health, &(app_health_input_t){
            .now_ms = now_ms,
            .can_heartbeat = heartbeat,
            .usb_init_ok = true,
        });
    }

    /* CAN 任务在 3000 ms 后卡死，不再推进 heartbeat；之后至多触发一次补喂（若未喂过当前心跳），随后永远不再喂狗。 */
    uint32_t feeds_after_stall = 0U;
    for (uint32_t now_ms = 3010U; now_ms <= 15000U; now_ms += 10U)
    {
        app_health_action_t const act = app_health_update(&s_health, &(app_health_input_t){
            .now_ms = now_ms,
            .can_heartbeat = heartbeat,
            .usb_init_ok = true,
        });
        if (act.feed_watchdog)
        {
            ++feeds_after_stall;
        }
        TEST_ASSERT_FALSE(act.confirm_health);
    }
    TEST_ASSERT_LESS_OR_EQUAL_UINT32(1U, feeds_after_stall);
}

void test_confirms_health_once_after_10_continuous_seconds_with_wraparound(void)
{
    uint32_t const base_ms = 0xFFFFE000U; /* 跨 uint32_t 回绕验证 */
    uint32_t heartbeat = 0xFFFFFFFEU;     /* 跨 heartbeat 回绕验证 */
    uint32_t confirms = 0U;

    for (uint32_t elapsed = 0U; elapsed <= 15000U; elapsed += 10U)
    {
        if ((elapsed % 100U) == 0U)
        {
            ++heartbeat;
        }
        app_health_action_t const act = app_health_update(&s_health, &(app_health_input_t){
            .now_ms = base_ms + elapsed,
            .can_heartbeat = heartbeat,
            .usb_init_ok = true,
        });
        if (act.confirm_health)
        {
            TEST_ASSERT_EQUAL_UINT32(APP_HEALTH_CONFIRM_MS, elapsed);
            ++confirms;
        }
    }
    TEST_ASSERT_EQUAL_UINT32(1U, confirms);
}

void test_init_faults_suppress_both_feed_and_health_confirmation(void)
{
    struct
    {
        bool clock_fault;
        bool usb_init_ok;
        bool usb_init_failed;
        bool can_init_failed;
    } const cases[] = {
        { .clock_fault = true,  .usb_init_ok = false, .usb_init_failed = false, .can_init_failed = false },
        { .clock_fault = false, .usb_init_ok = false, .usb_init_failed = true,  .can_init_failed = false },
        { .clock_fault = false, .usb_init_ok = true,  .usb_init_failed = false, .can_init_failed = true  },
    };

    for (uint32_t i = 0U; i < (sizeof(cases) / sizeof(cases[0])); ++i)
    {
        app_health_init(&s_health);
        uint32_t heartbeat = 1U;
        for (uint32_t now_ms = 10U; now_ms <= 12000U; now_ms += 10U)
        {
            if ((now_ms % 100U) == 0U)
            {
                ++heartbeat;
            }
            app_health_action_t const act = app_health_update(&s_health, &(app_health_input_t){
                .now_ms = now_ms,
                .can_heartbeat = heartbeat,
                .clock_fault = cases[i].clock_fault,
                .usb_init_ok = cases[i].usb_init_ok,
                .usb_init_failed = cases[i].usb_init_failed,
                .can_init_failed = cases[i].can_init_failed,
            });
            TEST_ASSERT_FALSE(act.feed_watchdog);
            TEST_ASSERT_FALSE(act.confirm_health);
        }
    }
}

void test_no_health_confirm_before_usb_init_ok(void)
{
    uint32_t heartbeat = 1U;

    for (uint32_t now_ms = 10U; now_ms <= 12000U; now_ms += 10U)
    {
        if ((now_ms % 100U) == 0U)
        {
            ++heartbeat;
        }
        app_health_action_t const act = app_health_update(&s_health, &(app_health_input_t){
            .now_ms = now_ms,
            .can_heartbeat = heartbeat,
            .usb_init_ok = false,
        });
        TEST_ASSERT_FALSE(act.confirm_health);
    }
}
