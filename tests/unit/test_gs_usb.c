#include "unity.h"

#include "gs_usb.h"
#include "mock_can_if.h"

TEST_SOURCE_FILE("byte_order.c")

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* 测试用常量：与 Linux drivers/net/can/usb/gs_usb.c 一致。 */
#define BREQ_HOST_FORMAT    0U
#define BREQ_BITTIMING      1U
#define BREQ_MODE           2U
#define BREQ_BERR           3U
#define BREQ_BT_CONST       4U
#define BREQ_DEVICE_CONFIG  5U
#define BREQ_TIMESTAMP      6U
#define BREQ_IDENTIFY       7U
#define BREQ_GET_USER_ID    8U
#define BREQ_SET_USER_ID    9U
#define BREQ_DATA_BITTIMING 10U
#define BREQ_BT_CONST_EXT   11U
#define BREQ_SET_TERM       12U
#define BREQ_GET_TERM       13U
#define BREQ_GET_STATE      14U

static can_capabilities_t const FULL_CAPS = {
    .available = true,
    .modes     = CAN_MODE_LISTEN_ONLY | CAN_MODE_LOOPBACK
                 | CAN_MODE_ONE_SHOT | CAN_MODE_FD,
    .clock_hz  = 80000000U, /* 0x04C4B400 */
    .nominal   = {
        .tseg1_min = 1U,
        .tseg1_max = 256U,
        .tseg2_min = 1U,
        .tseg2_max = 128U,
        .sjw_max   = 128U,
        .brp_min   = 1U,
        .brp_max   = 512U,
        .brp_step  = 1U
    },
    .data      = {
        .tseg1_min = 1U,
        .tseg1_max = 32U,
        .tseg2_min = 1U,
        .tseg2_max = 16U,
        .sjw_max   = 16U,
        .brp_min   = 1U,
        .brp_max   = 32U,
        .brp_step  = 1U
    }
};

/* 500 kbit/s @ 80 MHz：prop=6, phase1=7 (tseg1=13), phase2=2, sjw=1, brp=10。 */
static uint8_t const VALID_NOMINAL_BT[20] = {
    0x06U, 0x00U, 0x00U, 0x00U,
    0x07U, 0x00U, 0x00U, 0x00U,
    0x02U, 0x00U, 0x00U, 0x00U,
    0x01U, 0x00U, 0x00U, 0x00U,
    0x0AU, 0x00U, 0x00U, 0x00U
};

/* 2 Mbit/s @ 80 MHz：prop=5, phase1=8 (tseg1=13), phase2=6, sjw=4, brp=2。 */
static uint8_t const VALID_DATA_BT[20] = {
    0x05U, 0x00U, 0x00U, 0x00U,
    0x08U, 0x00U, 0x00U, 0x00U,
    0x06U, 0x00U, 0x00U, 0x00U,
    0x04U, 0x00U, 0x00U, 0x00U,
    0x02U, 0x00U, 0x00U, 0x00U
};

static can_config_t const EXPECTED_CLASSIC_CFG = {
    .modes   = 0U,
    .nominal = {
        .prop_seg   = 6U,
        .phase_seg1 = 7U,
        .phase_seg2 = 2U,
        .sjw        = 1U,
        .brp        = 10U
    },
    .data    = { 0U, 0U, 0U, 0U, 0U }
};

static can_config_t const EXPECTED_FD_CFG = {
    .modes   = CAN_MODE_FD,
    .nominal = {
        .prop_seg   = 6U,
        .phase_seg1 = 7U,
        .phase_seg2 = 2U,
        .sjw        = 1U,
        .brp        = 10U
    },
    .data    = {
        .prop_seg   = 5U,
        .phase_seg1 = 8U,
        .phase_seg2 = 6U,
        .sjw        = 4U,
        .brp        = 2U
    }
};

/* 中断打断测试用的文件内静态状态。 */
static gs_usb_t *          gp_preempt_gs = NULL;
static uint32_t            g_preempt_copy_calls = 0U;
static bool                g_preempt_with_stop = false;
static uint32_t            g_can_start_calls = 0U;
static can_config_t        g_last_started_cfg;
static uint32_t            g_can_send_calls = 0U;
static uint32_t            g_can_send_fail_left = 0U;
static can_frame_t         g_last_sent_frame;
static uint32_t            g_last_sent_tag = 0U;
static can_status_t        g_mock_status;
static uint32_t            g_get_status_calls = 0U;

void setUp (void)
{
    gp_preempt_gs        = NULL;
    g_preempt_copy_calls = 0U;
    g_preempt_with_stop  = false;
    g_can_start_calls    = 0U;
    memset(&g_last_started_cfg, 0, sizeof(g_last_started_cfg));
    g_can_send_calls     = 0U;
    g_can_send_fail_left = 0U;
    memset(&g_last_sent_frame, 0, sizeof(g_last_sent_frame));
    g_last_sent_tag      = 0U;
    memset(&g_mock_status, 0, sizeof(g_mock_status));
    g_get_status_calls   = 0U;
}

void tearDown (void)
{
}

static usb_control_request_t
make_ctrl_req (uint8_t request, uint16_t value, uint16_t length, bool d2h)
{
    usb_control_request_t req = {
        .interface_number = (uint8_t)USB_INTERFACE_CAN,
        .request          = request,
        .value            = value,
        .length           = length,
        .device_to_host   = d2h
    };
    return req;
}

static void
start_channel_classic (gs_usb_t * p_gs, bool b_hw_ts)
{
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t bt_buf[20];
    uint8_t mode_buf[8] = {
        0x01U, 0x00U, 0x00U, 0x00U,
        b_hw_ts ? 0x10U : 0x00U, 0x00U, 0x00U, 0x00U
    };

    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(p_gs, &bt_req, bt_buf, NULL));

    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(p_gs, &mode_req, mode_buf, NULL));

    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, true);
    gs_usb_process_control(p_gs);
}

static void
start_channel_fd (gs_usb_t * p_gs, bool b_hw_ts)
{
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t dbt_req  = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t bt_buf[20];
    uint8_t dbt_buf[20];
    uint8_t mode_buf[8] = {
        0x01U, 0x00U, 0x00U, 0x00U,
        b_hw_ts ? 0x10U : 0x00U, 0x01U, 0x00U, 0x00U
    };

    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));
    memcpy(dbt_buf, VALID_DATA_BT, sizeof(dbt_buf));

    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(p_gs, &bt_req, bt_buf, NULL));

    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(p_gs, &dbt_req, dbt_buf, NULL));

    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(p_gs, &mode_req, mode_buf, NULL));

    can_start_ExpectAndReturn(&EXPECTED_FD_CFG, true);
    gs_usb_process_control(p_gs);
}

static bool
stub_can_start_capture (can_config_t const * p_config, int num_calls)
{
    (void)num_calls;
    g_can_start_calls++;
    g_last_started_cfg = *p_config;
    return true;
}

static bool
stub_can_start_preempt_with_reset (can_config_t const * p_config, int num_calls)
{
    (void)num_calls;
    g_can_start_calls++;
    g_last_started_cfg = *p_config;

    /* 模拟在 can_start() 执行期间 USB 中断发来 MODE_RESET。 */
    if ((1U == g_can_start_calls) && (NULL != gp_preempt_gs))
    {
        usb_control_request_t reset_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
        uint8_t reset_payload[8] = { 0U, 0U, 0U, 0U, 0U, 0U, 0U, 0U };

        TEST_ASSERT_TRUE(gs_usb_on_control(gp_preempt_gs,
                                           &reset_req,
                                           reset_payload,
                                           NULL));
    }

    return true;
}

static void
copy_hook_preempt_mid_copy (gs_usb_pending_request_t * p_dst,
                            gs_usb_pending_request_t const * p_src)
{
    g_preempt_copy_calls++;

    if (1U == g_preempt_copy_calls)
    {
        /* 先拷贝旧请求前半段，制造撕裂快照的一半。 */
        p_dst->b_start        = p_src->b_start;
        p_dst->config.nominal = p_src->config.nominal;

        /* 拷贝中途被 USB 中断打断，覆写 pending_req 并递增 pending_seq。 */
        if (g_preempt_with_stop)
        {
            gs_usb_on_ready(gp_preempt_gs, false);
        }
        else
        {
            usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
            usb_control_request_t dbt_req  = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, false);
            usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
            /* 新标称时序：prop=2, phase1=5, phase2=3, sjw=2, brp=4。 */
            uint8_t new_bt[20] = {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x05U, 0x00U, 0x00U, 0x00U,
                0x03U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x04U, 0x00U, 0x00U, 0x00U
            };
            uint8_t new_dbt[20];
            uint8_t new_mode[8] = {
                0x01U, 0x00U, 0x00U, 0x00U,
                0x11U, 0x01U, 0x00U, 0x00U /* LISTEN_ONLY | HW_TIMESTAMP | FD */
            };

            memcpy(new_dbt, VALID_DATA_BT, sizeof(new_dbt));
            TEST_ASSERT_TRUE(gs_usb_on_control(gp_preempt_gs, &bt_req, new_bt, NULL));
            TEST_ASSERT_TRUE(gs_usb_on_control(gp_preempt_gs, &dbt_req, new_dbt, NULL));
            TEST_ASSERT_TRUE(gs_usb_on_control(gp_preempt_gs, &mode_req, new_mode, NULL));
        }

        /* 再拷贝新请求后半段，使本次 p_dst 成为新旧混合的撕裂数据。 */
        p_dst->b_fd        = p_src->b_fd;
        p_dst->config.data = p_src->config.data;
    }
    else
    {
        *p_dst = *p_src;
    }
}

static bool
stub_can_send_backpressure (can_frame_t const * p_frame, uint32_t tag, int num_calls)
{
    (void)num_calls;
    g_can_send_calls++;
    g_last_sent_frame = *p_frame;
    g_last_sent_tag   = tag;

    if (g_can_send_fail_left > 0U)
    {
        g_can_send_fail_left--;
        return false;
    }

    return true;
}

static void
stub_can_get_status (can_status_t * p_status, int num_calls)
{
    (void)num_calls;
    TEST_ASSERT_NOT_NULL(p_status);
    g_get_status_calls++;
    *p_status = g_mock_status;
}

void test_host_format_accepts_le_magic_and_rejects_invalid_cases (void)
{
    gs_usb_t gs;
    uint8_t le_magic[4]  = { 0xEFU, 0xBEU, 0x00U, 0x00U };
    uint8_t be_magic[4]  = { 0x00U, 0x00U, 0xBEU, 0xEFU };
    uint8_t bad_magic[4] = { 0xEEU, 0xBEU, 0x00U, 0x00U };
    uint32_t out_len     = 0U;
    usb_control_request_t req;

    gs_usb_init(&gs);

    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 4U, false);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, le_magic, NULL));

    /* 非 0x0000beef 拒绝。 */
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, be_magic, NULL));
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, bad_magic, NULL));

    /* 方向错误（IN）、长度错误（0/3/5）、接口号错误、空指针。 */
    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 4U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, le_magic, &out_len));

    /* wValue 不参与校验。 */
    req = make_ctrl_req(BREQ_HOST_FORMAT, 0U, 4U, false);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, le_magic, NULL));

    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 3U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, le_magic, NULL));

    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 5U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, le_magic, NULL));

    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 4U, false);
    req.interface_number = (uint8_t)USB_INTERFACE_CONTROL;
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, le_magic, NULL));

    req = make_ctrl_req(BREQ_HOST_FORMAT, 1U, 4U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(NULL, &req, le_magic, NULL));
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, NULL, le_magic, NULL));
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, NULL, NULL));
}

void test_device_config_exact_wire_bytes_and_invalid_cases (void)
{
    gs_usb_t gs;
    uint8_t buf[16];
    uint32_t out_len = 0U;
    /* struct gs_device_config: reserved[3]=0, icount=0, sw_version=2, hw_version=1 */
    uint8_t const expected[12] = {
        0x00U, 0x00U, 0x00U, 0x00U,
        0x02U, 0x00U, 0x00U, 0x00U,
        0x01U, 0x00U, 0x00U, 0x00U
    };
    usb_control_request_t req;

    gs_usb_init(&gs);
    memset(buf, 0xAAU, sizeof(buf));

    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 1U, 12U, true);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
    TEST_ASSERT_EQUAL_UINT32(12U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, buf, sizeof(expected));
    TEST_ASSERT_EQUAL_HEX8(0xAAU, buf[12]);

    /* Python gs_usb 库传 wValue=0。 */
    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 0U, 12U, true);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, buf, sizeof(expected));

    /* 方向错、长度错、空指针。 */
    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 1U, 12U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));

    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 1U, 11U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));

    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 1U, 13U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));

    req = make_ctrl_req(BREQ_DEVICE_CONFIG, 1U, 12U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, NULL, &out_len));
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, NULL));
}

void test_bt_const_and_ext_exact_wire_bytes_and_feature_bits (void)
{
    gs_usb_t gs;
    uint8_t buf[80];
    uint32_t out_len = 0U;
    /*
     * FULL_CAPS 映射出的 feature：
     * LISTEN_ONLY(0) | LOOP_BACK(1) | ONE_SHOT(3) | HW_TIMESTAMP(4) |
     * FD(8) | BT_CONST_EXT(10) | GET_STATE(13) = 0x0000251B。
     * fclk_can = 80000000 = 0x04C4B400。
     */
    uint8_t const expected_bt_const[40] = {
        0x1BU, 0x25U, 0x00U, 0x00U, /* feature */
        0x00U, 0xB4U, 0xC4U, 0x04U, /* fclk_can = 80000000 */
        0x01U, 0x00U, 0x00U, 0x00U, /* tseg1_min = 1 */
        0x00U, 0x01U, 0x00U, 0x00U, /* tseg1_max = 256 */
        0x01U, 0x00U, 0x00U, 0x00U, /* tseg2_min = 1 */
        0x80U, 0x00U, 0x00U, 0x00U, /* tseg2_max = 128 */
        0x80U, 0x00U, 0x00U, 0x00U, /* sjw_max   = 128 */
        0x01U, 0x00U, 0x00U, 0x00U, /* brp_min   = 1 */
        0x00U, 0x02U, 0x00U, 0x00U, /* brp_max   = 512 */
        0x01U, 0x00U, 0x00U, 0x00U  /* brp_inc   = 1 */
    };
    uint8_t const expected_bt_const_ext[72] = {
        0x1BU, 0x25U, 0x00U, 0x00U, /* feature */
        0x00U, 0xB4U, 0xC4U, 0x04U, /* fclk_can */
        0x01U, 0x00U, 0x00U, 0x00U, /* tseg1_min */
        0x00U, 0x01U, 0x00U, 0x00U, /* tseg1_max */
        0x01U, 0x00U, 0x00U, 0x00U, /* tseg2_min */
        0x80U, 0x00U, 0x00U, 0x00U, /* tseg2_max */
        0x80U, 0x00U, 0x00U, 0x00U, /* sjw_max */
        0x01U, 0x00U, 0x00U, 0x00U, /* brp_min */
        0x00U, 0x02U, 0x00U, 0x00U, /* brp_max */
        0x01U, 0x00U, 0x00U, 0x00U, /* brp_inc */
        0x01U, 0x00U, 0x00U, 0x00U, /* dtseg1_min = 1 */
        0x20U, 0x00U, 0x00U, 0x00U, /* dtseg1_max = 32 */
        0x01U, 0x00U, 0x00U, 0x00U, /* dtseg2_min = 1 */
        0x10U, 0x00U, 0x00U, 0x00U, /* dtseg2_max = 16 */
        0x10U, 0x00U, 0x00U, 0x00U, /* dsjw_max   = 16 */
        0x01U, 0x00U, 0x00U, 0x00U, /* dbrp_min   = 1 */
        0x20U, 0x00U, 0x00U, 0x00U, /* dbrp_max   = 32 */
        0x01U, 0x00U, 0x00U, 0x00U  /* dbrp_inc   = 1 */
    };
    usb_control_request_t req;

    gs_usb_init(&gs);

    req = make_ctrl_req(BREQ_BT_CONST, 0U, 40U, true);
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
    TEST_ASSERT_EQUAL_UINT32(40U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_bt_const, buf, sizeof(expected_bt_const));

    req = make_ctrl_req(BREQ_BT_CONST_EXT, 0U, 72U, true);
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
    TEST_ASSERT_EQUAL_UINT32(72U, out_len);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_bt_const_ext,
                                 buf,
                                 sizeof(expected_bt_const_ext));

    /* 逐位检查能力映射，确保每个可选位仅在对应 CAN_MODE 存在时置位，禁止位恒为 0。 */
    {
        struct
        {
            uint32_t modes;
            uint8_t  expected_feat[4];
        } const cases[] = {
            { 0U,                   { 0x10U, 0x20U, 0x00U, 0x00U } }, /* HW_TS | GET_STATE */
            { CAN_MODE_LISTEN_ONLY, { 0x11U, 0x20U, 0x00U, 0x00U } },
            { CAN_MODE_LOOPBACK,    { 0x12U, 0x20U, 0x00U, 0x00U } },
            { CAN_MODE_ONE_SHOT,    { 0x18U, 0x20U, 0x00U, 0x00U } },
            { CAN_MODE_FD,          { 0x10U, 0x25U, 0x00U, 0x00U } }, /* +FD +BT_CONST_EXT */
            { CAN_MODE_BUS_ERRORS,  { 0x10U, 0x30U, 0x00U, 0x00U } }  /* +BERR_REPORTING(bit12) */
        };
        size_t i = 0U;

        for (i = 0U; i < (sizeof(cases) / sizeof(cases[0])); i++)
        {
            can_capabilities_t caps = FULL_CAPS;
            caps.modes = cases[i].modes;

            req = make_ctrl_req(BREQ_BT_CONST, 0U, 40U, true);
            can_capabilities_ExpectAndReturn(&caps);
            TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
            TEST_ASSERT_EQUAL_HEX8_ARRAY(cases[i].expected_feat, buf, 4U);
        }

        /* 无 FD 能力时，BT_CONST_EXT 与 DATA_BITTIMING 均 STALL。 */
        can_capabilities_t no_fd_caps = FULL_CAPS;
        no_fd_caps.modes = CAN_MODE_LISTEN_ONLY;

        req = make_ctrl_req(BREQ_BT_CONST_EXT, 0U, 72U, true);
        can_capabilities_ExpectAndReturn(&no_fd_caps);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));

        uint8_t dbt[20];
        memcpy(dbt, VALID_DATA_BT, sizeof(dbt));
        req = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, false);
        can_capabilities_ExpectAndReturn(&no_fd_caps);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, dbt, NULL));
    }

    /* BT_CONST 与 BT_CONST_EXT 的方向错、通道错、长度错。 */
    req = make_ctrl_req(BREQ_BT_CONST, 0U, 40U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    req = make_ctrl_req(BREQ_BT_CONST, 1U, 40U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    req = make_ctrl_req(BREQ_BT_CONST, 0U, 36U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));

    req = make_ctrl_req(BREQ_BT_CONST_EXT, 0U, 72U, false);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    req = make_ctrl_req(BREQ_BT_CONST_EXT, 1U, 72U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    req = make_ctrl_req(BREQ_BT_CONST_EXT, 0U, 40U, true);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
}

void test_unknown_and_unsupported_requests_stall (void)
{
    gs_usb_t gs;
    uint8_t buf[32] = { 0U };
    uint32_t out_len = 0U;
    uint8_t const unsupported[] = {
        BREQ_BERR,
        BREQ_IDENTIFY,
        BREQ_GET_USER_ID,
        BREQ_SET_USER_ID,
        BREQ_SET_TERM,
        BREQ_GET_TERM,
        15U,
        0xFFU
    };
    size_t i = 0U;

    gs_usb_init(&gs);

    for (i = 0U; i < (sizeof(unsupported) / sizeof(unsupported[0])); i++)
    {
        usb_control_request_t req_in  = make_ctrl_req(unsupported[i], 0U, 4U, true);
        usb_control_request_t req_out = make_ctrl_req(unsupported[i], 0U, 4U, false);

        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req_in, buf, &out_len));
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req_out, buf, NULL));
    }
}

void test_timestamp_and_get_state_exact_wire_bytes_and_invalid_cases (void)
{
    gs_usb_t gs;
    uint8_t buf[16];
    uint32_t out_len = 0U;
    usb_control_request_t req;

    gs_usb_init(&gs);

    /* TIMESTAMP 正常与错误参数。 */
    {
        uint8_t const expected_ts[4] = { 0x78U, 0x56U, 0x34U, 0x12U };

        req = make_ctrl_req(BREQ_TIMESTAMP, 0U, 4U, true);
        can_timestamp_us_ExpectAndReturn(0x12345678U);
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
        TEST_ASSERT_EQUAL_UINT32(4U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_ts, buf, sizeof(expected_ts));

        req = make_ctrl_req(BREQ_TIMESTAMP, 0U, 4U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
        req = make_ctrl_req(BREQ_TIMESTAMP, 1U, 4U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
        req = make_ctrl_req(BREQ_TIMESTAMP, 0U, 8U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    }

    /* GET_STATE 覆盖全部 5 种状态与 rxerr/txerr 小端布局。 */
    {
        struct
        {
            can_status_t status;
            uint8_t      expected[12];
        } const cases[] = {
            {
                { .state = CAN_STATE_ERROR_ACTIVE, .rx_errors = 0U, .tx_errors = 0U, .rx_dropped = 0U },
                { 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U }
            },
            {
                { .state = CAN_STATE_ERROR_WARNING, .rx_errors = 96U, .tx_errors = 100U, .rx_dropped = 0U },
                { 0x01U, 0x00U, 0x00U, 0x00U, 0x60U, 0x00U, 0x00U, 0x00U, 0x64U, 0x00U, 0x00U, 0x00U }
            },
            {
                { .state = CAN_STATE_ERROR_PASSIVE, .rx_errors = 128U, .tx_errors = 200U, .rx_dropped = 5U },
                { 0x02U, 0x00U, 0x00U, 0x00U, 0x80U, 0x00U, 0x00U, 0x00U, 0xC8U, 0x00U, 0x00U, 0x00U }
            },
            {
                { .state = CAN_STATE_BUS_OFF, .rx_errors = 0U, .tx_errors = 256U, .rx_dropped = 0U },
                { 0x03U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x01U, 0x00U, 0x00U }
            },
            {
                { .state = CAN_STATE_STOPPED, .rx_errors = 1U, .tx_errors = 2U, .rx_dropped = 0U },
                { 0x04U, 0x00U, 0x00U, 0x00U, 0x01U, 0x00U, 0x00U, 0x00U, 0x02U, 0x00U, 0x00U, 0x00U }
            }
        };
        size_t i = 0U;

        req = make_ctrl_req(BREQ_GET_STATE, 0U, 12U, true);
        can_get_status_Stub(stub_can_get_status);
        for (i = 0U; i < (sizeof(cases) / sizeof(cases[0])); i++)
        {
            g_mock_status = cases[i].status;
            TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, buf, &out_len));
            TEST_ASSERT_EQUAL_UINT32(12U, out_len);
            TEST_ASSERT_EQUAL_HEX8_ARRAY(cases[i].expected, buf, 12U);
        }
        TEST_ASSERT_EQUAL_UINT32(5U, g_get_status_calls);

        req = make_ctrl_req(BREQ_GET_STATE, 0U, 12U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
        req = make_ctrl_req(BREQ_GET_STATE, 1U, 12U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
        req = make_ctrl_req(BREQ_GET_STATE, 0U, 8U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, buf, &out_len));
    }
}

void test_bittiming_boundaries_step_and_overflow (void)
{
    gs_usb_t gs;
    can_capabilities_t stepped_caps = FULL_CAPS;
    usb_control_request_t req       = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);

    /* 专门配置非 1 的 brp_step（min=2, max=10, step=2）与 sjw_max=4 > tseg2_min=2。 */
    stepped_caps.nominal.tseg1_min = 2U;
    stepped_caps.nominal.tseg1_max = 16U;
    stepped_caps.nominal.tseg2_min = 2U;
    stepped_caps.nominal.tseg2_max = 8U;
    stepped_caps.nominal.sjw_max   = 4U;
    stepped_caps.nominal.brp_min   = 2U;
    stepped_caps.nominal.brp_max   = 10U;
    stepped_caps.nominal.brp_step  = 2U;

    gs_usb_init(&gs);

    /* 合法下界：prop=0, phase1=2 (tseg1=2), phase2=2, sjw=2 (==phase2), brp=2。 */
    {
        uint8_t ok_min[20] = {
            0x00U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U
        };
        can_capabilities_ExpectAndReturn(&stepped_caps);
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, ok_min, NULL));
    }

    /* 合法上界：prop=8, phase1=8 (tseg1=16), phase2=8, sjw=4, brp=10。 */
    {
        uint8_t ok_max[20] = {
            0x08U, 0x00U, 0x00U, 0x00U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x04U, 0x00U, 0x00U, 0x00U,
            0x0AU, 0x00U, 0x00U, 0x00U
        };
        can_capabilities_ExpectAndReturn(&stepped_caps);
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &req, ok_max, NULL));
    }

    /* 各类非法边界与 32 位加法溢出。 */
    {
        uint8_t const bad_cases[][20] = {
            /* prop + phase1 = 0xFFFFFFFF + 5 -> 32 位回绕为 4（若不防溢出会被误判合法） */
            {
                0xFFU, 0xFFU, 0xFFU, 0xFFU,
                0x05U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* prop + phase1 = 0x80000002 + 0x80000002 -> 回绕为 4 */
            {
                0x02U, 0x00U, 0x00U, 0x80U,
                0x02U, 0x00U, 0x00U, 0x80U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* tseg1 = 1 < tseg1_min(2) */
            {
                0x01U, 0x00U, 0x00U, 0x00U,
                0x00U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* tseg1 = 17 > tseg1_max(16) */
            {
                0x09U, 0x00U, 0x00U, 0x00U,
                0x08U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* tseg2 = 1 < tseg2_min(2) */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* tseg2 = 9 > tseg2_max(8) */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x09U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* sjw = 0 */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x00U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* sjw = 3 > phase_seg2(2)，即便 <= sjw_max(4) 仍须拒绝 */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x03U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* sjw = 5 > sjw_max(4)，即便 <= phase_seg2(6) 仍须拒绝 */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x06U, 0x00U, 0x00U, 0x00U,
                0x05U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U
            },
            /* brp = 1 < brp_min(2) */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U
            },
            /* brp = 12 > brp_max(10) */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x0CU, 0x00U, 0x00U, 0x00U
            },
            /* brp = 3 不满足 brp_step = 2 */
            {
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x02U, 0x00U, 0x00U, 0x00U,
                0x01U, 0x00U, 0x00U, 0x00U,
                0x03U, 0x00U, 0x00U, 0x00U
            }
        };
        size_t i = 0U;

        for (i = 0U; i < (sizeof(bad_cases) / sizeof(bad_cases[0])); i++)
        {
            uint8_t payload[20];
            memcpy(payload, bad_cases[i], sizeof(payload));
            can_capabilities_ExpectAndReturn(&stepped_caps);
            TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, payload, NULL));
        }
    }

    /* brp_step == 0 的异常能力表不得除零崩溃。 */
    {
        can_capabilities_t zero_step_caps = stepped_caps;
        uint8_t payload[20];
        zero_step_caps.nominal.brp_step = 0U;
        memcpy(payload, VALID_NOMINAL_BT, sizeof(payload));
        can_capabilities_ExpectAndReturn(&zero_step_caps);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &req, payload, NULL));
    }

    /* DATA_BITTIMING 同样校验边界与溢出。 */
    {
        usb_control_request_t dbt_req = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, false);
        uint8_t bad_dbt_overflow[20] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x01U, 0x00U, 0x00U, 0x00U,
            0x01U, 0x00U, 0x00U, 0x00U
        };
        uint8_t bad_dbt_sjw[20] = {
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U,
            0x03U, 0x00U, 0x00U, 0x00U,
            0x01U, 0x00U, 0x00U, 0x00U
        };

        can_capabilities_ExpectAndReturn(&FULL_CAPS);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &dbt_req, bad_dbt_overflow, NULL));
        can_capabilities_ExpectAndReturn(&FULL_CAPS);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &dbt_req, bad_dbt_sjw, NULL));
    }

    /* BITTIMING / DATA_BITTIMING 方向错、长度错、通道错。 */
    {
        uint8_t buf[20];
        uint32_t out_len = 0U;
        usb_control_request_t bad_req;

        memcpy(buf, VALID_NOMINAL_BT, sizeof(buf));
        bad_req = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, &out_len));
        bad_req = make_ctrl_req(BREQ_BITTIMING, 1U, 20U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, NULL));
        bad_req = make_ctrl_req(BREQ_BITTIMING, 0U, 16U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, NULL));

        bad_req = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, &out_len));
        bad_req = make_ctrl_req(BREQ_DATA_BITTIMING, 1U, 20U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, NULL));
        bad_req = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 24U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, buf, NULL));
    }
}

void test_mode_start_validation_rules (void)
{
    gs_usb_t gs;
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    uint8_t bt_buf[20];
    uint8_t start_classic[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
    uint8_t start_fd[8]      = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x01U, 0x00U, 0x00U };

    gs_usb_init(&gs);
    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));

    /* 1. 未设置标称位时序即 START -> STALL。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, start_classic, NULL));

    /* 先设置合法标称位时序。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));

    /* 2. available == false -> STALL。 */
    {
        can_capabilities_t unavail = FULL_CAPS;
        unavail.available = false;
        can_capabilities_ExpectAndReturn(&unavail);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, start_classic, NULL));
    }

    /* 3. FD 模式下未设置数据段位时序 -> STALL。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, start_fd, NULL));

    /* 4. 含未支持标志或仅能力查询位（BT_CONST_EXT/GET_STATE/IDENTIFY/TERMINATION 等）-> STALL。 */
    {
        uint32_t const bad_flags[] = {
            (1U << 2),  /* TRIPLE_SAMPLE */
            (1U << 5),  /* IDENTIFY */
            (1U << 6),  /* USER_ID */
            (1U << 7),  /* PAD_PKTS */
            (1U << 9),  /* LPC_QUIRK */
            (1U << 10), /* BT_CONST_EXT */
            (1U << 11), /* TERMINATION */
            (1U << 12), /* BERR_REPORTING */
            (1U << 13), /* GET_STATE */
            (1U << 31)  /* unknown */
        };
        size_t i = 0U;

        for (i = 0U; i < (sizeof(bad_flags) / sizeof(bad_flags[0])); i++)
        {
            uint8_t buf[8] = {
                0x01U, 0x00U, 0x00U, 0x00U,
                (uint8_t)(bad_flags[i] & 0xFFU),
                (uint8_t)((bad_flags[i] >> 8U) & 0xFFU),
                (uint8_t)((bad_flags[i] >> 16U) & 0xFFU),
                (uint8_t)((bad_flags[i] >> 24U) & 0xFFU)
            };
            can_capabilities_ExpectAndReturn(&FULL_CAPS);
            TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, buf, NULL));
        }

        /* 能力表未开启 LISTEN_ONLY 时请求 LISTEN_ONLY -> STALL。 */
        can_capabilities_t limited = FULL_CAPS;
        limited.modes = CAN_MODE_LOOPBACK;
        uint8_t listen_buf[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x01U, 0x00U, 0x00U, 0x00U };
        can_capabilities_ExpectAndReturn(&limited);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, listen_buf, NULL));
    }

    /* 5. START 时对照能力表再次校验位时序（缩小上限后原暂存时序失效 -> STALL）。 */
    {
        can_capabilities_t tight = FULL_CAPS;
        tight.nominal.brp_max = 4U; /* VALID_NOMINAL_BT 的 brp=10 超出此上限 */
        can_capabilities_ExpectAndReturn(&tight);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, start_classic, NULL));
    }

    /* 6. 非法 mode 枚举值、方向错、通道错、长度错 -> STALL。 */
    {
        uint8_t bad_mode[8] = { 0x02U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
        uint32_t out_len = 0U;
        usb_control_request_t bad_req;

        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, bad_mode, NULL));

        bad_req = make_ctrl_req(BREQ_MODE, 0U, 8U, true);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, start_classic, &out_len));
        bad_req = make_ctrl_req(BREQ_MODE, 1U, 8U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, start_classic, NULL));
        bad_req = make_ctrl_req(BREQ_MODE, 0U, 4U, false);
        TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &bad_req, start_classic, NULL));
    }

    /* 7. 同时启用全部受支持标志（LISTEN_ONLY|LOOP_BACK|ONE_SHOT|HW_TS|FD）并校验映射。 */
    {
        usb_control_request_t dbt_req = make_ctrl_req(BREQ_DATA_BITTIMING, 0U, 20U, false);
        uint8_t dbt_buf[20];
        uint8_t all_flags_mode[8] = {
            0x01U, 0x00U, 0x00U, 0x00U,
            0x1BU, 0x01U, 0x00U, 0x00U /* bits 0,1,3,4,8 */
        };
        can_config_t expected_all = EXPECTED_FD_CFG;
        expected_all.modes = CAN_MODE_LISTEN_ONLY | CAN_MODE_LOOPBACK
                             | CAN_MODE_ONE_SHOT | CAN_MODE_FD;

        memcpy(dbt_buf, VALID_DATA_BT, sizeof(dbt_buf));
        can_capabilities_ExpectAndReturn(&FULL_CAPS);
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &dbt_req, dbt_buf, NULL));

        can_capabilities_ExpectAndReturn(&FULL_CAPS);
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, all_flags_mode, NULL));

        can_start_ExpectAndReturn(&expected_all, true);
        gs_usb_process_control(&gs);
    }
}

void test_get_state_while_control_request_pending (void)
{
    gs_usb_t gs;
    usb_control_request_t bt_req    = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req  = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    usb_control_request_t state_req = make_ctrl_req(BREQ_GET_STATE, 0U, 12U, true);
    uint8_t bt_buf[20];
    uint8_t start_buf[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
    uint8_t reset_buf[8] = { 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
    uint8_t state_out[12];
    uint32_t out_len = 0U;
    uint8_t const expected_stopped[12] = {
        0x04U, 0x00U, 0x00U, 0x00U,
        0x00U, 0x00U, 0x00U, 0x00U,
        0x00U, 0x00U, 0x00U, 0x00U
    };
    uint8_t const expected_active[12] = {
        0x00U, 0x00U, 0x00U, 0x00U,
        0x03U, 0x00U, 0x00U, 0x00U,
        0x07U, 0x00U, 0x00U, 0x00U
    };

    gs_usb_init(&gs);
    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));

    /* 在中断登记 START，但任务尚未执行 gs_usb_process_control()（此时不调用 can_start）。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));

    /* START 尚未应用，GET_STATE 如实返回控制器当前 STOPPED 状态。 */
    can_get_status_Stub(stub_can_get_status);
    {
        g_mock_status = (can_status_t){ .state = CAN_STATE_STOPPED, .rx_errors = 0U, .tx_errors = 0U, .rx_dropped = 0U };
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &state_req, state_out, &out_len));
        TEST_ASSERT_EQUAL_UINT32(12U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_stopped, state_out, 12U);
    }

    /* 任务应用 START。 */
    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, true);
    gs_usb_process_control(&gs);

    /* 在中断登记 RESET，但任务尚未调用 can_stop()。 */
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, reset_buf, NULL));

    /* RESET 尚未应用，GET_STATE 仍如实返回控制器当前真实状态。 */
    {
        g_mock_status = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE, .rx_errors = 3U, .tx_errors = 7U, .rx_dropped = 0U };
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &state_req, state_out, &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_active, state_out, 12U);
    }

    /* 任务应用 RESET 后控制器停止，GET_STATE 返回 STOPPED。 */
    can_stop_Expect();
    gs_usb_process_control(&gs);

    {
        g_mock_status = (can_status_t){ .state = CAN_STATE_STOPPED, .rx_errors = 0U, .tx_errors = 0U, .rx_dropped = 0U };
        TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &state_req, state_out, &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected_stopped, state_out, 12U);
    }
    TEST_ASSERT_EQUAL_UINT32(3U, g_get_status_calls);
}

void test_stop_then_start_coalesces_into_restart_and_on_ready_false_stops (void)
{
    gs_usb_t gs;
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t reset_buf[8] = { 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
    uint8_t start_buf[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };

    gs_usb_init(&gs);
    start_channel_classic(&gs, false);

    /* 在任务尚未介入前，连续收到 STOP 与相同配置的 START。 */
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, reset_buf, NULL));
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));

    /* 合并为一次重启：必须调用 can_start()（其契约已规定先停并清空旧帧），不得跳过。 */
    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, true);
    gs_usb_process_control(&gs);

    /* 再次调用无新请求，不应重复触发 can_start/can_stop。 */
    gs_usb_process_control(&gs);

    /* 若 can_start() 返回 false，通道须保持停止，后续下发帧被拒绝。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));
    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, false);
    gs_usb_process_control(&gs);
    {
        uint8_t dummy_frame[20] = {
            0x01U, 0x00U, 0x00U, 0x00U,
            0x23U, 0x01U, 0x00U, 0x00U,
            0x01U, 0x00U, 0x00U, 0x00U,
            0xAAU, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U
        };
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, dummy_frame, sizeof(dummy_frame)));
    }

    /* USB 断开（on_ready(false)）等同于登记停止。 */
    gs_usb_on_ready(&gs, false);
    can_stop_Expect();
    gs_usb_process_control(&gs);
}

void test_isr_preemption_during_copy_and_during_can_start (void)
{
    gs_usb_t gs;
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t bt_buf[20];
    uint8_t start_buf[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };

    /* 场景 1：任务拷贝待处理请求中途被 USB 中断打断并改写为新的 FD+LISTEN_ONLY 配置。 */
    gs_usb_init(&gs);
    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));
    can_capabilities_IgnoreAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));

    gp_preempt_gs        = &gs;
    g_preempt_copy_calls = 0U;
    g_preempt_with_stop  = false;
    gs.copy_request      = copy_hook_preempt_mid_copy;

    can_start_Stub(stub_can_start_capture);
    gs_usb_process_control(&gs);

    /* 首次撕裂拷贝必须被丢弃并重试，can_start 仅调用 1 次且拿到完整的新配置。 */
    TEST_ASSERT_EQUAL_UINT32(2U, g_preempt_copy_calls);
    TEST_ASSERT_EQUAL_UINT32(1U, g_can_start_calls);
    TEST_ASSERT_EQUAL_HEX32(CAN_MODE_LISTEN_ONLY | CAN_MODE_FD, g_last_started_cfg.modes);
    TEST_ASSERT_EQUAL_UINT32(2U, g_last_started_cfg.nominal.prop_seg);
    TEST_ASSERT_EQUAL_UINT32(5U, g_last_started_cfg.nominal.phase_seg1);
    TEST_ASSERT_EQUAL_UINT32(3U, g_last_started_cfg.nominal.phase_seg2);
    TEST_ASSERT_EQUAL_UINT32(2U, g_last_started_cfg.nominal.sjw);
    TEST_ASSERT_EQUAL_UINT32(4U, g_last_started_cfg.nominal.brp);
    TEST_ASSERT_EQUAL_UINT32(5U, g_last_started_cfg.data.prop_seg);
    TEST_ASSERT_EQUAL_UINT32(2U, g_last_started_cfg.data.brp);

    /* 场景 2：任务拷贝中途被 on_ready(false) 打断 -> 丢弃撕裂 START，改执行 can_stop。 */
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));

    g_preempt_copy_calls = 0U;
    g_preempt_with_stop  = true;
    g_can_start_calls    = 0U;
    can_stop_Expect();
    gs_usb_process_control(&gs);

    TEST_ASSERT_EQUAL_UINT32(2U, g_preempt_copy_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, g_can_start_calls);

    /* 场景 3：can_start() 执行期间被 MODE_RESET 中断打断 -> 同次循环继续执行 can_stop()。 */
    gs_usb_init(&gs);
    gp_preempt_gs     = &gs;
    g_can_start_calls = 0U;
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_buf, NULL));

    can_start_Stub(stub_can_start_preempt_with_reset);
    can_stop_Expect();
    gs_usb_process_control(&gs);
    TEST_ASSERT_EQUAL_UINT32(1U, g_can_start_calls);
}

void test_host_frame_decode_classic_ext_rtr_and_all_fd_dlcs (void)
{
    gs_usb_t gs;

    gs_usb_init(&gs);
    start_channel_classic(&gs, false);
    can_send_Stub(stub_can_send_backpressure);

    /* 1. 经典标准数据帧（20 字节，id=0x321，dlc=4，echo_id=5）。 */
    {
        uint8_t const wire[20] = {
            0x05U, 0x00U, 0x00U, 0x00U, /* echo_id = 5 */
            0x21U, 0x03U, 0x00U, 0x00U, /* can_id = 0x321 */
            0x04U, 0x00U, 0x00U, 0x00U, /* dlc=4, ch=0, flags=0, res=0 */
            0xDEU, 0xADU, 0xBEU, 0xEFU, 0x00U, 0x00U, 0x00U, 0x00U
        };
        uint8_t const exp_data[4] = { 0xDEU, 0xADU, 0xBEU, 0xEFU };

        TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                              gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
        TEST_ASSERT_EQUAL_UINT32(5U, g_last_sent_tag);
        TEST_ASSERT_EQUAL_HEX32(0x321U, g_last_sent_frame.id);
        TEST_ASSERT_EQUAL_HEX8(0U, g_last_sent_frame.flags);
        TEST_ASSERT_EQUAL_UINT8(4U, g_last_sent_frame.length);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(exp_data, g_last_sent_frame.data, 4U);
    }

    /* 2. 经典扩展远程帧（EFF | RTR | 0x1ABCDEF5，dlc=6）。 */
    {
        uint8_t const wire[20] = {
            0x09U, 0x00U, 0x00U, 0x00U, /* echo_id = 9 */
            0xF5U, 0xDEU, 0xBCU, 0xDAU, /* 0xC0000000 | 0x1ABCDEF5 = 0xDABCDEF5 */
            0x06U, 0x00U, 0x00U, 0x00U,
            0xFFU, 0xFFU, 0xFFU, 0xFFU, 0xFFU, 0xFFU, 0xFFU, 0xFFU
        };

        TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                              gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
        TEST_ASSERT_EQUAL_UINT32(9U, g_last_sent_tag);
        TEST_ASSERT_EQUAL_HEX32(0x1ABCDEF5U, g_last_sent_frame.id);
        TEST_ASSERT_EQUAL_HEX8(CAN_FRAME_EXTENDED | CAN_FRAME_REMOTE,
                               g_last_sent_frame.flags);
        TEST_ASSERT_EQUAL_UINT8(6U, g_last_sent_frame.length);
        TEST_ASSERT_EQUAL_HEX8(0x00U, g_last_sent_frame.data[0]);
    }

    /* 切换到 FD 模式，测试 FD 全部 16 个 DLC（0..15 -> 0..8,12,16,20,24,32,48,64）。 */
    start_channel_fd(&gs, false);
    can_send_Stub(stub_can_send_backpressure);

    /* FD 模式下兼容 Linux gs_usb 按 76 字节发送的经典帧，也接受 20 字节经典帧。 */
    {
        uint8_t wire_classic_in_fd[76];
        memset(wire_classic_in_fd, 0, sizeof(wire_classic_in_fd));
        wire_classic_in_fd[0]  = 0x02U;
        wire_classic_in_fd[4]  = 0x11U;
        wire_classic_in_fd[8]  = 0x02U;
        wire_classic_in_fd[12] = 0xA1U;
        wire_classic_in_fd[13] = 0xB2U;

        TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                              gs_usb_submit_host_frame(&gs,
                                                       wire_classic_in_fd,
                                                       sizeof(wire_classic_in_fd)));
        TEST_ASSERT_EQUAL_HEX8(0U, g_last_sent_frame.flags);
        TEST_ASSERT_EQUAL_UINT8(2U, g_last_sent_frame.length);
        TEST_ASSERT_EQUAL_HEX8(0xA1U, g_last_sent_frame.data[0]);
        TEST_ASSERT_EQUAL_HEX8(0xB2U, g_last_sent_frame.data[1]);

        TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                              gs_usb_submit_host_frame(&gs,
                                                       wire_classic_in_fd,
                                                       20U));
        TEST_ASSERT_EQUAL_HEX8(0U, g_last_sent_frame.flags);
        TEST_ASSERT_EQUAL_UINT8(2U, g_last_sent_frame.length);
    }

    {
        uint8_t const expected_lens[16] = {
            0U, 1U, 2U, 3U, 4U, 5U, 6U, 7U,
            8U, 12U, 16U, 20U, 24U, 32U, 48U, 64U
        };
        uint8_t dlc = 0U;

        for (dlc = 0U; dlc < 16U; dlc++)
        {
            uint8_t wire[76];
            uint8_t k = 0U;

            memset(wire, 0, sizeof(wire));
            wire[0]  = dlc;             /* echo_id = dlc */
            wire[4]  = 0x23U;           /* can_id = 0x123 */
            wire[5]  = 0x01U;
            wire[8]  = dlc;             /* can_dlc */
            wire[9]  = 0U;              /* channel */
            wire[10] = 0x0EU;           /* FD(0x02) | BRS(0x04) | ESI(0x08) */

            for (k = 0U; k < expected_lens[dlc]; k++)
            {
                wire[12U + k] = (uint8_t)(0x40U + k);
            }

            TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                                  gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
            TEST_ASSERT_EQUAL_UINT32((uint32_t)dlc, g_last_sent_tag);
            TEST_ASSERT_EQUAL_HEX32(0x123U, g_last_sent_frame.id);
            TEST_ASSERT_EQUAL_HEX8(CAN_FRAME_FD | CAN_FRAME_BRS | CAN_FRAME_ESI,
                                   g_last_sent_frame.flags);
            TEST_ASSERT_EQUAL_UINT8(expected_lens[dlc], g_last_sent_frame.length);

            if (expected_lens[dlc] > 0U)
            {
                TEST_ASSERT_EQUAL_HEX8_ARRAY(&wire[12],
                                             g_last_sent_frame.data,
                                             expected_lens[dlc]);
            }
        }
    }

    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&gs));
}

void test_host_frame_rejection_rules_and_counter (void)
{
    gs_usb_t gs;
    uint32_t expected_rejected = 0U;
    uint8_t valid_classic[20] = {
        0x01U, 0x00U, 0x00U, 0x00U,
        0x23U, 0x01U, 0x00U, 0x00U,
        0x02U, 0x00U, 0x00U, 0x00U,
        0xAAU, 0xBBU, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U
    };

    gs_usb_init(&gs);

    /* 1. 未启动时拒绝。 */
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                          gs_usb_submit_host_frame(&gs, valid_classic, 20U));
    expected_rejected++;
    TEST_ASSERT_EQUAL_UINT32(expected_rejected, gs_usb_rejected_frame_count(&gs));

    /* 启动经典模式（未启用 FD）。 */
    start_channel_classic(&gs, false);

    /* 2. 空缓冲。 */
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                          gs_usb_submit_host_frame(&gs, NULL, 20U));
    expected_rejected++;

    /* 3. 标准帧 id > 0x7FF（0x800，未置 EFF）。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[4] = 0x00U;
        f[5] = 0x08U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 4. 经典帧 DLC > 8。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[8] = 9U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 5. 未启用 FD 时收到 FD 帧（76 字节）。 */
    {
        uint8_t f[76];
        memset(f, 0, sizeof(f));
        f[4]  = 0x10U;
        f[8]  = 8U;
        f[10] = 0x02U; /* GS_CAN_FLAG_FD */
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 6. 未启用 FD 时收到 76 字节经典帧（长度不符）。 */
    {
        uint8_t f[76];
        memset(f, 0, sizeof(f));
        f[4] = 0x10U;
        f[8] = 4U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 7. 主机发 ERR 帧（bit 29）。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[7] = 0x20U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 8. 非 FD 帧置 BRS / ESI / OVERFLOW / 未知标志。 */
    {
        uint8_t const bad_flags[] = { 0x04U, 0x08U, 0x01U, 0x10U };
        size_t i = 0U;

        for (i = 0U; i < (sizeof(bad_flags) / sizeof(bad_flags[0])); i++)
        {
            uint8_t f[20];
            memcpy(f, valid_classic, sizeof(f));
            f[10] = bad_flags[i];
            TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                                  gs_usb_submit_host_frame(&gs, f, sizeof(f)));
            expected_rejected++;
        }
    }

    /* 9. channel != 0。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[9] = 1U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 10. echo_id == 0xFFFFFFFF。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[0] = 0xFFU;
        f[1] = 0xFFU;
        f[2] = 0xFFU;
        f[3] = 0xFFU;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 11. 各类非法长度。 */
    {
        uint8_t big_buf[128];
        uint32_t const bad_lens[] = { 0U, 11U, 12U, 19U, 21U, 23U, 25U, 64U, 75U, 76U, 77U, 80U, 81U, 128U };
        size_t i = 0U;

        memset(big_buf, 0, sizeof(big_buf));
        for (i = 0U; i < (sizeof(bad_lens) / sizeof(bad_lens[0])); i++)
        {
            TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                                  gs_usb_submit_host_frame(&gs, big_buf, bad_lens[i]));
            expected_rejected++;
        }
    }

    /* 切换到 FD 模式测 FD+RTR、20 字节 FD 帧、FD DLC>15。 */
    start_channel_fd(&gs, false);

    /* 12. FD + RTR。 */
    {
        uint8_t f[76];
        memset(f, 0, sizeof(f));
        f[4]  = 0x01U;
        f[7]  = 0x40U; /* CAN_RTR_FLAG */
        f[8]  = 4U;
        f[10] = 0x02U; /* GS_CAN_FLAG_FD */
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 13. FD 帧仅 20 字节（长度不符）。 */
    {
        uint8_t f[20];
        memcpy(f, valid_classic, sizeof(f));
        f[10] = 0x02U; /* GS_CAN_FLAG_FD */
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    /* 14. FD 帧 DLC > 15。 */
    {
        uint8_t f[76];
        memset(f, 0, sizeof(f));
        f[4]  = 0x01U;
        f[8]  = 16U;
        f[10] = 0x02U;
        TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED,
                              gs_usb_submit_host_frame(&gs, f, sizeof(f)));
        expected_rejected++;
    }

    TEST_ASSERT_EQUAL_UINT32(expected_rejected, gs_usb_rejected_frame_count(&gs));
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(NULL));
}

void test_backpressure_retry_does_not_drop_or_duplicate (void)
{
    gs_usb_t gs;
    uint8_t const wire[20] = {
        0x07U, 0x00U, 0x00U, 0x00U, /* echo_id = 7 */
        0x45U, 0x02U, 0x00U, 0x00U, /* can_id = 0x245 */
        0x03U, 0x00U, 0x00U, 0x00U,
        0x11U, 0x22U, 0x33U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U
    };
    uint8_t const exp_data[3] = { 0x11U, 0x22U, 0x33U };

    gs_usb_init(&gs);
    start_channel_classic(&gs, false);

    g_can_send_fail_left = 2U;
    can_send_Stub(stub_can_send_backpressure);

    /* 前两次 can_send 返回 false -> 返回 BUSY，不计数拒绝，调用方保留原缓冲重试。 */
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_BUSY,
                          gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&gs));

    TEST_ASSERT_EQUAL_INT(GS_USB_TX_BUSY,
                          gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&gs));

    /* 第三次成功提交，数据与 echo_id 完整无损，无丢帧无重复提交。 */
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                          gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
    TEST_ASSERT_EQUAL_UINT32(3U, g_can_send_calls);
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_rejected_frame_count(&gs));
    TEST_ASSERT_EQUAL_UINT32(7U, g_last_sent_tag);
    TEST_ASSERT_EQUAL_HEX32(0x245U, g_last_sent_frame.id);
    TEST_ASSERT_EQUAL_UINT8(3U, g_last_sent_frame.length);
    TEST_ASSERT_EQUAL_HEX8_ARRAY(exp_data, g_last_sent_frame.data, 3U);
}

void test_device_to_host_four_frame_lengths_and_all_fd_dlcs (void)
{
    gs_usb_t gs;
    uint8_t out[96];
    uint32_t out_len = 0U;
    can_status_t ok_status = { .state = CAN_STATE_ERROR_ACTIVE, .rx_errors = 0U, .tx_errors = 0U, .rx_dropped = 0U };

    gs_usb_init(&gs);
    can_get_status_Stub(stub_can_get_status);
    g_mock_status = ok_status;

    /* NULL 参数防护。 */
    TEST_ASSERT_EQUAL_UINT32(0U, gs_usb_max_frame_length(NULL));
    {
        can_event_t ev;
        memset(&ev, 0, sizeof(ev));
        ev.type = CAN_EVENT_RECEIVED;
        TEST_ASSERT_FALSE(gs_usb_encode_event(NULL, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, NULL, out, sizeof(out), &out_len));
        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, NULL, sizeof(out), &out_len));
        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), NULL));
    }

    /* 1. 经典 RX 无时间戳：20 字节。 */
    start_channel_classic(&gs, false);
    TEST_ASSERT_EQUAL_UINT32(20U, gs_usb_max_frame_length(&gs));
    {
        can_event_t ev;
        uint8_t const expected[20] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU, /* echo_id = RX */
            0x55U, 0x05U, 0x00U, 0x00U, /* can_id = 0x555 */
            0x03U, 0x00U, 0x00U, 0x00U, /* dlc=3, ch=0, flags=0, res=0 */
            0xCAU, 0xFEU, 0xBAU, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U
        };

        memset(&ev, 0, sizeof(ev));
        ev.type          = CAN_EVENT_RECEIVED;
        ev.timestamp_us  = 0x11223344U;
        ev.frame.id      = 0x555U;
        ev.frame.flags   = 0U;
        ev.frame.length  = 3U;
        ev.frame.data[0] = 0xCAU;
        ev.frame.data[1] = 0xFEU;
        ev.frame.data[2] = 0xBAU;

        /* 缓冲不足 20 字节时直接失败且不读取状态。 */
        g_get_status_calls = 0U;
        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, out, 19U, &out_len));
        TEST_ASSERT_EQUAL_UINT32(0U, g_get_status_calls);

        memset(out, 0xEEU, sizeof(out));
        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, 20U, &out_len));
        TEST_ASSERT_EQUAL_UINT32(20U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
        TEST_ASSERT_EQUAL_HEX8(0xEEU, out[20]);
    }

    /* 2. 经典 TX echo + HW_TIMESTAMP + 扩展远程帧：24 字节。 */
    start_channel_classic(&gs, true);
    TEST_ASSERT_EQUAL_UINT32(24U, gs_usb_max_frame_length(&gs));
    {
        can_event_t ev;
        uint8_t const expected[24] = {
            0x04U, 0x00U, 0x00U, 0x00U, /* echo_id = 4 */
            0x78U, 0x56U, 0x34U, 0xD2U, /* EFF|RTR|0x12345678 = 0xD2345678 */
            0x05U, 0x00U, 0x00U, 0x00U, /* dlc=5 */
            0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U,
            0x44U, 0x33U, 0x22U, 0x11U  /* timestamp_us = 0x11223344 */
        };

        memset(&ev, 0, sizeof(ev));
        ev.type         = CAN_EVENT_SENT;
        ev.tag          = 4U;
        ev.timestamp_us = 0x11223344U;
        ev.frame.id     = 0x12345678U;
        ev.frame.flags  = CAN_FRAME_EXTENDED | CAN_FRAME_REMOTE;
        ev.frame.length = 5U;

        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, out, 23U, &out_len));

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, 24U, &out_len));
        TEST_ASSERT_EQUAL_UINT32(24U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 3. FD RX 无时间戳：76 字节（BRS | ESI，64 字节载荷）。 */
    start_channel_fd(&gs, false);
    TEST_ASSERT_EQUAL_UINT32(76U, gs_usb_max_frame_length(&gs));
    {
        can_event_t ev;
        uint8_t expected[76];
        uint8_t i = 0U;

        memset(&ev, 0, sizeof(ev));
        ev.type         = CAN_EVENT_RECEIVED;
        ev.timestamp_us = 0xAABBCCDDU;
        ev.frame.id     = 0x101U;
        ev.frame.flags  = CAN_FRAME_FD | CAN_FRAME_BRS | CAN_FRAME_ESI;
        ev.frame.length = 64U;

        memset(expected, 0, sizeof(expected));
        expected[0]  = 0xFFU;
        expected[1]  = 0xFFU;
        expected[2]  = 0xFFU;
        expected[3]  = 0xFFU;
        expected[4]  = 0x01U;
        expected[5]  = 0x01U;
        expected[8]  = 15U;   /* DLC 15 -> 64B */
        expected[10] = 0x0EU; /* FD | BRS | ESI */

        for (i = 0U; i < 64U; i++)
        {
            ev.frame.data[i]  = i;
            expected[12U + i] = i;
        }

        TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, out, 75U, &out_len));

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, 76U, &out_len));
        TEST_ASSERT_EQUAL_UINT32(76U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 4. FD TX echo + HW_TIMESTAMP：80 字节，并遍历全部 16 个 FD DLC 编码。 */
    start_channel_fd(&gs, true);
    TEST_ASSERT_EQUAL_UINT32(80U, gs_usb_max_frame_length(&gs));
    {
        uint8_t const fd_lens[16] = {
            0U, 1U, 2U, 3U, 4U, 5U, 6U, 7U,
            8U, 12U, 16U, 20U, 24U, 32U, 48U, 64U
        };
        uint8_t dlc = 0U;

        for (dlc = 0U; dlc < 16U; dlc++)
        {
            can_event_t ev;
            uint8_t expected[80];
            uint8_t k = 0U;

            memset(&ev, 0, sizeof(ev));
            ev.type         = CAN_EVENT_SENT;
            ev.tag          = 0x00000003U;
            ev.timestamp_us = 0x89ABCDEFU;
            ev.frame.id     = 0x100U;
            ev.frame.flags  = CAN_FRAME_FD | CAN_FRAME_BRS;
            ev.frame.length = fd_lens[dlc];

            memset(expected, 0, sizeof(expected));
            expected[0]  = 0x03U;
            expected[5]  = 0x01U; /* can_id = 0x100 */
            expected[8]  = dlc;
            expected[10] = 0x06U; /* FD | BRS */
            expected[76] = 0xEFU;
            expected[77] = 0xCDU;
            expected[78] = 0xABU;
            expected[79] = 0x89U;

            for (k = 0U; k < fd_lens[dlc]; k++)
            {
                ev.frame.data[k]  = (uint8_t)(0x80U + k);
                expected[12U + k] = (uint8_t)(0x80U + k);
            }

            if (0U == dlc)
            {
                TEST_ASSERT_FALSE(gs_usb_encode_event(&gs, &ev, out, 79U, &out_len));
            }

            TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, 80U, &out_len));
            TEST_ASSERT_EQUAL_UINT32(80U, out_len);
            TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
        }
    }
}

/* Python gs_usb 库的顺序：设位时序、复位 USB、启动，然后发送带时间戳长度的帧。 */
void test_python_host_reset_before_start_and_timestamped_host_frames (void)
{
    gs_usb_t gs;
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t bt_buf[20];
    uint8_t start[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x10U, 0x00U, 0x00U, 0x00U };
    uint8_t const wire[24] = {
        0x00U, 0x00U, 0x00U, 0x00U,
        0x21U, 0x03U, 0x00U, 0x00U,
        0x02U, 0x00U, 0x00U, 0x00U,
        0xDEU, 0xADU, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U,
        0xFFU, 0xFFU, 0xFFU, 0xFFU /* 时间戳，忽略 */
    };
    uint8_t fd_wire[80] = { 0U };

    gs_usb_init(&gs);
    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));

    gs_usb_on_ready(&gs, false);
    gs_usb_on_ready(&gs, true);

    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start, NULL));
    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, true);
    gs_usb_process_control(&gs);

    can_send_Stub(stub_can_send_backpressure);
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                          gs_usb_submit_host_frame(&gs, wire, sizeof(wire)));
    TEST_ASSERT_EQUAL_HEX32(0x321U, g_last_sent_frame.id);
    TEST_ASSERT_EQUAL_UINT8(2U, g_last_sent_frame.length);
    TEST_ASSERT_EQUAL_HEX8(0xDEU, g_last_sent_frame.data[0]);

    start_channel_fd(&gs, true);
    can_send_Stub(stub_can_send_backpressure);
    fd_wire[8]  = 15U;
    fd_wire[10] = 0x02U; /* GS_CAN_FLAG_FD */
    fd_wire[75] = 0x5AU;
    fd_wire[76] = 0xFFU;
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_OK,
                          gs_usb_submit_host_frame(&gs, fd_wire, sizeof(fd_wire)));
    TEST_ASSERT_EQUAL_UINT8(64U, g_last_sent_frame.length);
    TEST_ASSERT_EQUAL_HEX8(0x5AU, g_last_sent_frame.data[63]);
}

void test_overflow_flag_reported_once_per_rx_dropped_increase (void)
{
    gs_usb_t gs;
    uint8_t out[24];
    uint32_t out_len = 0U;
    can_event_t rx_ev;
    can_event_t tx_ev;
    can_status_t st;

    memset(&rx_ev, 0, sizeof(rx_ev));
    rx_ev.type          = CAN_EVENT_RECEIVED;
    rx_ev.frame.id      = 0x10U;
    rx_ev.frame.length  = 1U;
    rx_ev.frame.data[0] = 0x5AU;

    memset(&tx_ev, 0, sizeof(tx_ev));
    tx_ev.type         = CAN_EVENT_SENT;
    tx_ev.tag          = 1U;
    tx_ev.frame.id     = 0x11U;
    tx_ev.frame.length = 1U;

    gs_usb_init(&gs);
    start_channel_classic(&gs, false);
    can_get_status_Stub(stub_can_get_status);

    /* 1. rx_dropped == 0 -> OVERFLOW 不置位。 */
    st = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE, .rx_errors = 0U, .tx_errors = 0U, .rx_dropped = 0U };
    g_mock_status = st;
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &rx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x00U, out[10]);

    /* 2. rx_dropped 增至 3 -> 下一个上送帧置 OVERFLOW(bit0) 一次。 */
    st.rx_dropped = 3U;
    g_mock_status = st;
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &rx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x01U, out[10]);

    /* 3. rx_dropped 保持 3 -> 后续帧不再置 OVERFLOW。 */
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &rx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x00U, out[10]);

    /* 4. rx_dropped 再增至 4 -> 在紧随其后的 TX echo 帧上再次置 OVERFLOW 一次。 */
    st.rx_dropped = 4U;
    g_mock_status = st;
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &tx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x01U, out[10]);

    /* 5. 重启通道后 rx_dropped 归零，不得误报 OVERFLOW；随后再增加至 1 时正常上报。 */
    start_channel_classic(&gs, false);
    st.rx_dropped = 0U;
    g_mock_status = st;
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &rx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x00U, out[10]);

    st.rx_dropped = 1U;
    g_mock_status = st;
    TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &rx_ev, out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_HEX8(0x01U, out[10]);
}

void test_berr_reporting_enabled_disabled_and_unsupported (void)
{
    gs_usb_t gs;
    usb_control_request_t bt_req   = make_ctrl_req(BREQ_BITTIMING, 0U, 20U, false);
    usb_control_request_t mode_req = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t bt_buf[20];
    uint8_t start_berr[8]    = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x10U, 0x00U, 0x00U };
    uint8_t start_no_berr[8] = { 0x01U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U };
    can_capabilities_t berr_caps = FULL_CAPS;
    can_config_t expected_berr   = EXPECTED_CLASSIC_CFG;

    berr_caps.modes    |= CAN_MODE_BUS_ERRORS;
    expected_berr.modes = CAN_MODE_BUS_ERRORS;

    gs_usb_init(&gs);
    memcpy(bt_buf, VALID_NOMINAL_BT, sizeof(bt_buf));
    can_capabilities_ExpectAndReturn(&berr_caps);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &bt_req, bt_buf, NULL));

    /* 1. 能力支持 + START 携带 BERR_REPORTING(bit12) -> 映射到 CAN_MODE_BUS_ERRORS。 */
    can_capabilities_ExpectAndReturn(&berr_caps);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_berr, NULL));
    can_start_ExpectAndReturn(&expected_berr, true);
    gs_usb_process_control(&gs);

    /* 2. 能力支持 + START 未携带 BERR_REPORTING -> modes 不含 CAN_MODE_BUS_ERRORS。 */
    can_capabilities_ExpectAndReturn(&berr_caps);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &mode_req, start_no_berr, NULL));
    can_start_ExpectAndReturn(&EXPECTED_CLASSIC_CFG, true);
    gs_usb_process_control(&gs);

    /* 3. 能力不支持 CAN_MODE_BUS_ERRORS + START 携带 BERR_REPORTING -> STALL。 */
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_FALSE(gs_usb_on_control(&gs, &mode_req, start_berr, NULL));
}

void test_error_frame_state_changes_exact_linux_bytes (void)
{
    gs_usb_t gs;
    uint8_t out[32];
    uint32_t out_len = 0U;

    gs_usb_init(&gs);
    can_get_status_Stub(stub_can_get_status);
    g_mock_status = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE };

    /* FD + HW_TIMESTAMP 模式下错误帧仍为 24 字节经典格式且不带 FD 标志。 */
    start_channel_fd(&gs, true);

    /* 1. TX WARNING (TEC=96, REC=10)：can_id = ERR|CNT|CRTL = 0x20000204，data[1]=0x08。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x11223344U,
            .error        = {
                .state     = CAN_STATE_ERROR_WARNING,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 96U,
                .rx_errors = 10U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU, /* echo_id = RX */
            0x04U, 0x02U, 0x00U, 0x20U, /* CAN_ERR_FLAG | CAN_ERR_CNT | CAN_ERR_CRTL */
            0x08U, 0x00U, 0x00U, 0x00U, /* dlc=8, ch=0, flags=0(无 FD), res=0 */
            0x00U, 0x08U, 0x00U, 0x00U, /* data[1]=CAN_ERR_CRTL_TX_WARNING */
            0x00U, 0x00U, 0x60U, 0x0AU, /* data[6]=96, data[7]=10 */
            0x44U, 0x33U, 0x22U, 0x11U  /* timestamp_us */
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_UINT32(24U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 2. RX WARNING (TEC=4, REC=96)：data[1]=0x04 (RX_WARNING)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x01020304U,
            .error        = {
                .state     = CAN_STATE_ERROR_WARNING,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 4U,
                .rx_errors = 96U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x04U, 0x00U, 0x00U, /* data[1]=CAN_ERR_CRTL_RX_WARNING */
            0x00U, 0x00U, 0x04U, 0x60U,
            0x04U, 0x03U, 0x02U, 0x01U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_UINT32(24U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 3. TX+RX WARNING (TEC=100, REC=104)：data[1]=0x0C (TX|RX_WARNING)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000001U,
            .error        = {
                .state     = CAN_STATE_ERROR_WARNING,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 100U,
                .rx_errors = 104U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x0CU, 0x00U, 0x00U,
            0x00U, 0x00U, 0x64U, 0x68U,
            0x01U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 4. TX PASSIVE (TEC=128, REC=0)：data[1]=0x20 (TX_PASSIVE)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000002U,
            .error        = {
                .state     = CAN_STATE_ERROR_PASSIVE,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 128U,
                .rx_errors = 0U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x20U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x80U, 0x00U,
            0x02U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 5. RX PASSIVE (TEC=8, REC=128)：data[1]=0x10 (RX_PASSIVE)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000003U,
            .error        = {
                .state     = CAN_STATE_ERROR_PASSIVE,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 8U,
                .rx_errors = 128U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x10U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x08U, 0x80U,
            0x03U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 6. M_CAN REC 7 位饱和（TEC=0, REC=127）仍保底映射为 RX_PASSIVE(0x10)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000004U,
            .error        = {
                .state     = CAN_STATE_ERROR_PASSIVE,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 0U,
                .rx_errors = 127U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x10U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x00U, 0x7FU,
            0x04U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 7. BUS_OFF (TEC=255, REC=12)：can_id = ERR|CNT|BUSOFF = 0x20000240，无 CRTL。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000005U,
            .error        = {
                .state     = CAN_STATE_BUS_OFF,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 255U,
                .rx_errors = 12U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x40U, 0x02U, 0x00U, 0x20U, /* CAN_ERR_FLAG | CAN_ERR_CNT | CAN_ERR_BUSOFF */
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0xFFU, 0x0CU,
            0x05U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 8. 恢复到 ERROR_ACTIVE (TEC=90, REC=16)：can_id=0x20000204，data[1]=0x40 (CRTL_ACTIVE)。 */
    {
        can_event_t ev = {
            .type         = CAN_EVENT_ERROR,
            .timestamp_us = 0x00000006U,
            .error        = {
                .state     = CAN_STATE_ERROR_ACTIVE,
                .protocol  = CAN_ERROR_NONE,
                .tx_errors = 90U,
                .rx_errors = 16U
            }
        };
        uint8_t const expected[24] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x04U, 0x02U, 0x00U, 0x20U,
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x40U, 0x00U, 0x00U, /* data[1]=CAN_ERR_CRTL_ACTIVE */
            0x00U, 0x00U, 0x5AU, 0x10U,
            0x06U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }
}

void test_error_frame_protocol_errors_and_no_crtl_when_state_unchanged (void)
{
    gs_usb_t gs;
    uint8_t out[24];
    uint32_t out_len = 0U;

    gs_usb_init(&gs);
    can_get_status_Stub(stub_can_get_status);
    g_mock_status = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE };
    start_channel_classic(&gs, false);

    /* 六类协议错误在状态未变（保持 ERROR_ACTIVE）时均不得置 CAN_ERR_CRTL。 */
    {
        struct
        {
            can_error_type_t protocol;
            bool             transmitting;
            uint8_t          tec;
            uint8_t          rec;
            uint8_t          expected[20];
        } const cases[] = {
            /* 1. STUFF (RX): can_id=ERR|CNT|BUSERROR|PROT=0x20000288, data[2]=0x04 */
            {
                CAN_ERROR_STUFF, false, 0U, 8U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x04U, 0x00U, 0x00U, 0x00U, 0x00U, 0x08U
                }
            },
            /* 2. STUFF (TX): data[2]=STUFF(0x04)|PROT_TX(0x80)=0x84 */
            {
                CAN_ERROR_STUFF, true, 8U, 0U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x84U, 0x00U, 0x00U, 0x00U, 0x08U, 0x00U
                }
            },
            /* 3. FORM (RX): data[2]=0x02 */
            {
                CAN_ERROR_FORM, false, 0U, 16U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x02U, 0x00U, 0x00U, 0x00U, 0x00U, 0x10U
                }
            },
            /* 4. ACK (TX): can_id=ERR|CNT|BUSERROR|ACK=0x200002A0, data[2..3]=0 */
            {
                CAN_ERROR_ACK, true, 24U, 0U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0xA0U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x18U, 0x00U
                }
            },
            /* 5. BIT_RECESSIVE (TX): data[2]=BIT1(0x10)|PROT_TX(0x80)=0x90 */
            {
                CAN_ERROR_BIT_RECESSIVE, true, 32U, 0U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x90U, 0x00U, 0x00U, 0x00U, 0x20U, 0x00U
                }
            },
            /* 6. BIT_DOMINANT (TX): data[2]=BIT0(0x08)|PROT_TX(0x80)=0x88 */
            {
                CAN_ERROR_BIT_DOMINANT, true, 40U, 0U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x88U, 0x00U, 0x00U, 0x00U, 0x28U, 0x00U
                }
            },
            /* 7. CRC (RX): data[3]=LOC_CRC_SEQ(0x08) */
            {
                CAN_ERROR_CRC, false, 0U, 32U,
                {
                    0xFFU, 0xFFU, 0xFFU, 0xFFU,
                    0x88U, 0x02U, 0x00U, 0x20U,
                    0x08U, 0x00U, 0x00U, 0x00U,
                    0x00U, 0x00U, 0x00U, 0x08U, 0x00U, 0x00U, 0x00U, 0x20U
                }
            }
        };
        size_t i = 0U;

        for (i = 0U; i < (sizeof(cases) / sizeof(cases[0])); i++)
        {
            can_event_t ev = {
                .type  = CAN_EVENT_ERROR,
                .error = {
                    .state        = CAN_STATE_ERROR_ACTIVE,
                    .protocol     = cases[i].protocol,
                    .transmitting = cases[i].transmitting,
                    .tx_errors    = cases[i].tec,
                    .rx_errors    = cases[i].rec
                }
            };

            TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, 20U, &out_len));
            TEST_ASSERT_EQUAL_UINT32(20U, out_len);
            TEST_ASSERT_EQUAL_HEX8_ARRAY(cases[i].expected, out, 20U);
        }
    }

    /*
     * 处于 ERROR_WARNING 状态后，再发生仅有协议错误（状态仍为 ERROR_WARNING）的事件：
     * 1. 首次进入 ERROR_WARNING 同时带 STUFF 错误 -> 带 CAN_ERR_CRTL(0x04) + PROT + BUSERROR；
     * 2. 紧接着仍处于 ERROR_WARNING 的 FORM 错误 -> 绝不得带 CAN_ERR_CRTL（data[1]=0），
     *    否则 Linux gs_update_state() 会重复计数或误把主机状态改回 ERROR_ACTIVE。
     */
    {
        can_event_t ev_enter_warn = {
            .type  = CAN_EVENT_ERROR,
            .error = {
                .state        = CAN_STATE_ERROR_WARNING,
                .protocol     = CAN_ERROR_STUFF,
                .transmitting = true,
                .tx_errors    = 96U,
                .rx_errors    = 0U
            }
        };
        uint8_t const exp_enter_warn[20] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x8CU, 0x02U, 0x00U, 0x20U, /* ERR|CNT|BUSERROR|PROT|CRTL */
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x08U, 0x84U, 0x00U, 0x00U, 0x00U, 0x60U, 0x00U
        };
        can_event_t ev_stay_warn = {
            .type  = CAN_EVENT_ERROR,
            .error = {
                .state        = CAN_STATE_ERROR_WARNING,
                .protocol     = CAN_ERROR_FORM,
                .transmitting = false,
                .tx_errors    = 104U,
                .rx_errors    = 0U
            }
        };
        uint8_t const exp_stay_warn[20] = {
            0xFFU, 0xFFU, 0xFFU, 0xFFU,
            0x88U, 0x02U, 0x00U, 0x20U, /* 无 CAN_ERR_CRTL(bit2) */
            0x08U, 0x00U, 0x00U, 0x00U,
            0x00U, 0x00U, 0x02U, 0x00U, 0x00U, 0x00U, 0x68U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev_enter_warn, out, 20U, &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(exp_enter_warn, out, 20U);

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev_stay_warn, out, 20U, &out_len));
        TEST_ASSERT_EQUAL_HEX8_ARRAY(exp_stay_warn, out, 20U);
    }
}

void test_send_failed_echoes_tag_to_release_host_tx_slot (void)
{
    gs_usb_t gs;
    uint8_t out[80];
    uint32_t out_len = 0U;

    gs_usb_init(&gs);
    can_get_status_Stub(stub_can_get_status);
    g_mock_status = (can_status_t){ .state = CAN_STATE_ERROR_ACTIVE };

    /* 1. 经典单次发送失败：必须原样回送 echo_id = tag。 */
    start_channel_classic(&gs, false);
    {
        can_event_t ev = {
            .type         = CAN_EVENT_SEND_FAILED,
            .tag          = 5U,
            .timestamp_us = 0x12345678U,
            .frame        = {
                .id     = 0x123U,
                .flags  = 0U,
                .length = 2U,
                .data   = { 0xAAU, 0xBBU }
            }
        };
        uint8_t const expected[20] = {
            0x05U, 0x00U, 0x00U, 0x00U, /* echo_id = 5 */
            0x23U, 0x01U, 0x00U, 0x00U, /* can_id = 0x123 */
            0x02U, 0x00U, 0x00U, 0x00U, /* dlc=2 */
            0xAAU, 0xBBU, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U, 0x00U
        };

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_UINT32(20U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }

    /* 2. FD + HW_TIMESTAMP 发送失败：回送 echo_id = tag，80 字节。 */
    start_channel_fd(&gs, true);
    {
        can_event_t ev = {
            .type         = CAN_EVENT_SEND_FAILED,
            .tag          = 9U,
            .timestamp_us = 0xDEADBEEFU,
            .frame        = {
                .id     = 0x456U,
                .flags  = CAN_FRAME_FD | CAN_FRAME_BRS,
                .length = 12U,
                .data   = { 1U, 2U, 3U, 4U, 5U, 6U, 7U, 8U, 9U, 10U, 11U, 12U }
            }
        };
        uint8_t expected[80];
        memset(expected, 0, sizeof(expected));
        expected[0]  = 0x09U; /* echo_id = 9 */
        expected[4]  = 0x56U;
        expected[5]  = 0x04U;
        expected[8]  = 9U;    /* DLC 9 -> 12B */
        expected[10] = 0x06U; /* FD | BRS */
        memcpy(&expected[12], ev.frame.data, 12U);
        expected[76] = 0xEFU;
        expected[77] = 0xBEU;
        expected[78] = 0xADU;
        expected[79] = 0xDEU;

        TEST_ASSERT_TRUE(gs_usb_encode_event(&gs, &ev, out, sizeof(out), &out_len));
        TEST_ASSERT_EQUAL_UINT32(80U, out_len);
        TEST_ASSERT_EQUAL_HEX8_ARRAY(expected, out, sizeof(expected));
    }
}

void test_listen_mode_rejects_valid_tx_without_retry_and_releases_an_identified_echo (void)
{
    gs_usb_t gs;
    gs_usb_init(&gs);
    start_channel_classic(&gs, false);
    usb_control_request_t const setup = make_ctrl_req(BREQ_MODE, 0U, 8U, false);
    uint8_t mode_payload[8] = { 1U, 0U, 0U, 0U, 1U };
    can_config_t expected = EXPECTED_CLASSIC_CFG;
    expected.modes = CAN_MODE_LISTEN_ONLY;
    can_capabilities_ExpectAndReturn(&FULL_CAPS);
    TEST_ASSERT_TRUE(gs_usb_on_control(&gs, &setup, mode_payload, NULL));
    can_start_ExpectAndReturn(&expected, true);
    gs_usb_process_control(&gs);

    uint8_t frame[GS_USB_FRAME_LEN_CLASSIC] = { 7U, 0U, 0U, 0U, 0x12U };
    TEST_ASSERT_EQUAL_INT(GS_USB_TX_REJECTED, gs_usb_submit_host_frame(&gs, frame, sizeof(frame)));
    TEST_ASSERT_EQUAL_UINT32(1U, gs_usb_rejected_frame_count(&gs));

    uint8_t out[GS_USB_FRAME_LEN_CLASSIC];
    uint32_t out_len = 0U;
    can_timestamp_us_ExpectAndReturn(1U);
    can_get_status_Stub(stub_can_get_status);
    TEST_ASSERT_TRUE(gs_usb_encode_rejected_echo(&gs, frame, sizeof(frame), out, sizeof(out), &out_len));
    TEST_ASSERT_EQUAL_UINT32(sizeof(out), out_len);
    uint8_t const empty_echo[GS_USB_FRAME_LEN_CLASSIC] = { 7U };
    TEST_ASSERT_EQUAL_HEX8_ARRAY(empty_echo, out, sizeof(out));

    TEST_ASSERT_FALSE(gs_usb_encode_rejected_echo(&gs, frame, 11U, out, sizeof(out), &out_len));
    frame[9] = 1U;
    TEST_ASSERT_FALSE(gs_usb_encode_rejected_echo(&gs, frame, sizeof(frame), out, sizeof(out), &out_len));
    frame[9] = 0U;
    memset(frame, 0xFF, 4U);
    TEST_ASSERT_FALSE(gs_usb_encode_rejected_echo(&gs, frame, sizeof(frame), out, sizeof(out), &out_len));
}

/*** end of file ***/
