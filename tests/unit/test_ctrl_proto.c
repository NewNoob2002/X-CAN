#include "unity.h"

#include "ctrl_proto.h"

TEST_SOURCE_FILE("byte_order.c")

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static ctrl_proto_info_t const SAMPLE_INFO = {
    .fw_major     = 0U,
    .fw_minor     = 2U,
    .fw_patch     = 1U,
    .hw_revision  = 3U,
    .capabilities = CTRL_PROTO_CAP_ENTER_BOOT | CTRL_PROTO_CAP_INJECT | 0xFFFF0000U,
    .device_id    = {
        0x11U, 0x22U, 0x33U, 0x44U,
        0x55U, 0x66U, 0x77U, 0x88U,
        0x99U, 0xAAU, 0xBBU, 0xCCU
    }
};

static ctrl_proto_status_t const SAMPLE_STATUS = {
    .uptime_ms        = 0x12345678U,
    .b_termination_on = true,
    .b_clock_fault    = true,
    .can_state        = CTRL_PROTO_CAN_STATE_ERROR_PASSIVE,
    .can_rx_dropped   = 0x00000102U,
    .usb_rx_rejected  = 0x00000304U,
    .log_dropped      = 0x00000506U
};

/* 按 docs/protocol/control.md 手工编写的 24 字节 GET_INFO 期望载荷。 */
static uint8_t const EXPECTED_INFO[24] = {
    0x01U, 0x00U,             /* protocol_version = 1 */
    0x00U, 0x00U,             /* reserved0 = 0 */
    0x00U, 0x02U, 0x01U, 0x03U, /* fw 0.2.1, hw_rev 3 */
    0x00U, 0x00U, 0x00U, 0x00U, /* capabilities（保留位全部清零） */
    0x11U, 0x22U, 0x33U, 0x44U,
    0x55U, 0x66U, 0x77U, 0x88U,
    0x99U, 0xAAU, 0xBBU, 0xCCU
};

/* 按 docs/protocol/control.md 手工编写的 20 字节 GET_STATUS 期望载荷。 */
static uint8_t const EXPECTED_STATUS[20] = {
    0x78U, 0x56U, 0x34U, 0x12U, /* uptime_ms = 0x12345678 */
    0x01U,                      /* termination_on = 1 */
    0x01U,                      /* clock_fault = 1 */
    0x02U,                      /* can_state = ERROR_PASSIVE */
    0x00U,                      /* reserved0 = 0 */
    0x02U, 0x01U, 0x00U, 0x00U, /* can_rx_dropped = 0x0102 */
    0x04U, 0x03U, 0x00U, 0x00U, /* usb_rx_rejected = 0x0304 */
    0x06U, 0x05U, 0x00U, 0x00U  /* log_dropped = 0x0506 */
};

void setUp (void)
{
}

void tearDown (void)
{
}

static usb_control_request_t
make_ctrl_req (uint8_t request, uint16_t value, uint16_t length, bool d2h)
{
    usb_control_request_t req = {
        .interface_number = (uint8_t)USB_INTERFACE_CONTROL,
        .request          = request,
        .value            = value,
        .length           = length,
        .device_to_host   = d2h
    };
    return req;
}

void test_get_info_exact_wire_bytes_and_capability_masking (void)
{
    uint8_t buf[32];
    uint32_t out_len = 0U;
    usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, 24U, true);

    memset(buf, 0xA5U, sizeof(buf));
    /* GET_INFO 允许 p_status 为 NULL。 */
    TEST_ASSERT_TRUE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, NULL));
    TEST_ASSERT_EQUAL_UINT32(24U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(EXPECTED_INFO, buf, sizeof(EXPECTED_INFO));
    TEST_ASSERT_EQUAL_HEX8(0xA5U, buf[24]);

    /* wLength 大于载荷长度时按实际载荷长度返回短包。 */
    memset(buf, 0x5AU, sizeof(buf));
    req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, 64U, true);
    TEST_ASSERT_TRUE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, NULL));
    TEST_ASSERT_EQUAL_UINT32(24U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(EXPECTED_INFO, buf, sizeof(EXPECTED_INFO));
    TEST_ASSERT_EQUAL_HEX8(0x5AU, buf[24]);
}

void test_get_status_exact_wire_bytes (void)
{
    uint8_t buf[32];
    uint32_t out_len = 0U;
    usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, 20U, true);

    memset(buf, 0xA5U, sizeof(buf));
    /* GET_STATUS 允许 p_info 为 NULL。 */
    TEST_ASSERT_TRUE(ctrl_proto_on_control(&req, buf, &out_len, NULL, &SAMPLE_STATUS));
    TEST_ASSERT_EQUAL_UINT32(20U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(EXPECTED_STATUS, buf, sizeof(EXPECTED_STATUS));
    TEST_ASSERT_EQUAL_HEX8(0xA5U, buf[20]);

    /* 验证布尔为 false 且状态为 STOPPED 时的逐字节编码。 */
    {
        ctrl_proto_status_t idle_status = {
            .uptime_ms        = 0x00000001U,
            .b_termination_on = false,
            .b_clock_fault    = false,
            .can_state        = CTRL_PROTO_CAN_STATE_STOPPED,
            .can_rx_dropped   = 0U,
            .usb_rx_rejected  = 0U,
            .log_dropped      = 0U
        };
        uint8_t const expected_idle[20] = {
            0x01U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x04U, 0x00U,
            0x00U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x00U, 0x00U
        };

        req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, 128U, true);
        TEST_ASSERT_TRUE(ctrl_proto_on_control(&req, buf, &out_len, NULL, &idle_status));
        TEST_ASSERT_EQUAL_UINT32(20U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_idle, buf, sizeof(expected_idle));
    }
}

void test_in_truncation_returns_exact_prefix_without_overrun (void)
{
    uint16_t const info_lens[]   = { 0U, 1U, 2U, 4U, 8U, 12U, 23U, 24U };
    uint16_t const status_lens[] = { 0U, 1U, 4U, 7U, 12U, 19U, 20U };
    size_t i = 0U;

    for (i = 0U; i < (sizeof(info_lens) / sizeof(info_lens[0])); i++)
    {
        uint8_t buf[32];
        uint32_t out_len = 0xFFFFFFFFU;
        uint16_t w_len   = info_lens[i];
        usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, w_len, true);

        memset(buf, 0xCCU, sizeof(buf));
        TEST_ASSERT_TRUE(ctrl_proto_on_control(&req,
                                               (0U == w_len) ? NULL : buf,
                                               &out_len,
                                               &SAMPLE_INFO,
                                               NULL));
        TEST_ASSERT_EQUAL_UINT32((uint32_t)w_len, out_len);

        if (w_len > 0U)
        {
            TEST_ASSERT_EQUAL_HEX8_ARRAY(EXPECTED_INFO, buf, w_len);
            TEST_ASSERT_EQUAL_HEX8(0xCCU, buf[w_len]);
        }
    }

    for (i = 0U; i < (sizeof(status_lens) / sizeof(status_lens[0])); i++)
    {
        uint8_t buf[32];
        uint32_t out_len = 0xFFFFFFFFU;
        uint16_t w_len   = status_lens[i];
        usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, w_len, true);

        memset(buf, 0xDDU, sizeof(buf));
        TEST_ASSERT_TRUE(ctrl_proto_on_control(&req,
                                               (0U == w_len) ? NULL : buf,
                                               &out_len,
                                               NULL,
                                               &SAMPLE_STATUS));
        TEST_ASSERT_EQUAL_UINT32((uint32_t)w_len, out_len);

        if (w_len > 0U)
        {
            TEST_ASSERT_EQUAL_HEX8_ARRAY(EXPECTED_STATUS, buf, w_len);
            TEST_ASSERT_EQUAL_HEX8(0xDDU, buf[w_len]);
        }
    }
}

void test_reserved_unknown_and_malformed_requests_stall (void)
{
    uint8_t buf[32] = { 0U };
    uint32_t out_len = 0U;
    uint8_t const reserved_or_unknown[] = {
        0x00U,
        0x03U,
        CTRL_PROTO_REQ_ENTER_BOOT,
        CTRL_PROTO_REQ_INJECT_BASE,
        0x21U,
        0x2FU,
        0xFFU
    };
    size_t i = 0U;

    for (i = 0U; i < (sizeof(reserved_or_unknown) / sizeof(reserved_or_unknown[0])); i++)
    {
        usb_control_request_t req_in  = make_ctrl_req(reserved_or_unknown[i], 0U, 16U, true);
        usb_control_request_t req_out = make_ctrl_req(reserved_or_unknown[i], 0U, 16U, false);

        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req_in, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req_out, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
    }

    /* 方向错误（OUT）。 */
    {
        usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, 24U, false);
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
        req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, 20U, false);
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
    }

    /* wValue 非零。 */
    {
        usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 1U, 24U, true);
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
        req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 1U, 20U, true);
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
    }

    /* 接口号非 1。 */
    {
        usb_control_request_t req = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, 24U, true);
        req.interface_number = (uint8_t)USB_INTERFACE_CAN;
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));

        req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, 20U, true);
        req.interface_number = 2U;
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&req, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
    }

    /* 空指针保护。 */
    {
        usb_control_request_t info_req   = make_ctrl_req(CTRL_PROTO_REQ_GET_INFO, 0U, 24U, true);
        usb_control_request_t status_req = make_ctrl_req(CTRL_PROTO_REQ_GET_STATUS, 0U, 20U, true);

        TEST_ASSERT_FALSE(ctrl_proto_on_control(NULL, buf, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&info_req, buf, NULL, &SAMPLE_INFO, &SAMPLE_STATUS));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&info_req, NULL, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&info_req, buf, &out_len, NULL, &SAMPLE_STATUS));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&status_req, buf, &out_len, &SAMPLE_INFO, NULL));
        TEST_ASSERT_FALSE(ctrl_proto_on_control(&status_req, NULL, &out_len, &SAMPLE_INFO, &SAMPLE_STATUS));
    }
}

/*** end of file ***/
