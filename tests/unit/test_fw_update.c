#include "unity.h"

#include "fw_update.h"

#define XCAN_BOOT_FLASH_FAKE_IMPLEMENTATION
#include "boot_flash_fake.h"
#include "byte_order.h"
#include "config_store.h"

TEST_SOURCE_FILE("byte_order.c")

#define GET_INFO    0x01U
#define GET_STATUS  0x02U
#define FW_BEGIN    0x10U
#define FW_DATA     0x11U
#define FW_FINISH   0x12U
#define FW_ABORT    0x13U
#define CFG_READ    0x20U
#define CFG_WRITE   0x21U
#define REBOOT      0x30U

#define BLOCK_SIZE  128U
#define APP_PAGES   38U
#define APP_CAPACITY 77824U

#define IDLE      0U
#define RECEIVING 1U
#define DONE      2U
#define FAILED    3U

static fw_update_params_t const PARAMS = {
    .boot_major = 1U,
    .boot_minor = 2U,
    .boot_patch = 3U,
    .boot_reason = 2U,
    .device_id = { 0xA0U, 1U, 2U, 3U, 4U, 5U, 6U, 7U, 8U, 9U, 10U, 0xABU },
    .b_development_key = true,
    .b_app_valid = true,
    .app_version = { .major = 4U, .minor = 5U, .revision = 0x1234U, .build = 0x89ABCDEFU },
    .config_read = config_store_read,
    .config_validate = config_store_validate,
    .config_prepare_write = config_store_prepare_write,
    .config_commit_write = config_store_commit_write
};

static uint8_t const INITIAL_INFO[40] = {
    1U, 0U, 1U, 2U, 3U, 3U, 128U, 0U,
    0U, 0x30U, 1U, 0U, 4U, 5U, 0x34U, 0x12U,
    0xEFU, 0xCDU, 0xABU, 0x89U, 2U, 0U, 0U, 0U,
    0U, 0U, 0U, 0U, 0xA0U, 1U, 2U, 3U,
    4U, 5U, 6U, 7U, 8U, 9U, 10U, 0xABU
};
static uint8_t const IMAGE_VERSION_BYTES[8] = { 9U, 8U, 0xBCU, 0x9AU, 0x67U, 0x45U, 0x23U, 1U };
static uint8_t const EMPTY_CONFIG[48];
static uint8_t const ZERO_VERSION[8];
static uint8_t const CONFIG[48] = { 7U, 0U, 0U, 0U, 'A', 'B', 'C' };
static bool s_b_verify_ok;
static uint32_t s_verify_calls;
static uint32_t s_hook_calls;

bool
image_verify (image_version_t * p_version)
{
    TEST_ASSERT_FALSE(s_in_usb_isr);
    s_verify_calls++;
    *p_version = (image_version_t){ .major = 9U, .minor = 8U, .revision = 0x9ABCU, .build = 0x01234567U };
    return s_b_verify_ok;
}

void setUp (void)
{
    flash_fake_reset();
    s_b_verify_ok = true;
    s_verify_calls = 0U;
    s_hook_calls = 0U;
    fw_update_init(&PARAMS);
}

void tearDown (void)
{
}

static bool
control (usb_control_request_t const * p_request, uint8_t * p_data, uint32_t * p_length)
{
    s_in_usb_isr = true;
    bool b_ok = fw_update_on_control(p_request, p_data, p_length);
    s_in_usb_isr = false;
    return b_ok;
}

static bool
send_out (uint8_t request, uint16_t value, uint16_t length, uint8_t * p_data)
{
    usb_control_request_t const setup = { .request = request, .value = value, .length = length };
    uint32_t actual = UINT32_MAX;
    bool b_ok = control(&setup, p_data, &actual);
    TEST_ASSERT_EQUAL_UINT32(b_ok ? 0U : UINT32_MAX, actual);
    return b_ok;
}

static void
read_in (uint8_t request, uint16_t requested, uint32_t expected, uint8_t * p_data)
{
    usb_control_request_t const setup = {
        .request = request, .length = requested, .device_to_host = true
    };
    uint32_t actual = UINT32_MAX;
    TEST_ASSERT_TRUE(control(&setup, p_data, &actual));
    TEST_ASSERT_EQUAL_UINT32(expected, actual);
}

static void
disconnect (void)
{
    s_in_usb_isr = true;
    fw_update_on_disconnect();
    s_in_usb_isr = false;
}

static fw_update_reboot_t
poll_once (void)
{
    uint32_t mutations = s_erase_calls + s_program_calls;
    fw_update_reboot_t reboot = fw_update_poll();
    TEST_ASSERT_TRUE(s_erase_calls + s_program_calls <= mutations + 1U);
    return reboot;
}

static void
expect_status (uint8_t state, bool b_busy, uint8_t error,
               uint32_t received, uint32_t size, uint32_t blocks)
{
    uint8_t status[16];
    read_in(GET_STATUS, sizeof(status), sizeof(status), status);
    TEST_ASSERT_EQUAL_UINT8(state, status[0]);
    TEST_ASSERT_EQUAL_UINT8(b_busy ? 1U : 0U, status[1]);
    TEST_ASSERT_EQUAL_UINT8(error, status[2]);
    TEST_ASSERT_EQUAL_UINT8(0U, status[3]);
    TEST_ASSERT_EQUAL_UINT32(received, byte_order_load_le32(&status[4]));
    TEST_ASSERT_EQUAL_UINT32(size, byte_order_load_le32(&status[8]));
    TEST_ASSERT_EQUAL_UINT32(blocks, byte_order_load_le32(&status[12]));
}

static void
expect_info_version (uint8_t flags, uint8_t const * p_version)
{
    uint8_t info[40];
    read_in(GET_INFO, sizeof(info), sizeof(info), info);
    TEST_ASSERT_EQUAL_HEX8(flags, info[5]);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(p_version, &info[12], 8U);
}

static bool
queue_begin (uint32_t size, uint32_t crc)
{
    uint8_t data[8];
    byte_order_store_le32(&data[0], size);
    byte_order_store_le32(&data[4], crc);
    return send_out(FW_BEGIN, 0U, sizeof(data), data);
}

static void
erase_app (uint32_t size, uint32_t crc)
{
    uint32_t erase_start = s_erase_calls;
    uint32_t program_start = s_program_calls;
    TEST_ASSERT_TRUE(queue_begin(size, crc));
    for (uint32_t i = 0U; i < APP_PAGES; i++)
    {
        TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
        TEST_ASSERT_EQUAL_UINT32(erase_start + i + 1U, s_erase_calls);
        TEST_ASSERT_EQUAL_HEX32(FLASH_APP_BASE + i * FLASH_PAGE_SIZE, s_last_erase);
    }
    TEST_ASSERT_EQUAL_UINT32(program_start, s_program_calls);
    expect_status(RECEIVING, false, 0U, 0U, size, 0U);
    expect_info_version(1U, ZERO_VERSION);
}

static void
fill_image (uint8_t * p_block, uint32_t block_number)
{
    for (uint32_t i = 0U; i < BLOCK_SIZE; i++)
    {
        p_block[i] = (uint8_t)(block_number * 13U + i * 17U);
    }
}

static void
transfer_image (uint32_t size)
{
    uint8_t block[BLOCK_SIZE];
    crc32_begin();
    for (uint32_t offset = 0U; offset < size; offset += BLOCK_SIZE)
    {
        fill_image(block, offset / BLOCK_SIZE);
        uint32_t remaining = size - offset;
        crc32_update(block, (remaining < BLOCK_SIZE) ? remaining : BLOCK_SIZE);
    }
    erase_app(size, crc32_end());
    uint32_t blocks = 0U;
    for (uint32_t offset = 0U; offset < size; offset += BLOCK_SIZE)
    {
        uint32_t remaining = size - offset;
        uint16_t length = (remaining < BLOCK_SIZE) ? (uint16_t)remaining : BLOCK_SIZE;
        fill_image(block, blocks);
        TEST_ASSERT_TRUE(send_out(FW_DATA, (uint16_t)blocks, length, block));
        memset(block, 0x00, sizeof(block));
        expect_status(RECEIVING, true, 0U, offset, size, blocks);
        TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
        fill_image(block, blocks);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(block, &s_flash[offset], length);
        uint32_t padded = (length + 7U) & ~7U;
        TEST_ASSERT_EQUAL_UINT32(padded, s_last_program_len);
        for (uint32_t i = length; i < padded; i++)
        {
            TEST_ASSERT_EQUAL_HEX8(0xFFU, s_flash[offset + i]);
        }
        blocks++;
        expect_status(RECEIVING, false, 0U, offset + length, size, blocks);
    }
    TEST_ASSERT_FALSE(send_out(FW_DATA, (uint16_t)blocks, 1U, block));
    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
    expect_status(DONE, false, 0U, size, size, blocks);
    expect_info_version(3U, IMAGE_VERSION_BYTES);
}

void test_normal_upgrade_and_all_final_lengths_including_capacity (void)
{
    for (uint32_t tail = 1U; tail <= 128U; tail++)
    {
        uint32_t size = (1U == tail) ? 1U : BLOCK_SIZE + tail;
        transfer_image(size);
    }
    transfer_image(APP_CAPACITY);
    TEST_ASSERT_EQUAL_UINT32(129U, s_verify_calls);
    TEST_ASSERT_TRUE(send_out(REBOOT, 0U, 0U, NULL));
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NORMAL, poll_once());
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
    TEST_ASSERT_TRUE(send_out(REBOOT, 1U, 0U, NULL));
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_STAY, poll_once());
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
}

void test_bad_size_block_number_length_and_duplicate_stall_without_mutation (void)
{
    TEST_ASSERT_FALSE(queue_begin(0U, 0U));
    TEST_ASSERT_FALSE(queue_begin(APP_CAPACITY + 1U, 0U));
    expect_status(IDLE, false, 0U, 0U, 0U, 0U);
    TEST_ASSERT_EQUAL_UINT32(0U, s_erase_calls);
    erase_app(129U, 0U);
    uint8_t data[129] = { 0U };
    TEST_ASSERT_FALSE(send_out(FW_DATA, 1U, 128U, data));
    TEST_ASSERT_FALSE(send_out(FW_DATA, UINT16_MAX, 128U, data));
    TEST_ASSERT_FALSE(send_out(FW_DATA, 0U, 127U, data));
    TEST_ASSERT_FALSE(send_out(FW_DATA, 0U, 129U, data));
    TEST_ASSERT_FALSE(send_out(FW_DATA, 0U, 0U, NULL));
    expect_status(RECEIVING, false, 0U, 0U, 129U, 0U);
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 128U, data));
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
    TEST_ASSERT_FALSE(send_out(FW_DATA, 0U, 1U, data));
    TEST_ASSERT_FALSE(send_out(FW_DATA, 1U, 2U, data));
    expect_status(RECEIVING, false, 0U, 128U, 129U, 1U);
    TEST_ASSERT_EQUAL_UINT32(1U, s_program_calls);
    TEST_ASSERT_TRUE(send_out(FW_DATA, 1U, 1U, data));
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
    expect_status(RECEIVING, false, 0U, 129U, 129U, 2U);
}

void test_in_requests_truncate_and_honor_direction_interface_and_value (void)
{
    uint8_t empty_status[16] = { 0U };
    uint8_t const * expected[] = { INITIAL_INFO, empty_status, EMPTY_CONFIG };
    uint8_t const requests[] = { GET_INFO, GET_STATUS, CFG_READ };
    uint16_t const sizes[] = { 40U, 16U, 48U };
    for (uint32_t i = 0U; i < 3U; i++)
    {
        uint16_t const lengths[] = { 0U, 1U, (uint16_t)(sizes[i] - 1U), sizes[i], 128U, UINT16_MAX };
        for (uint32_t j = 0U; j < sizeof(lengths) / sizeof(lengths[0]); j++)
        {
            uint8_t data[49];
            memset(data, 0xA5, sizeof(data));
            uint32_t expected_length = (lengths[j] < sizes[i]) ? lengths[j] : sizes[i];
            read_in(requests[i], lengths[j], expected_length, data);
            if (0U != expected_length)
            {
                TEST_ASSERT_EQUAL_HEX8_ARRAY(expected[i], data, expected_length);
            }
            TEST_ASSERT_EQUAL_HEX8(0xA5U, data[expected_length]);
        }
        read_in(requests[i], 0U, 0U, NULL);
        TEST_ASSERT_FALSE(send_out(requests[i], 0U, 0U, NULL));
        usb_control_request_t setup = { .request = requests[i], .device_to_host = true };
        uint32_t actual = UINT32_MAX;
        setup.interface_number = 1U;
        TEST_ASSERT_FALSE(control(&setup, NULL, &actual));
        setup.interface_number = 0U;
        setup.value = 1U;
        TEST_ASSERT_FALSE(control(&setup, NULL, &actual));
        setup.value = 0U;
        setup.length = 1U;
        TEST_ASSERT_FALSE(control(&setup, NULL, &actual));
        TEST_ASSERT_EQUAL_UINT32(UINT32_MAX, actual);
    }
}

void test_fixed_out_requests_reject_bad_direction_value_length_and_interface (void)
{
    uint8_t payload[49] = { 1U };
    uint8_t const requests[] = { FW_BEGIN, FW_FINISH, FW_ABORT, CFG_WRITE, REBOOT };
    uint16_t const lengths[] = { 8U, 0U, 0U, 48U, 0U };
    erase_app(1U, 0U);
    for (uint32_t i = 0U; i < sizeof(requests); i++)
    {
        usb_control_request_t setup = {
            .request = requests[i], .length = lengths[i], .device_to_host = true
        };
        uint32_t actual = UINT32_MAX;
        TEST_ASSERT_FALSE(control(&setup, payload, &actual));
        setup.device_to_host = false;
        setup.interface_number = 1U;
        TEST_ASSERT_FALSE(control(&setup, payload, &actual));
        TEST_ASSERT_FALSE(send_out(requests[i], 2U, lengths[i], payload));
        TEST_ASSERT_FALSE(send_out(requests[i], 0U, (uint16_t)(lengths[i] + 1U), payload));
        if (0U != lengths[i])
        {
            TEST_ASSERT_FALSE(send_out(requests[i], 0U, (uint16_t)(lengths[i] - 1U), payload));
            TEST_ASSERT_FALSE(send_out(requests[i], 0U, lengths[i], NULL));
        }
    }
    expect_status(RECEIVING, false, 0U, 0U, 1U, 0U);
}

typedef struct
{
    uint8_t request;
    bool b_in;
    uint16_t length;
    bool b_receiving_only;
} request_case_t;

static request_case_t const REQUESTS[] = {
    { GET_INFO, true, 40U, false }, { GET_STATUS, true, 16U, false },
    { FW_BEGIN, false, 8U, false }, { FW_DATA, false, 1U, true },
    { FW_FINISH, false, 0U, true }, { FW_ABORT, false, 0U, false },
    { CFG_READ, true, 48U, false }, { CFG_WRITE, false, 48U, false },
    { REBOOT, false, 0U, false }, { 0xFFU, true, 0U, false },
    { 0xFFU, false, 0U, false }
};

static void
check_request (request_case_t const * p_case, bool b_accepted)
{
    uint8_t payload[48] = { 1U };
    usb_control_request_t const setup = {
        .request = p_case->request, .length = p_case->length, .device_to_host = p_case->b_in
    };
    uint32_t actual = UINT32_MAX;
    TEST_ASSERT_EQUAL(b_accepted, control(&setup, payload, &actual));
    TEST_ASSERT_EQUAL_UINT32(b_accepted ? (p_case->b_in ? p_case->length : 0U) : UINT32_MAX, actual);
}

void test_request_acceptance_matrix_for_each_state_and_busy (void)
{
    for (uint8_t state = IDLE; state <= FAILED; state++)
    {
        for (uint32_t i = 0U; i < sizeof(REQUESTS) / sizeof(REQUESTS[0]); i++)
        {
            setUp();
            uint8_t error = 0U;
            uint32_t size = 0U;
            uint32_t received = 0U;
            uint32_t blocks = 0U;
            if (DONE == state)
            {
                transfer_image(1U);
                size = 1U;
                received = 1U;
                blocks = 1U;
            }
            else if ((RECEIVING == state) || (FAILED == state))
            {
                erase_app(1U, 0U);
                size = 1U;
                if (FAILED == state)
                {
                    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
                    (void)poll_once();
                    error = 3U;
                }
            }
            request_case_t const * p_case = &REQUESTS[i];
            bool b_accepted = (p_case->request != 0xFFU)
                           && (!p_case->b_receiving_only || (RECEIVING == state));
            check_request(p_case, b_accepted);
            expect_status(state, b_accepted && !p_case->b_in, error, received, size, blocks);
        }
    }

    setUp();
    erase_app(1U, 0U);
    TEST_ASSERT_TRUE(send_out(FW_ABORT, 0U, 0U, NULL));
    for (uint32_t i = 0U; i < sizeof(REQUESTS) / sizeof(REQUESTS[0]); i++)
    {
        request_case_t const * p_case = &REQUESTS[i];
        check_request(p_case, p_case->b_in && (p_case->request != 0xFFU));
        expect_status(RECEIVING, true, 0U, 0U, 1U, 0U);
    }
    TEST_ASSERT_EQUAL_INT(FW_UPDATE_REBOOT_NONE, poll_once());
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
}

void test_reports_erase_and_program_errors_and_preserves_progress (void)
{
    TEST_ASSERT_TRUE(queue_begin(129U, 0U));
    s_fail_op = s_ops + 2U;
    (void)poll_once();
    expect_status(RECEIVING, true, 0U, 0U, 129U, 0U);
    (void)poll_once();
    expect_status(FAILED, false, 1U, 0U, 129U, 0U);
    expect_info_version(1U, ZERO_VERSION);
    erase_app(129U, 0U);
    uint8_t data[128] = { 0U };
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 128U, data));
    (void)poll_once();
    s_fail_op = s_ops + 1U;
    TEST_ASSERT_TRUE(send_out(FW_DATA, 1U, 1U, data));
    (void)poll_once();
    expect_status(FAILED, false, 2U, 128U, 129U, 1U);
    TEST_ASSERT_FALSE(send_out(FW_FINISH, 0U, 0U, NULL));
    TEST_ASSERT_EQUAL_UINT32(0U, s_verify_calls);
}

void test_finish_checks_length_then_crc_then_image_and_handles_read_ecc (void)
{
    erase_app(1U, 0U);
    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
    uint32_t ops = s_ops;
    (void)poll_once();
    expect_status(FAILED, false, 3U, 0U, 1U, 0U);
    TEST_ASSERT_EQUAL_UINT32(ops, s_ops);

    uint8_t byte = 0U;
    erase_app(1U, 0U);
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 1U, &byte));
    (void)poll_once();
    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
    (void)poll_once();
    expect_status(FAILED, false, 4U, 1U, 1U, 1U);
    TEST_ASSERT_EQUAL_UINT32(0U, s_verify_calls);

    erase_app(1U, 0xD202EF8DU); /* CRC-32 单个 0 字节。 */
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 1U, &byte));
    (void)poll_once();
    s_ecc[0] = true;
    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
    (void)poll_once();
    expect_status(FAILED, false, 5U, 1U, 1U, 1U);
    TEST_ASSERT_EQUAL_UINT32(0U, s_verify_calls);

    erase_app(1U, 0xD202EF8DU);
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 1U, &byte));
    (void)poll_once();
    s_b_verify_ok = false;
    TEST_ASSERT_TRUE(send_out(FW_FINISH, 0U, 0U, NULL));
    (void)poll_once();
    expect_status(FAILED, false, 5U, 1U, 1U, 1U);
    expect_info_version(1U, ZERO_VERSION);
    TEST_ASSERT_EQUAL_UINT32(1U, s_verify_calls);
}

void test_config_write_keeps_state_and_publishes_only_verified_config (void)
{
    uint8_t data[48];
    uint8_t out[48];
    erase_app(1U, 0U);
    memcpy(data, CONFIG, sizeof(data));
    data[1] = 1U;
    TEST_ASSERT_TRUE(send_out(CFG_WRITE, 0U, sizeof(data), data));
    uint32_t ops = s_ops;
    (void)poll_once();
    expect_status(RECEIVING, false, 7U, 0U, 1U, 0U);
    TEST_ASSERT_EQUAL_UINT32(ops, s_ops);

    data[1] = 0U;
    TEST_ASSERT_TRUE(send_out(CFG_WRITE, 0U, sizeof(data), data));
    memset(data, 0xFF, sizeof(data));
    (void)poll_once();
    expect_status(RECEIVING, true, 7U, 0U, 1U, 0U);
    read_in(CFG_READ, sizeof(out), sizeof(out), out);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(EMPTY_CONFIG, out, sizeof(out));
    (void)poll_once();
    expect_status(RECEIVING, false, 0U, 0U, 1U, 0U);
    read_in(CFG_READ, sizeof(out), sizeof(out), out);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(CONFIG, out, sizeof(out));
    expect_info_version(5U, ZERO_VERSION);

    TEST_ASSERT_TRUE(send_out(CFG_WRITE, 0U, sizeof(out), out));
    (void)poll_once();
    s_fail_op = s_ops + 1U;
    (void)poll_once();
    expect_status(RECEIVING, false, 6U, 0U, 1U, 0U);
    read_in(CFG_READ, sizeof(out), sizeof(out), out);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(CONFIG, out, sizeof(out));

    TEST_ASSERT_TRUE(send_out(CFG_WRITE, 0U, sizeof(out), out));
    s_fail_op = s_ops + 3U;
    (void)poll_once();
    expect_status(RECEIVING, false, 6U, 0U, 1U, 0U);

    fw_update_params_t params = PARAMS;
    params.b_development_key = false;
    params.b_app_valid = false;
    fw_update_init(&params);
    read_in(CFG_READ, sizeof(out), sizeof(out), out);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(CONFIG, out, sizeof(out));
    expect_info_version(4U, ZERO_VERSION);
}

void test_disconnect_in_receiving_cancels_unclaimed_data_and_preserves_app_flash (void)
{
    erase_app(129U, 0U);
    uint8_t data[128] = { 0U };
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 128U, data));
    (void)poll_once();
    TEST_ASSERT_TRUE(send_out(FW_DATA, 1U, 1U, data));
    disconnect();
    expect_status(RECEIVING, true, 0U, 128U, 129U, 1U);
    TEST_ASSERT_FALSE(queue_begin(1U, 0U));
    (void)poll_once();
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(data, s_flash, sizeof(data));
    TEST_ASSERT_EQUAL_HEX8(0xFFU, s_flash[128]);
    TEST_ASSERT_EQUAL_UINT32(1U, s_program_calls);
    expect_info_version(1U, ZERO_VERSION);
    erase_app(1U, 0U);
    disconnect();
    (void)poll_once();
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
}

static void
interrupt_erase (void)
{
    s_hook_calls++;
    s_flash_hook = NULL;
    expect_status(RECEIVING, true, 8U, 0U, 10U, 0U);
    expect_info_version(1U, ZERO_VERSION);
    disconnect();
    TEST_ASSERT_FALSE(send_out(REBOOT, 1U, 0U, NULL));
}

void test_disconnect_during_erase_waits_for_active_begin_and_cancels_unclaimed_begin (void)
{
    TEST_ASSERT_TRUE(queue_begin(1U, 0U));
    disconnect();
    (void)poll_once();
    TEST_ASSERT_EQUAL_UINT32(0U, s_erase_calls);
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
    expect_info_version(3U, &INITIAL_INFO[12]);

    TEST_ASSERT_TRUE(queue_begin(10U, 0U));
    (void)poll_once();
    s_flash_hook = interrupt_erase;
    (void)poll_once();
    TEST_ASSERT_EQUAL_UINT32(1U, s_hook_calls);
    for (uint32_t i = 2U; i < APP_PAGES; i++)
    {
        expect_status(RECEIVING, true, 8U, 0U, 10U, 0U);
        (void)poll_once();
        TEST_ASSERT_EQUAL_UINT32(i + 1U, s_erase_calls);
    }
    expect_status(RECEIVING, true, 0U, 0U, 10U, 0U);
    TEST_ASSERT_FALSE(send_out(FW_ABORT, 0U, 0U, NULL));
    (void)poll_once();
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
    TEST_ASSERT_EQUAL_UINT32(APP_PAGES, s_erase_calls);
}

static void
interrupt_program (void)
{
    s_hook_calls++;
    s_flash_hook = NULL;
    expect_status(RECEIVING, true, 0U, 0U, 1U, 0U);
    disconnect();
}

void test_disconnect_during_program_waits_for_the_block_then_aborts (void)
{
    erase_app(1U, 0U);
    uint8_t data = 0x34U;
    TEST_ASSERT_TRUE(send_out(FW_DATA, 0U, 1U, &data));
    s_flash_hook = interrupt_program;
    (void)poll_once();
    TEST_ASSERT_EQUAL_UINT32(1U, s_hook_calls);
    TEST_ASSERT_EQUAL_HEX8(data, s_flash[0]);
    expect_status(RECEIVING, true, 0U, 1U, 1U, 1U);
    (void)poll_once();
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
}

void test_disconnect_after_config_erase_keeps_write_active_until_verified (void)
{
    uint8_t data[48];
    memcpy(data, CONFIG, sizeof(data));
    TEST_ASSERT_TRUE(send_out(CFG_WRITE, 0U, sizeof(data), data));
    (void)poll_once();
    TEST_ASSERT_EQUAL_UINT32(1U, s_erase_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, s_program_calls);
    disconnect();
    read_in(CFG_READ, sizeof(data), sizeof(data), data);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(EMPTY_CONFIG, data, sizeof(data));
    (void)poll_once();
    TEST_ASSERT_EQUAL_UINT32(1U, s_program_calls);
    expect_status(IDLE, true, 0U, 0U, 0U, 0U);
    read_in(CFG_READ, sizeof(data), sizeof(data), data);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(CONFIG, data, sizeof(data));
    (void)poll_once();
    expect_status(IDLE, false, 8U, 0U, 0U, 0U);
    expect_info_version(7U, &INITIAL_INFO[12]);
}
