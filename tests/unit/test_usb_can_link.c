#include "unity.h"

#include <string.h>

#include "usb_can_link.h"

#include "mock_can_if.h"
#include "mock_osal_if.h"
#include "mock_usb_if.h"

TEST_SOURCE_FILE("byte_order.c")
TEST_SOURCE_FILE("gs_usb.c")
TEST_SOURCE_FILE("can_diag.c")

static can_capabilities_t const CAPS = {
    .available = true,
    .modes = CAN_MODE_LOOPBACK,
    .clock_hz = 48000000U,
    .nominal = { 1U, 256U, 1U, 128U, 128U, 1U, 512U, 1U },
    .data = { 1U, 32U, 1U, 16U, 16U, 1U, 32U, 1U },
};

static gs_usb_t s_gs;
static usb_can_link_t s_link;

/* 假驱动与假后端的状态。 */
static uint8_t * s_p_rx;
static uint32_t s_receive_calls;
static uint32_t s_send_calls;
static uint32_t s_last_send_echo;
static bool s_send_result;
static bool s_can_has_room;
static uint32_t s_can_send_calls;
static uint32_t s_events_pending;
static uint32_t s_event_tag;
static can_event_type_t s_event_type;
static can_status_t s_status;
static uint32_t s_now_us;

static bool fake_bulk_receive(uint8_t * p_data, uint32_t capacity, int calls)
{
    (void)calls;
    TEST_ASSERT_EQUAL_UINT32(USB_BULK_TRANSFER_MAX, capacity);
    s_p_rx = p_data;
    ++s_receive_calls;
    return true;
}

static bool fake_bulk_send(uint8_t const * p_data, uint32_t length, int calls)
{
    (void)calls;
    (void)length;
    ++s_send_calls;
    s_last_send_echo = p_data[0];
    return s_send_result;
}

static bool fake_can_send(can_frame_t const * p_frame, uint32_t tag, int calls)
{
    (void)p_frame;
    (void)tag;
    (void)calls;
    ++s_can_send_calls;
    return s_can_has_room && (s_status.state != CAN_STATE_BUS_OFF);
}

static bool fake_can_receive(can_event_t * p_event, int calls)
{
    (void)calls;
    if (s_events_pending == 0U)
    {
        return false;
    }
    --s_events_pending;
    memset(p_event, 0, sizeof(*p_event));
    p_event->type = s_event_type;
    p_event->tag = s_event_tag++;
    p_event->timestamp_us = s_now_us;
    if (s_event_type == CAN_EVENT_ERROR)
    {
        p_event->error.state = s_status.state;
    }
    return true;
}

static void fake_can_status(can_status_t * p_status, int calls)
{
    (void)calls;
    *p_status = s_status;
}

static uint32_t fake_timestamp_us(int calls)
{
    (void)calls;
    return s_now_us;
}

static void control(uint8_t request, void * p_data, uint16_t length)
{
    usb_control_request_t const setup = { .request = request, .length = length };
    uint32_t produced = 0U;

    TEST_ASSERT_TRUE(gs_usb_on_control(&s_gs, &setup, p_data, &produced));
}

static void host_start(void)
{
    uint32_t timing[5] = { 6U, 7U, 2U, 1U, 6U };
    uint32_t mode[2] = { 1U, 1U << 1 }; /* START, LOOP_BACK */

    control(1U, timing, sizeof(timing));
    control(2U, mode, sizeof(mode));
}

/* 模拟驱动在中断里完成一次接收。 */
static void host_sends_frame(void)
{
    TEST_ASSERT_NOT_NULL(s_p_rx);
    memset(s_p_rx, 0, 20U);
    s_p_rx[4] = 0x23U;
    s_p_rx[8] = 1U;
    usb_can_link_on_bulk_received(&s_link, 20U);
}

static void reconnect(void)
{
    usb_can_link_on_ready(&s_link, false);
    usb_can_link_on_ready(&s_link, true);
}

void setUp(void)
{
    s_p_rx = NULL;
    s_receive_calls = 0U;
    s_send_calls = 0U;
    s_send_result = true;
    s_can_has_room = true;
    s_can_send_calls = 0U;
    s_events_pending = 0U;
    s_event_tag = 0U;
    s_event_type = CAN_EVENT_SENT;
    s_status = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE };
    s_now_us = 0U;

    osal_critical_enter_Ignore();
    osal_critical_exit_Ignore();
    can_capabilities_IgnoreAndReturn(&CAPS);
    can_start_IgnoreAndReturn(true);
    can_stop_Ignore();
    can_send_Stub(fake_can_send);
    can_receive_Stub(fake_can_receive);
    can_get_status_Stub(fake_can_status);
    can_timestamp_us_Stub(fake_timestamp_us);
    usb_bulk_receive_Stub(fake_bulk_receive);
    usb_bulk_send_Stub(fake_bulk_send);

    gs_usb_init(&s_gs);
    usb_can_link_init(&s_link, &s_gs);
}

void tearDown(void)
{
}

static void start_session(void)
{
    usb_can_link_on_ready(&s_link, true);
    host_start();
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));
}

void test_receive_is_posted_only_when_ready_and_only_once(void)
{
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(0U, s_receive_calls);

    start_session();
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(1U, s_receive_calls);
}

void test_frame_following_start_is_submitted_not_rejected(void)
{
    usb_can_link_on_ready(&s_link, true);
    (void)usb_can_link_step(&s_link);
    host_start();
    host_sends_frame(); /* START 与首帧在同一轮之前到达 */

    (void)usb_can_link_step(&s_link);

    TEST_ASSERT_EQUAL_UINT32(1U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&s_gs));
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_busy_frame_is_held_and_receive_is_not_posted(void)
{
    start_session();
    host_sends_frame();
    s_can_has_room = false;

    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_RETRY_MS, usb_can_link_step(&s_link));
    TEST_ASSERT_EQUAL_UINT32(1U, s_receive_calls);

    s_can_has_room = true;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));
    TEST_ASSERT_EQUAL_UINT32(2U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_busy_frame_is_dropped_after_can_restart(void)
{
    start_session();
    host_sends_frame();
    s_can_has_room = false;
    (void)usb_can_link_step(&s_link);

    host_start();
    s_can_has_room = true;
    (void)usb_can_link_step(&s_link);

    TEST_ASSERT_EQUAL_UINT32(1U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_completion_followed_by_disconnect_is_discarded(void)
{
    start_session();
    host_sends_frame();
    usb_can_link_on_ready(&s_link, false);

    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(0U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, s_receive_calls);

    usb_can_link_on_ready(&s_link, true);
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_busy_frame_is_dropped_on_disconnect(void)
{
    start_session();
    host_sends_frame();
    s_can_has_room = false;
    (void)usb_can_link_step(&s_link);

    reconnect();
    s_can_has_room = true;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));

    TEST_ASSERT_EQUAL_UINT32(1U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_reconnect_before_task_runs_reposts_receive_and_frees_tx(void)
{
    start_session();
    s_events_pending = 1U;
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);

    reconnect(); /* 驱动已归还两个缓冲，任务还没运行 */
    host_start();
    s_events_pending = 1U;
    (void)usb_can_link_step(&s_link);

    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_send_calls);
}

void test_one_send_outstanding_until_completion(void)
{
    start_session();
    s_events_pending = 2U;
    (void)usb_can_link_step(&s_link);
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);

    usb_can_link_on_bulk_sent(&s_link);
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(2U, s_send_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, s_last_send_echo);
}

void test_failed_send_is_retried_with_the_same_frame(void)
{
    start_session();
    s_events_pending = 2U;
    s_send_result = false;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_RETRY_MS, usb_can_link_step(&s_link));

    s_send_result = true;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));

    TEST_ASSERT_EQUAL_UINT32(2U, s_send_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, s_last_send_echo);
    TEST_ASSERT_EQUAL_UINT32(1U, s_events_pending);
}

void test_failed_send_is_dropped_after_disconnect(void)
{
    start_session();
    s_events_pending = 1U;
    s_send_result = false;
    (void)usb_can_link_step(&s_link);

    reconnect();
    s_send_result = true;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);
}

void test_encoded_frame_from_old_session_is_not_sent_after_restart(void)
{
    start_session();
    s_events_pending = 1U;
    s_send_result = false;
    (void)usb_can_link_step(&s_link);

    host_start();
    s_send_result = true;
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);
}

void test_rejected_frame_releases_echo_and_allows_next_frame(void)
{
    start_session();
    host_sends_frame();
    s_p_rx[0] = 7U;
    s_p_rx[8] = 9U;
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(0U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, gs_usb_rejected_frame_count(&s_gs));
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);
    TEST_ASSERT_EQUAL_UINT32(7U, s_last_send_echo);

    host_sends_frame();
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(1U, s_can_send_calls);
}

void test_frame_that_arrived_before_restart_is_discarded_before_first_attempt(void)
{
    start_session();
    host_sends_frame();
    host_start();
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(0U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);
}

void test_bus_off_discards_held_frame_and_waits_for_recovery_on_new_session(void)
{
    start_session();
    s_can_has_room = false;
    host_sends_frame();
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_RETRY_MS, usb_can_link_step(&s_link));

    s_status = (can_status_t){ .state = CAN_STATE_BUS_OFF, .bus_off_count = 1U };
    s_event_type = CAN_EVENT_ERROR;
    s_events_pending = 1U;
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));
    TEST_ASSERT_EQUAL_UINT32(1U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, s_receive_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, s_send_calls);

    usb_can_link_on_bulk_sent(&s_link);
    uint32_t const stop[2] = { 0U, 0U };
    control(2U, (void *)stop, sizeof(stop));
    host_start();
    s_status.bus_off_count = 0U; /* START 成功，硬件仍在等 129×11 位。 */
    s_can_has_room = true;
    (void)usb_can_link_step(&s_link);
    host_sends_frame();
    TEST_ASSERT_EQUAL_UINT32(USB_CAN_LINK_DIAG_PERIOD_MS, usb_can_link_step(&s_link));
    TEST_ASSERT_EQUAL_UINT32(2U, s_can_send_calls);
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(2U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_receive_calls);

    s_status.state = CAN_STATE_ERROR_ACTIVE;
    s_events_pending = 1U;
    (void)usb_can_link_step(&s_link);
    TEST_ASSERT_EQUAL_UINT32(3U, s_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(3U, s_receive_calls);
    TEST_ASSERT_EQUAL_UINT32(2U, s_send_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&s_gs));
}

void test_diagnostics_publish_on_idle_deadline_and_reset_before_first_new_event(void)
{
    start_session();
    s_events_pending = 1U;
    s_now_us = 50000U;
    TEST_ASSERT_EQUAL_UINT32(50U, usb_can_link_step(&s_link));
    bool rx_activity;
    bool tx_activity;
    usb_can_link_take_activity(&s_link, &rx_activity, &tx_activity);
    TEST_ASSERT_FALSE(rx_activity);
    TEST_ASSERT_TRUE(tx_activity);
    usb_can_link_take_activity(&s_link, &rx_activity, &tx_activity);
    TEST_ASSERT_FALSE(tx_activity);

    s_now_us = 100000U;
    (void)usb_can_link_step(&s_link);
    can_diag_stats_t stats;
    usb_can_link_diag_stats(&s_link, &stats);
    TEST_ASSERT_EQUAL_UINT32(1U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(1U, stats.tx_fps);

    s_now_us = 1200000U;
    (void)usb_can_link_step(&s_link);
    usb_can_link_diag_stats(&s_link, &stats);
    TEST_ASSERT_EQUAL_UINT32(1U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.tx_fps);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);

    usb_can_link_on_bulk_sent(&s_link);
    host_start();
    s_events_pending = 1U;
    s_event_type = CAN_EVENT_RECEIVED;
    (void)usb_can_link_step(&s_link);
    s_now_us += 100000U;
    (void)usb_can_link_step(&s_link);
    usb_can_link_diag_stats(&s_link, &stats);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(1U, stats.rx_frames);

    usb_can_link_on_ready(&s_link, false);
    (void)usb_can_link_step(&s_link);
    usb_can_link_diag_stats(&s_link, &stats);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);
}
