#include "unity.h"

#include "can_diag.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* 500 kbit/s 标称（tq=16, brp=6 -> 96 周期/位）+ 2 Mbit/s 数据（tq=12, brp=2 -> 24 周期/位）@ 48 MHz。 */
static can_config_t const CFG_500K_2M_FD = {
    .modes   = CAN_MODE_FD,
    .nominal = { .prop_seg = 6U, .phase_seg1 = 7U, .phase_seg2 = 2U, .sjw = 1U, .brp = 6U },
    .data    = { .prop_seg = 4U, .phase_seg1 = 5U, .phase_seg2 = 2U, .sjw = 1U, .brp = 2U }
};

/* 1 Mbit/s 经典（tq=16, brp=3 -> 48 周期/位）@ 48 MHz。 */
static can_config_t const CFG_1M_CLASSIC = {
    .modes   = 0U,
    .nominal = { .prop_seg = 6U, .phase_seg1 = 7U, .phase_seg2 = 2U, .sjw = 1U, .brp = 3U },
    .data    = { 0U, 0U, 0U, 0U, 0U }
};

void setUp (void)
{
}

void tearDown (void)
{
}

static can_event_t
make_frame_event (can_event_type_t type, uint8_t flags, uint8_t length, uint32_t ts_us)
{
    can_event_t ev;

    memset(&ev, 0, sizeof(ev));
    ev.type         = type;
    ev.timestamp_us = ts_us;
    ev.frame.id     = 0x123U;
    ev.frame.flags  = flags;
    ev.frame.length = length;
    return ev;
}

void test_frame_bit_lengths_match_iso_11898_1_hand_constants (void)
{
    struct
    {
        uint8_t  flags;
        uint8_t  length;
        uint32_t exp_nom;
        uint32_t exp_data;
    } const cases[] = {
        /* 经典标准数据帧：47 + 8*N */
        { 0U, 0U, 47U, 0U },
        { 0U, 8U, 111U, 0U },
        /* 经典标准远程帧：无数据段，恒 47 位 */
        { CAN_FRAME_REMOTE, 0U, 47U, 0U },
        { CAN_FRAME_REMOTE, 8U, 47U, 0U },
        /* 经典扩展数据帧：67 + 8*N */
        { CAN_FRAME_EXTENDED, 0U, 67U, 0U },
        { CAN_FRAME_EXTENDED, 8U, 131U, 0U },
        /* 经典扩展远程帧：恒 67 位 */
        { CAN_FRAME_EXTENDED | CAN_FRAME_REMOTE, 8U, 67U, 0U },
        /* FD 标准无 BRS：<=16B (CRC17+6FSB -> 62+8*N)，>16B (CRC21+7FSB -> 67+8*N) */
        { CAN_FRAME_FD, 0U, 62U, 0U },
        { CAN_FRAME_FD, 8U, 126U, 0U },
        { CAN_FRAME_FD, 16U, 190U, 0U },
        { CAN_FRAME_FD, 20U, 227U, 0U },
        { CAN_FRAME_FD, 64U, 579U, 0U },
        /* FD 标准含 BRS：标称 29 位，数据 <=16B: 33+8*N，>16B: 38+8*N */
        { CAN_FRAME_FD | CAN_FRAME_BRS, 0U, 29U, 33U },
        { CAN_FRAME_FD | CAN_FRAME_BRS, 8U, 29U, 97U },
        { CAN_FRAME_FD | CAN_FRAME_BRS, 16U, 29U, 161U },
        { CAN_FRAME_FD | CAN_FRAME_BRS, 20U, 29U, 198U },
        { CAN_FRAME_FD | CAN_FRAME_BRS, 64U, 29U, 550U },
        /* FD 扩展无 BRS：<=16B: 81+8*N，>16B: 86+8*N */
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED, 0U, 81U, 0U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED, 16U, 209U, 0U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED, 20U, 246U, 0U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED, 64U, 598U, 0U },
        /* FD 扩展含 BRS：标称 48 位 */
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED | CAN_FRAME_BRS, 0U, 48U, 33U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED | CAN_FRAME_BRS, 16U, 48U, 161U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED | CAN_FRAME_BRS, 20U, 48U, 198U },
        { CAN_FRAME_FD | CAN_FRAME_EXTENDED | CAN_FRAME_BRS, 64U, 48U, 550U }
    };
    size_t i = 0U;

    for (i = 0U; i < (sizeof(cases) / sizeof(cases[0])); i++)
    {
        can_frame_t frame;
        uint32_t nom  = 0xFFFFFFFFU;
        uint32_t data = 0xFFFFFFFFU;

        memset(&frame, 0, sizeof(frame));
        frame.flags  = cases[i].flags;
        frame.length = cases[i].length;

        can_diag_frame_bits(&frame, &nom, &data);
        TEST_ASSERT_EQUAL_UINT32(cases[i].exp_nom, nom);
        TEST_ASSERT_EQUAL_UINT32(cases[i].exp_data, data);
    }

    /* NULL 防护。 */
    {
        uint32_t nom  = 123U;
        uint32_t data = 456U;
        can_diag_frame_bits(NULL, &nom, &data);
        TEST_ASSERT_EQUAL_UINT32(0U, nom);
        TEST_ASSERT_EQUAL_UINT32(0U, data);
    }
}

void test_bus_load_classic_and_fd_brs_dual_rate_exact_permille (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    uint32_t i = 0U;

    /* 1. 经典 500 kbit/s @ 48 MHz：1000 帧/秒 8B 标准帧(111 位) -> 111000/500000 = 222‰。 */
    can_diag_init(&diag);
    can_diag_reset(&diag, &CFG_500K_2M_FD, 48000000U, 0U);

    for (i = 0U; i < 1000U; i++)
    {
        can_event_t ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, i * 1000U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 999000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(222U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_frames);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.tx_fps);

    /* 在 1.000 s 边界查询，稳态无锯齿跌落，仍精确为 222‰ 与 1000 fps。 */
    can_diag_get_stats(&diag, 1000000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(222U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_fps);

    /* 2. FD BRS=1（500k/2M @ 48 MHz）：64B 标准帧 = 29*96 + 550*24 = 15984 周期/帧。
     *    1000 帧/秒 -> 15984000 / 48000000 = 333‰。 */
    can_diag_reset(&diag, &CFG_500K_2M_FD, 48000000U, 0U);

    for (i = 0U; i < 1000U; i++)
    {
        can_event_t ev = make_frame_event(CAN_EVENT_SENT,
                                          CAN_FRAME_FD | CAN_FRAME_BRS,
                                          64U,
                                          i * 1000U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 999000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(333U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_frames);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.tx_fps);

    /* 3. 同帧无 BRS（全按 500 kbit/s，579 位 * 96 = 55584 周期/帧）：
     *    500 帧/秒 -> 27792000 / 48000000 = 579‰。 */
    can_diag_reset(&diag, &CFG_500K_2M_FD, 48000000U, 0U);

    for (i = 0U; i < 500U; i++)
    {
        can_event_t ev = make_frame_event(CAN_EVENT_SENT,
                                          CAN_FRAME_FD,
                                          64U,
                                          i * 2000U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 998000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(579U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(500U, stats.tx_fps);
}

void test_loopback_mode_does_not_double_count_bus_load (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    can_config_t lb_cfg = CFG_500K_2M_FD;
    uint32_t i = 0U;

    lb_cfg.modes |= CAN_MODE_LOOPBACK;
    can_diag_reset(&diag, &lb_cfg, 48000000U, 0U);

    /* 每帧在回环模式下产生 SENT + RECEIVED 两个事件，负载只能按 1 次计算（222‰，非 444‰）。 */
    for (i = 0U; i < 1000U; i++)
    {
        can_event_t tx_ev = make_frame_event(CAN_EVENT_SENT, 0U, 8U, i * 1000U);
        can_event_t rx_ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, i * 1000U);
        can_diag_on_event(&diag, &tx_ev);
        can_diag_on_event(&diag, &rx_ev);
    }

    /* SEND_FAILED 与 ERROR 不计入收发帧数和总线负载。 */
    {
        can_event_t fail_ev = make_frame_event(CAN_EVENT_SEND_FAILED, 0U, 8U, 999500U);
        can_event_t err_ev;
        memset(&err_ev, 0, sizeof(err_ev));
        err_ev.type         = CAN_EVENT_ERROR;
        err_ev.timestamp_us = 999600U;

        can_diag_on_event(&diag, &fail_ev);
        can_diag_on_event(&diag, &err_ev);
    }

    can_diag_get_stats(&diag, 999900U, &stats);
    TEST_ASSERT_EQUAL_UINT16(222U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.tx_frames);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_frames);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.tx_fps);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_fps);
}

void test_idle_window_decays_to_zero_while_keeping_totals (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    uint32_t i = 0U;

    can_diag_reset(&diag, &CFG_500K_2M_FD, 48000000U, 10000U);

    /* 在 t=10ms 突发 500 帧 8B 标准帧 -> 111‰，500 fps。 */
    for (i = 0U; i < 500U; i++)
    {
        can_event_t ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, 10000U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 510000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(111U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(500U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(500U, stats.rx_frames);

    /* 1.05 s 后最旧桶衰减至一半。 */
    can_diag_get_stats(&diag, 1060000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(55U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(250U, stats.rx_fps);

    /* 无流量超过 1.1 s 后窗口完全归零，累计帧数保持 500。 */
    can_diag_get_stats(&diag, 1110000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(500U, stats.rx_frames);

    /* 长时间无流量（10 分钟）后仍为 0。 */
    can_diag_get_stats(&diag, 600010000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(500U, stats.rx_frames);
}

void test_uint32_timestamp_wraparound (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    uint32_t const start_us = 0xFFFF0000U;
    uint32_t i = 0U;

    can_diag_reset(&diag, &CFG_500K_2M_FD, 48000000U, start_us);

    /* 跨越 0xFFFFFFFF -> 0x00000000 均匀注入 1000 帧（每 1 ms 一帧）。 */
    for (i = 0U; i < 1000U; i++)
    {
        uint32_t ts = start_us + (i * 1000U);
        can_event_t ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, ts);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, start_us + 999000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(222U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_frames);

    /* 跨越回绕后静默 2 秒 -> 归零。 */
    can_diag_get_stats(&diag, start_us + 3000000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(1000U, stats.rx_frames);
}

void test_near_and_above_100_percent_load_no_overflow (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    uint32_t i = 0U;

    /* 1 Mbit/s 经典空标准帧（47 位）：21276 帧 = 999972 位 -> 999‰；第 21277 帧 -> 1000‰。 */
    can_diag_reset(&diag, &CFG_1M_CLASSIC, 48000000U, 0U);

    for (i = 0U; i < 21276U; i++)
    {
        can_event_t ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 0U, i * 47U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 999972U, &stats);
    TEST_ASSERT_EQUAL_UINT16(999U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(21276U, stats.rx_fps);

    {
        can_event_t ev = make_frame_event(CAN_EVENT_RECEIVED, 0U, 0U, 999990U);
        can_diag_on_event(&diag, &ev);
    }

    can_diag_get_stats(&diag, 999990U, &stats);
    TEST_ASSERT_EQUAL_UINT16(1000U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(21277U, stats.rx_fps);

    /* 极端最大 clock_hz=UINT32_MAX 与超 100% 合成流量，饱和封顶为 1000‰ 且无溢出。 */
    {
        can_config_t extreme_cfg = {
            .modes   = 0U,
            .nominal = { .prop_seg = 0xFFFFFFFFU, .phase_seg1 = 0xFFFFFFFFU,
                         .phase_seg2 = 0xFFFFFFFFU, .sjw = 1U, .brp = 0xFFFFFFFFU },
            .data    = { 0U, 0U, 0U, 0U, 0U }
        };
        can_event_t ev = make_frame_event(CAN_EVENT_SENT, 0U, 8U, 0U);

        can_diag_reset(&diag, &extreme_cfg, UINT32_MAX, 0U);
        can_diag_on_event(&diag, &ev);
        can_diag_on_event(&diag, &ev);
        can_diag_get_stats(&diag, 50000U, &stats);
        TEST_ASSERT_EQUAL_UINT16(1000U, stats.bus_load_permille);
        TEST_ASSERT_EQUAL_UINT32(2U, stats.tx_frames);
        TEST_ASSERT_EQUAL_UINT32(2U, stats.tx_fps);
    }

    /* 停止或未配置时返回全零。 */
    can_diag_stop(&diag);
    can_diag_get_stats(&diag, 60000U, &stats);
    TEST_ASSERT_EQUAL_UINT16(0U, stats.bus_load_permille);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.rx_fps);
    TEST_ASSERT_EQUAL_UINT32(0U, stats.tx_fps);
}

void test_event_delayed_by_usb_does_not_reset_the_active_window (void)
{
    can_diag_t diag;
    can_diag_stats_t stats;
    can_diag_reset(&diag, &CFG_1M_CLASSIC, 48000000U, 0U);
    can_event_t const recent = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, 2000000U);
    can_event_t const stale = make_frame_event(CAN_EVENT_RECEIVED, 0U, 8U, 100000U);
    can_diag_on_event(&diag, &recent);
    can_diag_on_event(&diag, &stale);
    can_diag_get_stats(&diag, 2001000U, &stats);
    TEST_ASSERT_EQUAL_UINT32(2U, stats.rx_frames);
    TEST_ASSERT_EQUAL_UINT32(1U, stats.rx_fps);
}

/*** end of file ***/
