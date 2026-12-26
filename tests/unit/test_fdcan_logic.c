#include "unity.h"

#include "fdcan_logic.h"

static fdcan_ring_t s_ring;
static can_config_t const NORMAL = {
    .nominal = { .prop_seg = 6U, .phase_seg1 = 6U, .phase_seg2 = 3U, .sjw = 1U, .brp = 3U },
};

void setUp(void)
{
    fdcan_ring_reset(&s_ring);
}

void tearDown(void)
{
}

static void push_event(can_event_type_t type, uint32_t tag, uint32_t limit)
{
    can_event_t * const p_event = fdcan_ring_claim(&s_ring, limit);
    TEST_ASSERT_NOT_NULL(p_event);
    p_event->type = type;
    p_event->tag = tag;
    fdcan_ring_publish(&s_ring);
}

void test_receive_flood_leaves_three_completions_and_seven_state_changes(void)
{
    TEST_ASSERT_EQUAL_UINT32(118U, FDCAN_ORDINARY_LIMIT);
    for (uint32_t tag = 0U; tag < FDCAN_ORDINARY_LIMIT; ++tag)
    {
        push_event(CAN_EVENT_RECEIVED, tag, FDCAN_ORDINARY_LIMIT);
    }
    TEST_ASSERT_NULL(fdcan_ring_claim(&s_ring, FDCAN_ORDINARY_LIMIT));
    TEST_ASSERT_TRUE(fdcan_ring_can_reserve_tx(&s_ring, FDCAN_TX_SLOTS - 1U));
    TEST_ASSERT_FALSE(fdcan_ring_can_reserve_tx(&s_ring, FDCAN_TX_SLOTS));

    for (uint32_t state = 0U; state < 7U; ++state)
    {
        push_event(CAN_EVENT_ERROR, state, FDCAN_EVENT_CAPACITY - FDCAN_TX_SLOTS);
    }
    TEST_ASSERT_NULL(fdcan_ring_claim(&s_ring, FDCAN_EVENT_CAPACITY - FDCAN_TX_SLOTS));
    for (uint32_t tag = 0U; tag < FDCAN_TX_SLOTS; ++tag)
    {
        push_event(CAN_EVENT_SENT, tag + 1000U, FDCAN_EVENT_CAPACITY);
    }
    TEST_ASSERT_NULL(fdcan_ring_claim(&s_ring, FDCAN_EVENT_CAPACITY));

    can_event_t event;
    for (uint32_t tag = 0U; tag < FDCAN_ORDINARY_LIMIT; ++tag)
    {
        TEST_ASSERT_TRUE(fdcan_ring_pop(&s_ring, &event));
        TEST_ASSERT_EQUAL(CAN_EVENT_RECEIVED, event.type);
        TEST_ASSERT_EQUAL_UINT32(tag, event.tag);
    }
    for (uint32_t state = 0U; state < 7U; ++state)
    {
        TEST_ASSERT_TRUE(fdcan_ring_pop(&s_ring, &event));
        TEST_ASSERT_EQUAL(CAN_EVENT_ERROR, event.type);
        TEST_ASSERT_EQUAL_UINT32(state, event.tag);
    }
    for (uint32_t tag = 0U; tag < FDCAN_TX_SLOTS; ++tag)
    {
        TEST_ASSERT_TRUE(fdcan_ring_pop(&s_ring, &event));
        TEST_ASSERT_EQUAL(CAN_EVENT_SENT, event.type);
        TEST_ASSERT_EQUAL_UINT32(tag + 1000U, event.tag);
    }
    TEST_ASSERT_FALSE(fdcan_ring_pop(&s_ring, &event));
    TEST_ASSERT_EQUAL_UINT32(1002U, event.tag);
}

void test_ring_publication_wrap_and_reset(void)
{
    atomic_store(&s_ring.head, UINT32_MAX);
    atomic_store(&s_ring.tail, UINT32_MAX);
    can_event_t * const p_slot = fdcan_ring_claim(&s_ring, FDCAN_EVENT_CAPACITY);
    TEST_ASSERT_NOT_NULL(p_slot);
    p_slot->tag = 7U;
    can_event_t event = { .tag = 5U };
    TEST_ASSERT_FALSE(fdcan_ring_pop(&s_ring, &event));
    TEST_ASSERT_EQUAL_UINT32(5U, event.tag);

    fdcan_ring_publish(&s_ring);
    push_event(CAN_EVENT_SENT, 8U, FDCAN_EVENT_CAPACITY);
    TEST_ASSERT_TRUE(fdcan_ring_pop(&s_ring, &event));
    TEST_ASSERT_EQUAL_UINT32(7U, event.tag);
    TEST_ASSERT_TRUE(fdcan_ring_pop(&s_ring, &event));
    TEST_ASSERT_EQUAL_UINT32(8U, event.tag);

    push_event(CAN_EVENT_SENT, 9U, FDCAN_EVENT_CAPACITY);
    fdcan_ring_reset(&s_ring);
    TEST_ASSERT_FALSE(fdcan_ring_pop(&s_ring, &event));
}

void test_nominal_timing_rejects_impossible_fields_rates_and_modes(void)
{
    can_config_t config = NORMAL;
    uint32_t tdco = UINT32_MAX;
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_EQUAL_UINT32(0U, tdco);
    config.nominal.brp = 150U; /* 20 kbit/s */
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    config.nominal.brp = 151U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
    config.nominal.brp = 2U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));

    config = NORMAL;
    config.nominal.prop_seg = UINT32_MAX;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
    config = NORMAL;
    config.nominal.sjw = 4U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));

    config = NORMAL;
    config.modes = CAN_MODE_LISTEN_ONLY | CAN_MODE_LOOPBACK;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
    config.modes = 0x80000000U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_FALSE(fdcan_validate_config(NULL, &tdco));
}

void test_data_timing_compensates_only_above_one_megabit(void)
{
    can_config_t config = NORMAL;
    config.modes = CAN_MODE_FD;
    uint32_t tdco = UINT32_MAX;

    config.data = (can_timing_t){ .prop_seg = 15U, .phase_seg1 = 16U, .phase_seg2 = 16U, .sjw = 1U, .brp = 1U };
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_EQUAL_UINT32(0U, tdco);

    config.data = (can_timing_t){ .prop_seg = 3U, .phase_seg1 = 5U, .phase_seg2 = 3U, .sjw = 1U, .brp = 2U };
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_EQUAL_UINT32(18U, tdco);
    config.data.brp = 1U;
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_EQUAL_UINT32(9U, tdco);
    config.data.brp = 3U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
    config.data.brp = 5U;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));

    config.data = (can_timing_t){ .prop_seg = 1U, .phase_seg1 = 2U, .phase_seg2 = 2U, .sjw = 1U, .brp = 1U };
    TEST_ASSERT_TRUE(fdcan_validate_config(&config, &tdco));
    TEST_ASSERT_EQUAL_UINT32(4U, tdco);
    --config.data.phase_seg2;
    TEST_ASSERT_FALSE(fdcan_validate_config(&config, &tdco));
}

void test_fd_dlc_requires_a_representable_payload_and_legal_flags(void)
{
    static const uint8_t sizes[] = { 0U, 1U, 2U, 3U, 4U, 5U, 6U, 7U, 8U, 12U, 16U, 20U, 24U, 32U, 48U, 64U };
    can_frame_t frame = { .id = 0x123U, .flags = CAN_FRAME_FD | CAN_FRAME_BRS };
    uint32_t dlc;
    for (uint32_t code = 0U; code < sizeof(sizes); ++code)
    {
        frame.length = sizes[code];
        TEST_ASSERT_TRUE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
        TEST_ASSERT_EQUAL_UINT32(code, dlc);
    }
    frame.length = 63U;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    frame.length = 65U;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    frame.length = 8U;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, 0U, &dlc));
    frame.flags |= CAN_FRAME_REMOTE;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    frame.flags = CAN_FRAME_BRS;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    frame.flags = 0U;
    frame.id = 0x800U;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    frame.flags = CAN_FRAME_EXTENDED;
    frame.id = 0x20000000U;
    TEST_ASSERT_FALSE(fdcan_tx_dlc(&frame, CAN_MODE_FD, &dlc));
    TEST_ASSERT_FALSE(fdcan_tx_dlc(NULL, CAN_MODE_FD, &dlc));
}

void test_encode_matches_st_message_ram_layout(void)
{
    uint32_t element[FDCAN_FRAME_WORDS] = { 0U };
    can_frame_t frame = { .id = 0x321U, .length = 5U, .data = { 0xCD, 0x89, 0x12, 0xAB, 0xEF } };
    fdcan_encode_frame(element, &frame, 5U, 0x2AU);
    TEST_ASSERT_EQUAL_HEX32(0x0C840000U, element[0]);
    TEST_ASSERT_EQUAL_HEX32(0x2A850000U, element[1]);
    TEST_ASSERT_EQUAL_HEX32(0xAB1289CDU, element[2]);
    TEST_ASSERT_EQUAL_HEX32(0x000000EFU, element[3]);

    frame.flags = CAN_FRAME_EXTENDED | CAN_FRAME_REMOTE;
    frame.id = 0x15555555U;
    fdcan_encode_frame(element, &frame, 5U, 0x3BU);
    TEST_ASSERT_EQUAL_HEX32(0x75555555U, element[0]);
    TEST_ASSERT_EQUAL_HEX32(0x3B850000U, element[1]);
    TEST_ASSERT_EQUAL_HEX32(0xAB1289CDU, element[2]);
}

void test_decode_classic_remote_and_fd_payload_end(void)
{
    uint32_t element[FDCAN_FRAME_WORDS] = { 0x321C0000U, 0x000F9876U };
    can_frame_t frame = { .data = { 0xAA } };
    TEST_ASSERT_EQUAL_HEX16(0x9876U, fdcan_decode_frame(element, &frame));
    TEST_ASSERT_EQUAL_HEX32(0x487U, frame.id);
    TEST_ASSERT_EQUAL_UINT8(CAN_FRAME_REMOTE, frame.flags);
    TEST_ASSERT_EQUAL_UINT8(8U, frame.length);
    TEST_ASSERT_EQUAL_HEX8(0xAAU, frame.data[0]);

    element[0] = 0U;
    element[1] = 0x00030000U;
    element[2] = 0x44030201U;
    frame.data[3] = 0x5AU;
    (void)fdcan_decode_frame(element, &frame);
    TEST_ASSERT_EQUAL_UINT8(3U, frame.length);
    TEST_ASSERT_EQUAL_HEX8(0x03U, frame.data[2]);
    TEST_ASSERT_EQUAL_HEX8(0x5AU, frame.data[3]);

    element[0] = 0xC0123456U;
    element[1] = 0x003F0001U;
    element[2] = 0x04030201U;
    element[17] = 0x44332211U;
    TEST_ASSERT_EQUAL_HEX16(0x0001U, fdcan_decode_frame(element, &frame));
    TEST_ASSERT_EQUAL_HEX32(0x123456U, frame.id);
    TEST_ASSERT_EQUAL_UINT8(CAN_FRAME_EXTENDED | CAN_FRAME_FD | CAN_FRAME_BRS | CAN_FRAME_ESI, frame.flags);
    TEST_ASSERT_EQUAL_UINT8(64U, frame.length);
    TEST_ASSERT_EQUAL_HEX8(0x01U, frame.data[0]);
    TEST_ASSERT_EQUAL_HEX8(0x04U, frame.data[3]);
    TEST_ASSERT_EQUAL_HEX8(0x11U, frame.data[60]);
    TEST_ASSERT_EQUAL_HEX8(0x44U, frame.data[63]);
}

void test_timestamp_extends_across_hardware_and_api_wrap(void)
{
    TEST_ASSERT_EQUAL_HEX32(0x00250006U, fdcan_extend_timestamp(0x0025000AU, 0x0006U));
    TEST_ASSERT_EQUAL_HEX32(0x0024FFF5U, fdcan_extend_timestamp(0x0025000AU, 0xFFF5U));
    TEST_ASSERT_EQUAL_HEX32(0xFFFFFFF5U, fdcan_extend_timestamp(0x0000000AU, 0xFFF5U));
    TEST_ASSERT_EQUAL_HEX32(0xFFFFFFFFU, fdcan_extend_timestamp(0xFFFFFFFFU, 0xFFFFU));
}

void test_error_code_and_one_shot_cancellation_distinguish_nonfailures(void)
{
    static const can_error_type_t codes[] = {
        CAN_ERROR_NONE, CAN_ERROR_STUFF, CAN_ERROR_FORM, CAN_ERROR_ACK,
        CAN_ERROR_BIT_RECESSIVE, CAN_ERROR_BIT_DOMINANT, CAN_ERROR_CRC, CAN_ERROR_NONE
    };
    for (uint32_t code = 0U; code < (sizeof(codes) / sizeof(codes[0])); ++code)
    {
        TEST_ASSERT_EQUAL(codes[code], fdcan_decode_lec(code));
    }
    TEST_ASSERT_EQUAL_HEX32(0x02U, fdcan_dar_failed(0x01U, 0x07U, 0x04U));
    TEST_ASSERT_EQUAL_HEX32(0x04U, fdcan_dar_failed(0x00U, 0x06U, 0x03U));
    TEST_ASSERT_EQUAL_HEX32(0x00U, fdcan_dar_failed(0x00U, 0x05U, 0x05U));
}
