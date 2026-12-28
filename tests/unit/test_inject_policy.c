#include "unity.h"

#include "byte_order.h"
#include "inject_policy.h"
#include "mock_inject_if.h"

TEST_SOURCE_FILE("byte_order.c")

#include <stddef.h>
#include <string.h>

#define UNLOCK       0x20U
#define START        0x21U
#define LOCK         0x22U
#define STATUS       0x23U
#define STATUS_LEN   32U
#define BIT_TIME_NS  2000U

static uint8_t const UNLOCK_MAGIC[] = { 'U', 'N', 'L', 'K' };
static inject_result_t s_result;
static inject_request_t s_expected_start;

void
setUp (void)
{
    inject_policy_init();
    s_result = (inject_result_t){ 0 };
    s_expected_start = (inject_request_t){
        .count = 1U,
        .width_ns = 100U,
        .bit_time_ns = BIT_TIME_NS
    };
}

void
tearDown (void)
{
}

static usb_control_request_t
make_request (uint8_t request, uint16_t value, uint16_t length, bool b_in)
{
    return (usb_control_request_t){
        .interface_number = (uint8_t)USB_INTERFACE_CONTROL,
        .request = request,
        .value = value,
        .length = length,
        .device_to_host = b_in
    };
}

static void
expect_out (usb_control_request_t request,
            uint8_t * p_payload,
            uint32_t now_ms,
            bool b_can_running,
            bool b_accept)
{
    uint32_t length = UINT32_MAX;
    TEST_ASSERT_EQUAL(b_accept, inject_policy_on_control(&request, p_payload, &length,
                                                        now_ms, b_can_running));
    TEST_ASSERT_EQUAL_UINT32(b_accept ? 0U : UINT32_MAX, length);
}

static void
unlock_for (uint16_t seconds, uint32_t now_ms)
{
    uint8_t magic[sizeof(UNLOCK_MAGIC)];
    memcpy(magic, UNLOCK_MAGIC, sizeof(magic));
    expect_out(make_request(UNLOCK, seconds, sizeof(magic), false), magic, now_ms, true, true);
}

static void
host_lock (uint32_t now_ms)
{
    expect_out(make_request(LOCK, 0U, 0U, false), NULL, now_ms, true, true);
}

static void
start_with (inject_request_t const * p_inject, uint32_t now_ms, bool b_can_running, bool b_accept)
{
    uint8_t payload[16] = { 0U };
    payload[0] = p_inject->frame_sync ? 1U : 0U;
    byte_order_store_le16(&payload[2], p_inject->count);
    byte_order_store_le32(&payload[4], p_inject->width_ns);
    byte_order_store_le32(&payload[8], p_inject->delay_ns);
    expect_out(make_request(START, 0U, sizeof(payload), false), payload, now_ms, b_can_running, b_accept);
}

static void
read_status (uint8_t * p_payload, uint16_t w_length, uint32_t now_ms)
{
    usb_control_request_t request = make_request(STATUS, 0U, w_length, true);
    uint32_t length = UINT32_MAX;
    TEST_ASSERT_TRUE(inject_policy_on_control(&request, p_payload, &length, now_ms, true));
    TEST_ASSERT_EQUAL_UINT32((STATUS_LEN < w_length) ? STATUS_LEN : w_length, length);
}

static void
expect_status (uint32_t now_ms, uint8_t state, uint8_t reason, uint16_t remaining, uint32_t unlock_ms)
{
    uint8_t payload[STATUS_LEN];
    read_status(payload, sizeof(payload), now_ms);
    TEST_ASSERT_EQUAL_UINT8(state, payload[0]);
    TEST_ASSERT_EQUAL_UINT8(reason, payload[1]);
    TEST_ASSERT_EQUAL_UINT16(remaining, byte_order_load_le16(&payload[2]));
    TEST_ASSERT_EQUAL_UINT32(unlock_ms, byte_order_load_le32(&payload[4]));
    TEST_ASSERT_EQUAL_UINT32(0U, byte_order_load_le32(&payload[28]));
}

static bool
check_driver_start (inject_request_t const * p_request, int call_count)
{
    (void)call_count;
    TEST_ASSERT_EQUAL(s_expected_start.frame_sync, p_request->frame_sync);
    TEST_ASSERT_EQUAL_UINT16(s_expected_start.count, p_request->count);
    TEST_ASSERT_EQUAL_UINT32(s_expected_start.width_ns, p_request->width_ns);
    TEST_ASSERT_EQUAL_UINT32(s_expected_start.delay_ns, p_request->delay_ns);
    TEST_ASSERT_EQUAL_UINT32(s_expected_start.bit_time_ns, p_request->bit_time_ns);
    return true;
}

static void
expect_driver_start (void)
{
    inject_start_ExpectAnyArgsAndReturn(true);
    inject_start_AddCallback(check_driver_start);
}

static void
expect_result (inject_result_t * p_result)
{
    inject_get_result_ExpectAnyArgs();
    inject_get_result_ReturnThruPtr_p_result(p_result);
}

static void
expect_abort (void)
{
    inject_abort_Expect();
    expect_result(&s_result);
}

void
test_status_wire_snapshot_and_every_prefix_length (void)
{
    expect_status(0U, 0U, 0U, 0U, 0U);
    unlock_for(60U, 0U);
    s_expected_start = (inject_request_t){
        .frame_sync = true,
        .count = 256U,
        .width_ns = 500000U,
        .delay_ns = 10000000U,
        .bit_time_ns = BIT_TIME_NS
    };
    start_with(&s_expected_start, 10U, true, true);
    expect_status(10U, 2U, 0U, 256U, 59990U);
    expect_driver_start();
    s_result = (inject_result_t){
        .running = true, .remaining = 250U, .injected = 4U, .missed = 2U,
        .last_ns = 0x010203U, .min_ns = 0x010101U, .max_ns = 0x020304U
    };
    expect_result(&s_result);
    inject_policy_poll(10U, true, BIT_TIME_NS);

    uint8_t const expected[STATUS_LEN] = {
        2U, 0U, 0xFAU, 0U, 0x56U, 0xEAU, 0U, 0U,
        4U, 0U, 0U, 0U, 2U, 0U, 0U, 0U,
        3U, 2U, 1U, 0U, 1U, 1U, 1U, 0U, 4U, 3U, 2U, 0U,
        0U, 0U, 0U, 0U
    };
    read_status(NULL, 0U, 10U);
    for (uint16_t size = 1U; size <= (STATUS_LEN + 1U); size++)
    {
        uint8_t payload[STATUS_LEN + 1U];
        uint16_t copied = (STATUS_LEN < size) ? STATUS_LEN : size;
        memset(payload, 0xA5, sizeof(payload));
        read_status(payload, size, 10U);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, payload, copied);
        TEST_ASSERT_EQUAL_HEX8(0xA5U, payload[copied]);
    }
}

void
test_invalid_request_headers_and_unlocks_leave_state_unchanged (void)
{
    uint8_t payload[32] = { 'U', 'N', 'L', 'K' };
    usb_control_request_t const invalid[] = {
        { USB_INTERFACE_CAN, UNLOCK, 1U, 4U, false },
        { USB_INTERFACE_CONTROL, 0x1FU, 0U, 0U, false },
        { USB_INTERFACE_CONTROL, 0x24U, 0U, 32U, true },
        { USB_INTERFACE_CONTROL, UNLOCK, 1U, 4U, true },
        { USB_INTERFACE_CONTROL, UNLOCK, 0U, 4U, false },
        { USB_INTERFACE_CONTROL, UNLOCK, 61U, 4U, false },
        { USB_INTERFACE_CONTROL, UNLOCK, 1U, 3U, false },
        { USB_INTERFACE_CONTROL, UNLOCK, 1U, 5U, false },
        { USB_INTERFACE_CONTROL, START, 0U, 16U, true },
        { USB_INTERFACE_CONTROL, START, 1U, 16U, false },
        { USB_INTERFACE_CONTROL, START, 0U, 15U, false },
        { USB_INTERFACE_CONTROL, START, 0U, 17U, false },
        { USB_INTERFACE_CONTROL, LOCK, 0U, 0U, true },
        { USB_INTERFACE_CONTROL, LOCK, 1U, 0U, false },
        { USB_INTERFACE_CONTROL, LOCK, 0U, 1U, false },
        { USB_INTERFACE_CONTROL, STATUS, 0U, 32U, false },
        { USB_INTERFACE_CONTROL, STATUS, 1U, 32U, true }
    };

    unlock_for(2U, 100U);
    for (size_t i = 0U; i < sizeof(invalid) / sizeof(invalid[0]); i++)
    {
        expect_out(invalid[i], payload, 100U, true, false);
        expect_status(100U, 1U, 0U, 0U, 2000U);
    }
    usb_control_request_t unlock = make_request(UNLOCK, 1U, 4U, false);
    expect_out(unlock, payload, 100U, false, false);
    expect_out(unlock, NULL, 100U, true, false);
    payload[3] = 'X';
    expect_out(unlock, payload, 100U, true, false);
    expect_out(make_request(START, 0U, 16U, false), NULL, 100U, true, false);
    expect_out(make_request(STATUS, 0U, 1U, true), NULL, 100U, true, false);
    expect_status(100U, 1U, 0U, 0U, 2000U);
}

void
test_invalid_start_fields_leave_state_unchanged (void)
{
    uint8_t const invalid[][16] = {
        { 2U, 0U, 1U, 0U, 100U },                        /* mode */
        { 0U, 1U, 1U, 0U, 100U },                        /* 保留 */
        { 1U, 0U, 0U, 0U, 100U },                        /* count = 0 */
        { 1U, 0U, 1U, 1U, 100U },                        /* count = 257 */
        { 1U, 0U, 1U, 0U, 99U },                         /* width_ns = 99 */
        { 1U, 0U, 1U, 0U, 0x21U, 0xA1U, 7U },           /* width_ns = 500001 */
        { 1U, 0U, 1U, 0U, 100U, 0U, 0U, 0U, 0x81U, 0x96U, 0x98U }, /* delay_ns = 10000001 */
        { 0U, 0U, 2U, 0U, 100U },                        /* 立即模式 count != 1 */
        { 0U, 0U, 1U, 0U, 100U, 0U, 0U, 0U, 1U },       /* 立即模式 delay_ns != 0 */
        { 0U, 0U, 1U, 0U, 100U, 0U, 0U, 0U, 0U, 0U, 0U, 0U, 0U, 0U, 0U, 1U }
    };

    start_with(&s_expected_start, 0U, true, false);
    expect_status(0U, 0U, 0U, 0U, 0U);
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, false, false);
    for (size_t i = 0U; i < sizeof(invalid) / sizeof(invalid[0]); i++)
    {
        uint8_t payload[16];
        memcpy(payload, invalid[i], sizeof(payload));
        expect_out(make_request(START, 0U, sizeof(payload), false), payload, 0U, true, false);
        expect_status(0U, 1U, 0U, 0U, 1000U);
    }
    start_with(&s_expected_start, 1000U, true, false);
    expect_status(1000U, 1U, 0U, 0U, 0U);
}

void
test_completion_returns_to_unlocked_and_duplicate_starts_stall (void)
{
    unlock_for(2U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    start_with(&s_expected_start, 0U, true, false);
    expect_status(0U, 2U, 0U, 1U, 2000U);
    s_result.running = true;
    s_result.remaining = 1U;
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(20U, true, BIT_TIME_NS);
    start_with(&s_expected_start, 20U, true, false);
    expect_status(20U, 2U, 0U, 1U, 1980U);

    s_result = (inject_result_t){ .injected = 1U };
    expect_result(&s_result);
    inject_policy_poll(30U, true, BIT_TIME_NS);
    expect_status(30U, 1U, 0U, 0U, 1970U);
    uint8_t payload[STATUS_LEN];
    read_status(payload, sizeof(payload), 30U);
    TEST_ASSERT_EQUAL_UINT32(1U, byte_order_load_le32(&payload[8]));
    start_with(&s_expected_start, 30U, true, true);
    read_status(payload, sizeof(payload), 30U);
    TEST_ASSERT_EQUAL_UINT32(0U, byte_order_load_le32(&payload[8]));
}

void
test_host_lock_cancels_pending_start_before_poll (void)
{
    unlock_for(2U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    host_lock(2U);
    expect_status(2U, 0U, 1U, 0U, 0U);
    expect_abort();
    inject_policy_poll(3U, true, BIT_TIME_NS);
    start_with(&s_expected_start, 3U, true, false);
}

void
test_link_down_cancels_pending_start_even_if_can_remains_running (void)
{
    unlock_for(2U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    inject_policy_on_link_down();
    expect_status(0U, 0U, 3U, 0U, 0U);
    expect_abort();
    inject_policy_poll(3U, true, BIT_TIME_NS);
    start_with(&s_expected_start, 3U, true, false);
}

void
test_lock_then_unlock_and_start_still_aborts_old_running_task_first (void)
{
    unlock_for(2U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(0U, true, BIT_TIME_NS);

    host_lock(1U);
    unlock_for(1U, 2U);
    s_expected_start.frame_sync = true;
    s_expected_start.count = 8U;
    s_expected_start.width_ns = 200U;
    start_with(&s_expected_start, 3U, true, true);
    expect_status(3U, 2U, 1U, 8U, 999U);
    s_result = (inject_result_t){ .remaining = 1U };
    inject_result_t new_result = { .running = true, .remaining = 8U };
    expect_abort();
    expect_driver_start();
    expect_result(&new_result);
    inject_policy_poll(4U, true, BIT_TIME_NS);
    expect_status(4U, 2U, 1U, 8U, 998U);
}

void
test_renewal_at_deadline_before_poll_keeps_running_across_tick_wrap (void)
{
    uint32_t start_ms = UINT32_MAX - 949U;
    unlock_for(1U, start_ms);
    start_with(&s_expected_start, start_ms, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(start_ms, true, BIT_TIME_NS);
    expect_status(UINT32_MAX, 2U, 0U, 1U, 51U);
    expect_status(0U, 2U, 0U, 1U, 50U);
    expect_status(49U, 2U, 0U, 1U, 1U);

    unlock_for(1U, 50U);
    expect_result(&s_result);
    inject_policy_poll(50U, true, BIT_TIME_NS);
    expect_status(50U, 2U, 0U, 1U, 1000U);
}

void
test_timeout_at_deadline_aborts_running_task_before_later_unlock (void)
{
    uint32_t start_ms = UINT32_MAX - 949U;
    unlock_for(1U, start_ms);
    start_with(&s_expected_start, start_ms, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(start_ms, true, BIT_TIME_NS);

    s_result.running = false;
    expect_abort();
    inject_policy_poll(50U, true, BIT_TIME_NS);
    expect_status(50U, 0U, 2U, 1U, 0U);
    unlock_for(1U, 50U);
    expect_status(50U, 1U, 2U, 1U, 1000U);
}

static void
renew_while_aborting (int call_count)
{
    (void)call_count;
    expect_status(1000U, 0U, 2U, 1U, 0U);
    unlock_for(1U, 1000U);
    s_expected_start.width_ns = 250U;
    start_with(&s_expected_start, 1000U, true, true);
}

void
test_renewal_during_timeout_abort_can_queue_next_task (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(990U, true, BIT_TIME_NS);

    inject_result_t aborted = { .remaining = 1U };
    inject_abort_Expect();
    inject_abort_AddCallback(renew_while_aborting);
    expect_result(&aborted);
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(1000U, true, BIT_TIME_NS);
    expect_status(1000U, 2U, 2U, 1U, 1000U);
}

static void
interrupt_during_result_copy (inject_result_t * p_result, int call_count)
{
    (void)call_count;
    inject_get_result_AddCallback(NULL);
    *p_result = (inject_result_t){ .remaining = 9U, .injected = 4U };
    expect_status(30U, 2U, 0U, 1U, 1970U);
    host_lock(30U);
    expect_status(30U, 0U, 1U, 1U, 0U);
    unlock_for(1U, 30U);
    s_expected_start.count = 5U;
    s_expected_start.frame_sync = true;
    start_with(&s_expected_start, 30U, true, true);
    expect_status(30U, 2U, 1U, 5U, 1000U);
}

void
test_isr_decides_status_from_one_publication_and_cancels_stale_completion (void)
{
    unlock_for(2U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(0U, true, BIT_TIME_NS);

    inject_get_result_ExpectAnyArgs();
    inject_get_result_AddCallback(interrupt_during_result_copy);
    s_result.running = false;
    expect_abort();
    inject_policy_poll(30U, true, BIT_TIME_NS);
    expect_status(30U, 2U, 1U, 5U, 1000U);

    s_result = (inject_result_t){ .running = true, .remaining = 4U, .injected = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(31U, true, BIT_TIME_NS);
    expect_status(31U, 2U, 1U, 4U, 999U);
}

static bool
link_down_during_start (inject_request_t const * p_request, int call_count)
{
    (void)check_driver_start(p_request, call_count);
    inject_policy_on_link_down();
    return true;
}

void
test_link_down_during_driver_call_aborts_in_same_poll (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    inject_start_ExpectAnyArgsAndReturn(true);
    inject_start_AddCallback(link_down_during_start);
    expect_abort();
    inject_policy_poll(0U, true, BIT_TIME_NS);
    expect_status(0U, 0U, 3U, 0U, 0U);
}

void
test_driver_start_rejection_locks_with_driver_reason (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    inject_start_ExpectAnyArgsAndReturn(false);
    expect_abort();
    inject_policy_poll(0U, true, BIT_TIME_NS);
    expect_status(0U, 0U, 4U, 0U, 0U);
}

void
test_timeout_cancels_pending_start (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 999U, true, true);
    expect_abort();
    inject_policy_poll(1000U, true, BIT_TIME_NS);
    expect_status(1000U, 0U, 2U, 0U, 0U);
}

void
test_poll_with_can_stopped_preserves_power_on_and_host_lock_reasons (void)
{
    inject_policy_poll(10U, false, 0U);
    expect_status(10U, 0U, 0U, 0U, 0U);

    unlock_for(1U, 20U);
    host_lock(25U);
    expect_abort();
    inject_policy_poll(30U, true, BIT_TIME_NS);
    expect_status(30U, 0U, 1U, 0U, 0U);

    inject_policy_poll(40U, false, 0U);
    expect_status(40U, 0U, 1U, 0U, 0U);
}

void
test_poll_with_can_stopped_cancels_pending_start_and_does_not_repeat_abort (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    expect_abort();
    inject_policy_poll(1U, false, BIT_TIME_NS);
    expect_status(1U, 0U, 3U, 0U, 0U);
    inject_policy_poll(2U, false, BIT_TIME_NS);
}

void
test_lock_now_aborts_synchronously_and_retains_last_result (void)
{
    unlock_for(1U, 0U);
    start_with(&s_expected_start, 0U, true, true);
    s_result = (inject_result_t){ .running = true, .remaining = 1U };
    expect_driver_start();
    expect_result(&s_result);
    inject_policy_poll(0U, true, BIT_TIME_NS);

    s_result = (inject_result_t){ .injected = 1U, .last_ns = 133U };
    expect_abort();
    inject_policy_lock_now();
    expect_status(1U, 0U, 3U, 0U, 0U);
    uint8_t payload[STATUS_LEN];
    read_status(payload, sizeof(payload), 1U);
    TEST_ASSERT_EQUAL_UINT32(133U, byte_order_load_le32(&payload[16]));
    inject_policy_poll(1U, false, BIT_TIME_NS);
}

/*** end of file ***/
