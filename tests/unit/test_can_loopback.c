#include "unity.h"

#include "can_if.h"

TEST_SOURCE_FILE("can_loopback.c")

uint32_t can_timestamp_us(void)
{
    return 1234U;
}

static can_config_t const LOOPBACK = {
    .modes = CAN_MODE_LOOPBACK,
    .nominal = { .prop_seg = 6U, .phase_seg1 = 7U, .phase_seg2 = 2U, .sjw = 1U, .brp = 6U },
};

void setUp(void)
{
    can_stop();
}

void tearDown(void)
{
}

void test_start_without_loopback_fails_and_stays_stopped(void)
{
    can_config_t config = LOOPBACK;
    can_status_t status;

    config.modes = 0U;
    TEST_ASSERT_FALSE(can_start(&config));
    can_get_status(&status);
    TEST_ASSERT_EQUAL(CAN_STATE_STOPPED, status.state);

    config.modes = CAN_MODE_LOOPBACK | CAN_MODE_LISTEN_ONLY;
    TEST_ASSERT_FALSE(can_start(&config));
}

void test_each_send_queues_sent_then_received(void)
{
    can_frame_t const frame = { .id = 0x123U, .length = 2U, .data = { 1U, 2U } };
    can_event_t event;

    TEST_ASSERT_TRUE(can_start(&LOOPBACK));
    TEST_ASSERT_TRUE(can_send(&frame, 7U));

    TEST_ASSERT_TRUE(can_receive(&event));
    TEST_ASSERT_EQUAL(CAN_EVENT_SENT, event.type);
    TEST_ASSERT_EQUAL_UINT32(7U, event.tag);
    TEST_ASSERT_EQUAL_UINT32(1234U, event.timestamp_us);
    TEST_ASSERT_TRUE(can_receive(&event));
    TEST_ASSERT_EQUAL(CAN_EVENT_RECEIVED, event.type);
    TEST_ASSERT_EQUAL_UINT32(0x123U, event.frame.id);
    TEST_ASSERT_FALSE(can_receive(&event));
}

void test_full_queue_rejects_without_partial_events(void)
{
    can_frame_t const frame = { .id = 1U };
    can_event_t event;
    uint32_t accepted = 0U;
    uint32_t events = 0U;

    TEST_ASSERT_TRUE(can_start(&LOOPBACK));
    while (can_send(&frame, accepted))
    {
        ++accepted;
    }
    TEST_ASSERT_TRUE(can_receive(&event));
    ++events;
    TEST_ASSERT_FALSE(can_send(&frame, 99U)); /* 只空出一个位置 */
    while (can_receive(&event))
    {
        ++events;
    }
    TEST_ASSERT_EQUAL_UINT32(2U * accepted, events);
}

void test_stop_clears_queue_and_rejects_send(void)
{
    can_frame_t const frame = { .id = 1U };
    can_event_t event;

    TEST_ASSERT_TRUE(can_start(&LOOPBACK));
    TEST_ASSERT_TRUE(can_send(&frame, 1U));
    can_stop();
    TEST_ASSERT_FALSE(can_receive(&event));
    TEST_ASSERT_FALSE(can_send(&frame, 2U));
}
