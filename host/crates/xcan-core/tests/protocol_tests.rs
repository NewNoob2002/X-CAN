//! Integration tests for `xcan-core` pure protocol codecs, state machines, and stream utilities.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};
use xcan_core::maintenance::{ConfigPatch, flash, open_selected, select_app, switch_mode};
use xcan_core::protocol::boot::{
    self, APP_CAPACITY, BLOCK_SIZE, BOOT_CONFIG_LEN, BOOT_INFO_LEN, BOOT_STATUS_LEN, BootClient,
    HEADER_SIZE, IMAGE_MAGIC,
};
use xcan_core::protocol::control::{
    self, APP_INFO_LEN, APP_STATUS_LEN, CAN_DIAG_LEN, COUNT_MAX, ControlClient, DELAY_MAX_NS,
    INJECT_STATUS_LEN, UNLOCK_MAGIC, WIDTH_MAX_NS, WIDTH_MIN_NS,
};
use xcan_core::protocol::gs_usb::{
    self, CAN_EFF_FLAG, CAN_ERR_FLAG, CAN_RTR_FLAG, ECHO_ID_RX, FEATURE_BERR_REPORTING,
    FEATURE_BT_CONST_EXT, FEATURE_FD, FEATURE_GET_STATE, FEATURE_HW_TIMESTAMP, FEATURE_LISTEN_ONLY,
    FEATURE_LOOP_BACK, FEATURE_ONE_SHOT, FLAG_BRS, FLAG_ESI, FLAG_FD, FLAG_OVERFLOW,
    FRAME_LEN_CLASSIC, FRAME_LEN_CLASSIC_TS, FRAME_LEN_FD, FRAME_LEN_FD_TS, MODE_RESET, MODE_START,
    XCAN_DATA_LIMITS, XCAN_FDCAN_CLOCK_HZ, XCAN_NOMINAL_LIMITS,
};
use xcan_core::stream::{
    CSV_HEADER, FrameFilter, FrameRing, StreamStats, format_csv_line, format_jsonl_line,
    parse_csv_line, parse_jsonl_line,
};
use xcan_core::transport::{ControlTransport, usb_ids};
use xcan_core::{
    AppCapabilities, AppInfo, AppStatus, BootConfig, BootInfo, BootStatus, BootUpdateState,
    CanBitTiming, CanDiag, CanFrame, CanModeFlags, CanState, DeviceDescriptor, DeviceDiscovery,
    DeviceMode, FrameDirection, InjectLockReason, InjectMode, InjectStartRequest, InjectState,
    InjectStatus, Result, XcanError,
};

// ============================================================================
// Wire-protocol byte vector tests (aligned with firmware C unit tests)
// ============================================================================

#[test]
fn control_wire_vectors_match_firmware_unit_tests() {
    // Matches `tests/unit/test_ctrl_proto.c::EXPECTED_INFO`.
    let expected_info: [u8; 24] = [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x01, 0x03, 0x07, 0x00, 0x00, 0x00, 0x11, 0x22, 0x33,
        0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC,
    ];
    let info = control::decode_app_info(&expected_info).unwrap();
    assert_eq!(
        info,
        AppInfo {
            protocol_version: 1,
            fw_major: 0,
            fw_minor: 2,
            fw_patch: 1,
            hw_revision: 3,
            capabilities: AppCapabilities(
                AppCapabilities::ENTER_BOOT | AppCapabilities::INJECT | AppCapabilities::CAN_DIAG
            ),
            device_id: [
                0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC
            ],
        }
    );
    assert!(info.capabilities.supports_enter_boot());
    assert!(info.capabilities.supports_inject());
    assert!(info.capabilities.supports_can_diag());

    // Trailing forward-compatible extension bytes must be ignored.
    let mut extended_info = expected_info.to_vec();
    extended_info.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    assert_eq!(control::decode_app_info(&extended_info).unwrap(), info);

    // Wrong protocol version rejected.
    let mut bad_ver = expected_info;
    bad_ver[0] = 2;
    assert!(matches!(
        control::decode_app_info(&bad_ver),
        Err(XcanError::Protocol(_))
    ));

    // Matches `tests/unit/test_ctrl_proto.c::EXPECTED_STATUS`.
    let expected_status: [u8; 20] = [
        0x78, 0x56, 0x34, 0x12, 0x01, 0x01, 0x02, 0x00, 0x02, 0x01, 0x00, 0x00, 0x04, 0x03, 0x00,
        0x00, 0x06, 0x05, 0x00, 0x00,
    ];
    let status = control::decode_app_status(&expected_status).unwrap();
    assert_eq!(
        status,
        AppStatus {
            uptime_ms: 0x1234_5678,
            termination_on: true,
            clock_fault: true,
            can_state: CanState::ErrorPassive,
            can_rx_dropped: 0x0102,
            usb_rx_rejected: 0x0304,
            log_dropped: 0x0506,
        }
    );

    // Matches `tests/unit/test_ctrl_proto.c::EXPECTED_CAN_DIAG`.
    let expected_diag: [u8; 64] = [
        0x01, 0x00, 0xBC, 0x02, 0x60, 0x00, 0x00, 0x00, 0x12, 0x00, 0x00, 0x00, 0x04, 0x03, 0x02,
        0x01, 0x08, 0x07, 0x06, 0x05, 0x0C, 0x0B, 0x0A, 0x09, 0x14, 0x13, 0x12, 0x11, 0x24, 0x23,
        0x22, 0x21, 0x34, 0x33, 0x32, 0x31, 0x44, 0x43, 0x42, 0x41, 0x54, 0x53, 0x52, 0x51, 0x64,
        0x63, 0x62, 0x61, 0x74, 0x73, 0x72, 0x71, 0x84, 0x83, 0x82, 0x81, 0x34, 0x12, 0x00, 0x00,
        0x78, 0x56, 0x00, 0x00,
    ];
    let diag = control::decode_can_diag(&expected_diag).unwrap();
    assert_eq!(
        diag,
        CanDiag {
            can_state: CanState::ErrorWarning,
            bus_load_permille: 700,
            tx_errors: 96,
            rx_errors: 18,
            rx_dropped: 0x0102_0304,
            tx_failed: 0x0506_0708,
            bus_off_count: 0x090A_0B0C,
            err_stuff: 0x1112_1314,
            err_form: 0x2122_2324,
            err_ack: 0x3132_3334,
            err_bit_recessive: 0x4142_4344,
            err_bit_dominant: 0x5152_5354,
            err_crc: 0x6162_6364,
            rx_frames: 0x7172_7374,
            tx_frames: 0x8182_8384,
            rx_fps: 0x1234,
            tx_fps: 0x5678,
        }
    );

    // Truncated prefixes must all fail cleanly.
    for len in [0usize, 1, 12, APP_INFO_LEN - 1] {
        assert!(control::decode_app_info(&expected_info[..len]).is_err());
    }
    for len in [0usize, 1, 10, APP_STATUS_LEN - 1] {
        assert!(control::decode_app_status(&expected_status[..len]).is_err());
    }
    for len in [0usize, 1, 32, CAN_DIAG_LEN - 1] {
        assert!(control::decode_can_diag(&expected_diag[..len]).is_err());
    }
}

#[test]
fn control_inject_wire_vectors_and_status_decode() {
    assert_eq!(control::encode_inject_unlock(), UNLOCK_MAGIC.to_le_bytes());
    assert_eq!(&control::encode_inject_unlock(), b"UNLK");

    let start_imm = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };
    assert_eq!(
        control::encode_inject_start(&start_imm).unwrap(),
        [
            0x00, 0x00, 0x01, 0x00, 0xC4, 0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ]
    );

    let start_sync = InjectStartRequest {
        mode: InjectMode::FrameSync,
        count: COUNT_MAX,
        width_ns: WIDTH_MAX_NS,
        delay_ns: DELAY_MAX_NS,
    };
    let wire_sync = control::encode_inject_start(&start_sync).unwrap();
    assert_eq!(wire_sync[0], 1);
    assert_eq!(wire_sync[1], 0);
    assert_eq!(u16::from_le_bytes([wire_sync[2], wire_sync[3]]), 256);
    assert_eq!(
        u32::from_le_bytes(wire_sync[4..8].try_into().unwrap()),
        500_000
    );
    assert_eq!(
        u32::from_le_bytes(wire_sync[8..12].try_into().unwrap()),
        10_000_000
    );
    assert_eq!(&wire_sync[12..16], &[0, 0, 0, 0]);

    let mut inject_status_bytes = [0u8; INJECT_STATUS_LEN];
    inject_status_bytes[0] = 2; // Running
    inject_status_bytes[1] = 4; // DriverRejected
    inject_status_bytes[2..4].copy_from_slice(&5u16.to_le_bytes());
    inject_status_bytes[4..8].copy_from_slice(&4_200u32.to_le_bytes());
    inject_status_bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
    inject_status_bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
    inject_status_bytes[16..20].copy_from_slice(&2_028u32.to_le_bytes());
    inject_status_bytes[20..24].copy_from_slice(&2_010u32.to_le_bytes());
    inject_status_bytes[24..28].copy_from_slice(&2_050u32.to_le_bytes());
    let decoded = control::decode_inject_status(&inject_status_bytes).unwrap();
    assert_eq!(
        decoded,
        InjectStatus {
            state: InjectState::Running,
            lock_reason: InjectLockReason::DriverRejected,
            remaining: 5,
            unlock_remaining_ms: 4_200,
            injected: 3,
            missed: 1,
            last_ns: 2_028,
            min_ns: 2_010,
            max_ns: 2_050,
        }
    );
    assert!(control::decode_inject_status(&inject_status_bytes[..31]).is_err());
}

#[test]
fn control_inject_start_rejects_out_of_range_arguments() {
    let bad_requests = [
        InjectStartRequest {
            mode: InjectMode::Immediate,
            count: 2,
            width_ns: WIDTH_MIN_NS,
            delay_ns: 0,
        },
        InjectStartRequest {
            mode: InjectMode::Immediate,
            count: 1,
            width_ns: WIDTH_MIN_NS,
            delay_ns: 1,
        },
        InjectStartRequest {
            mode: InjectMode::FrameSync,
            count: 0,
            width_ns: WIDTH_MIN_NS,
            delay_ns: 0,
        },
        InjectStartRequest {
            mode: InjectMode::FrameSync,
            count: COUNT_MAX + 1,
            width_ns: WIDTH_MIN_NS,
            delay_ns: 0,
        },
        InjectStartRequest {
            mode: InjectMode::FrameSync,
            count: 1,
            width_ns: WIDTH_MIN_NS - 1,
            delay_ns: 0,
        },
        InjectStartRequest {
            mode: InjectMode::FrameSync,
            count: 1,
            width_ns: WIDTH_MAX_NS + 1,
            delay_ns: 0,
        },
        InjectStartRequest {
            mode: InjectMode::FrameSync,
            count: 1,
            width_ns: WIDTH_MIN_NS,
            delay_ns: DELAY_MAX_NS + 1,
        },
    ];
    for req in bad_requests {
        assert!(matches!(
            control::encode_inject_start(&req),
            Err(XcanError::InvalidArgument(_))
        ));
    }
}

#[test]
fn boot_wire_vectors_match_firmware_unit_tests() {
    // Matches `tests/unit/test_fw_update.c::INITIAL_INFO`.
    let initial_info: [u8; BOOT_INFO_LEN] = [
        1, 0, 1, 2, 3, 3, 128, 0, 0, 0x30, 1, 0, 4, 5, 0x34, 0x12, 0xEF, 0xCD, 0xAB, 0x89, 2, 0, 0,
        0, 0, 0, 0, 0, 0xA0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xAB,
    ];
    let info = boot::decode_boot_info(&initial_info).unwrap();
    assert_eq!(
        info,
        BootInfo {
            protocol_version: 1,
            boot_version: (1, 2, 3),
            dev_key: true,
            app_valid: true,
            config_valid: false,
            block_size: 128,
            app_capacity: 77_824,
            app_version: (4, 5, 0x1234, 0x89AB_CDEF),
            boot_reason: 2,
            device_id: [0xA0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xAB],
        }
    );
    assert!(boot::decode_boot_info(&initial_info[..BOOT_INFO_LEN - 1]).is_err());

    let mut status_bytes = [0u8; BOOT_STATUS_LEN];
    status_bytes[0] = 1; // Receiving
    status_bytes[1] = 1; // busy
    status_bytes[2] = 0;
    status_bytes[4..8].copy_from_slice(&256u32.to_le_bytes());
    status_bytes[8..12].copy_from_slice(&1024u32.to_le_bytes());
    status_bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
    assert_eq!(
        boot::decode_boot_status(&status_bytes).unwrap(),
        BootStatus {
            state: BootUpdateState::Receiving,
            busy: true,
            error: 0,
            received: 256,
            size: 1024,
            next_block: 2,
        }
    );
    assert!(boot::decode_boot_status(&status_bytes[..BOOT_STATUS_LEN - 1]).is_err());

    assert_eq!(
        boot::encode_fw_begin(77_824, 0x1234_5678),
        [0x00, 0x30, 0x01, 0x00, 0x78, 0x56, 0x34, 0x12]
    );
}

#[test]
fn gs_usb_control_and_frame_wire_vectors() {
    assert_eq!(gs_usb::encode_host_format(), [0xEF, 0xBE, 0x00, 0x00]);

    // DEVICE_CONFIG: 1 channel (icount=0), sw=2, hw=1.
    let dev_cfg = [0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0];
    let decoded_cfg = gs_usb::decode_device_config(&dev_cfg).unwrap();
    assert_eq!(decoded_cfg.channel_count(), 1);
    assert_eq!(decoded_cfg.sw_version, 2);
    assert_eq!(decoded_cfg.hw_version, 1);
    assert!(gs_usb::decode_device_config(&dev_cfg[..11]).is_err());

    // Matches `tests/unit/test_gs_usb.c::VALID_NOMINAL_BT` and `VALID_DATA_BT`.
    let nominal_bytes: [u8; 20] = [
        0x06, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
        0x00, 0x0A, 0x00, 0x00, 0x00,
    ];
    let nominal = gs_usb::decode_bit_timing(&nominal_bytes).unwrap();
    assert_eq!(
        nominal,
        CanBitTiming {
            prop_seg: 6,
            phase_seg1: 7,
            phase_seg2: 2,
            sjw: 1,
            brp: 10,
        }
    );
    assert_eq!(gs_usb::encode_bit_timing(&nominal), nominal_bytes);

    let data_bytes: [u8; 20] = [
        0x05, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00,
        0x00, 0x02, 0x00, 0x00, 0x00,
    ];
    let data_bt = gs_usb::decode_bit_timing(&data_bytes).unwrap();
    assert_eq!(
        data_bt,
        CanBitTiming {
            prop_seg: 5,
            phase_seg1: 8,
            phase_seg2: 6,
            sjw: 4,
            brp: 2,
        }
    );

    // BT_CONST (40 B) and BT_CONST_EXT (72 B).
    let features = FEATURE_LISTEN_ONLY
        | FEATURE_LOOP_BACK
        | FEATURE_ONE_SHOT
        | FEATURE_HW_TIMESTAMP
        | FEATURE_FD
        | FEATURE_BT_CONST_EXT
        | FEATURE_BERR_REPORTING
        | FEATURE_GET_STATE;
    let mut bt_const_ext = Vec::with_capacity(72);
    bt_const_ext.extend_from_slice(&features.to_le_bytes());
    bt_const_ext.extend_from_slice(&XCAN_FDCAN_CLOCK_HZ.to_le_bytes());
    for v in [
        XCAN_NOMINAL_LIMITS.tseg1_min,
        XCAN_NOMINAL_LIMITS.tseg1_max,
        XCAN_NOMINAL_LIMITS.tseg2_min,
        XCAN_NOMINAL_LIMITS.tseg2_max,
        XCAN_NOMINAL_LIMITS.sjw_max,
        XCAN_NOMINAL_LIMITS.brp_min,
        XCAN_NOMINAL_LIMITS.brp_max,
        XCAN_NOMINAL_LIMITS.brp_step,
    ] {
        bt_const_ext.extend_from_slice(&v.to_le_bytes());
    }
    let decoded_bt = gs_usb::decode_bt_const(&bt_const_ext).unwrap();
    assert_eq!(decoded_bt.feature, features);
    assert_eq!(decoded_bt.fclk_can, XCAN_FDCAN_CLOCK_HZ);
    assert_eq!(decoded_bt.nominal, XCAN_NOMINAL_LIMITS);

    for v in [
        XCAN_DATA_LIMITS.tseg1_min,
        XCAN_DATA_LIMITS.tseg1_max,
        XCAN_DATA_LIMITS.tseg2_min,
        XCAN_DATA_LIMITS.tseg2_max,
        XCAN_DATA_LIMITS.sjw_max,
        XCAN_DATA_LIMITS.brp_min,
        XCAN_DATA_LIMITS.brp_max,
        XCAN_DATA_LIMITS.brp_step,
    ] {
        bt_const_ext.extend_from_slice(&v.to_le_bytes());
    }
    let decoded_ext = gs_usb::decode_bt_const_ext(&bt_const_ext).unwrap();
    assert_eq!(decoded_ext.data, XCAN_DATA_LIMITS);

    // MODE, TIMESTAMP, GET_STATE.
    let mode_wire = gs_usb::encode_mode(true, FEATURE_HW_TIMESTAMP | FEATURE_FD);
    assert_eq!(
        gs_usb::decode_mode(&mode_wire).unwrap(),
        (MODE_START, FEATURE_HW_TIMESTAMP | FEATURE_FD)
    );
    assert_eq!(
        gs_usb::decode_mode(&gs_usb::encode_mode(false, 0)).unwrap(),
        (MODE_RESET, 0)
    );
    assert_eq!(
        gs_usb::decode_timestamp(&0x1122_3344u32.to_le_bytes()).unwrap(),
        0x1122_3344
    );

    let mut state_wire = [0u8; 12];
    state_wire[0..4].copy_from_slice(&2u32.to_le_bytes());
    state_wire[4..8].copy_from_slice(&128u32.to_le_bytes());
    state_wire[8..12].copy_from_slice(&15u32.to_le_bytes());
    let ch_state = gs_usb::decode_channel_state(&state_wire).unwrap();
    assert_eq!(ch_state.state, CanState::ErrorPassive);
    assert_eq!(ch_state.rxerr, 128);
    assert_eq!(ch_state.txerr, 15);
}

#[test]
fn gs_usb_classic_fd_error_and_illegal_frames() {
    // 1. Classic TX + RX roundtrip (20 B and 24 B with timestamp).
    let classic = CanFrame {
        id: 0x321,
        extended: false,
        rtr: false,
        error: false,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::TxEcho,
        timestamp_us: None,
        data: vec![0xDE, 0xAD, 0xBE, 0xEF, 0x01],
    };
    let wire_20 = gs_usb::encode_tx_frame(&classic, 7, 0, false, false).unwrap();
    assert_eq!(wire_20.len(), FRAME_LEN_CLASSIC);
    let (decoded_20, echo_20) = gs_usb::decode_rx_frame(&wire_20, false).unwrap();
    assert_eq!(echo_20, 7);
    assert_eq!(decoded_20, classic);

    let mut wire_24 = gs_usb::encode_tx_frame(&classic, 9, 0, false, true).unwrap();
    assert_eq!(wire_24.len(), FRAME_LEN_CLASSIC_TS);
    wire_24[20..24].copy_from_slice(&0x00AB_CDEFu32.to_le_bytes());
    let (decoded_24, echo_24) = gs_usb::decode_rx_frame(&wire_24, true).unwrap();
    assert_eq!(echo_24, 9);
    assert_eq!(decoded_24.timestamp_us, Some(0x00AB_CDEF));

    // 2. CAN-FD 64-byte extended frame with BRS + ESI + OVERFLOW + timestamp (80 B).
    let payload: Vec<u8> = (0u8..64).collect();
    let fd_tx = CanFrame {
        id: 0x1ABC_DEF0,
        extended: true,
        rtr: false,
        error: false,
        fd: true,
        brs: true,
        esi: true,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: Some(999_001),
        data: payload.clone(),
    };
    let mut wire_80 = gs_usb::encode_tx_frame(&fd_tx, 42, 0, true, true).unwrap();
    assert_eq!(wire_80.len(), FRAME_LEN_FD_TS);
    assert_eq!(wire_80[8], 15); // DLC 15 -> 64 bytes
    assert_eq!(wire_80[10], FLAG_FD | FLAG_BRS | FLAG_ESI);
    // Simulate device RX with ECHO_ID_RX, OVERFLOW flag, and timestamp.
    wire_80[0..4].copy_from_slice(&ECHO_ID_RX.to_le_bytes());
    wire_80[10] |= FLAG_OVERFLOW;
    wire_80[76..80].copy_from_slice(&999_001u32.to_le_bytes());
    let (decoded_fd, echo_fd) = gs_usb::decode_rx_frame(&wire_80, true).unwrap();
    assert_eq!(echo_fd, ECHO_ID_RX);
    assert!(decoded_fd.overflow);
    assert!(decoded_fd.fd && decoded_fd.brs && decoded_fd.esi && decoded_fd.extended);
    assert_eq!(decoded_fd.direction, FrameDirection::Rx);
    assert_eq!(decoded_fd.data, payload);

    // 3. Error frame decoding.
    let mut err_wire = [0u8; FRAME_LEN_CLASSIC];
    err_wire[0..4].copy_from_slice(&ECHO_ID_RX.to_le_bytes());
    err_wire[4..8].copy_from_slice(&(CAN_ERR_FLAG | 0x0000_0244).to_le_bytes());
    err_wire[8] = 8;
    err_wire[12 + 6] = 128; // TEC
    err_wire[12 + 7] = 96; // REC
    let (err_frame, err_echo) = gs_usb::decode_rx_frame(&err_wire, false).unwrap();
    assert_eq!(err_echo, ECHO_ID_RX);
    assert!(err_frame.error);
    assert_eq!(err_frame.direction, FrameDirection::Error);
    assert_eq!(err_frame.id, 0x0000_0244);
    assert_eq!(err_frame.data[6], 128);
    assert_eq!(err_frame.data[7], 96);

    // 4. Reject illegal frames on encode and decode.
    assert!(gs_usb::encode_tx_frame(&classic, ECHO_ID_RX, 0, false, false).is_err());
    assert!(gs_usb::encode_tx_frame(&err_frame, 1, 0, false, false).is_err());
    assert!(gs_usb::encode_tx_frame(&fd_tx, 1, 0, false, false).is_err()); // FD in classic mode

    let mut bad_rtr_fd = fd_tx.clone();
    bad_rtr_fd.rtr = true;
    assert!(gs_usb::encode_tx_frame(&bad_rtr_fd, 1, 0, true, false).is_err());

    let mut bad_classic_id = classic.clone();
    bad_classic_id.id = 0x800;
    assert!(gs_usb::encode_tx_frame(&bad_classic_id, 1, 0, false, false).is_err());

    // Decode rejects wrong length, FD flag in classic length, unknown flags, classic DLC > 8.
    assert!(gs_usb::decode_rx_frame(&[0u8; 19], false).is_err());
    assert!(gs_usb::decode_rx_frame(&[0u8; FRAME_LEN_CLASSIC], true).is_err());
    let mut bad_fd_in_classic = [0u8; FRAME_LEN_CLASSIC];
    bad_fd_in_classic[0..4].copy_from_slice(&ECHO_ID_RX.to_le_bytes());
    bad_fd_in_classic[10] = FLAG_FD;
    assert!(gs_usb::decode_rx_frame(&bad_fd_in_classic, false).is_err());

    let mut bad_rtr_flag = [0u8; FRAME_LEN_FD];
    bad_rtr_flag[0..4].copy_from_slice(&ECHO_ID_RX.to_le_bytes());
    bad_rtr_flag[4..8].copy_from_slice(&(CAN_EFF_FLAG | CAN_RTR_FLAG | 0x123).to_le_bytes());
    bad_rtr_flag[10] = FLAG_FD;
    assert!(gs_usb::decode_rx_frame(&bad_rtr_flag, false).is_err());
}

#[test]
fn gs_usb_48mhz_bit_timing_matrix() {
    // Classic nominal bitrates 20k..=1M must succeed and satisfy fdcan_validate_config.
    for bitrate in [20_000, 50_000, 125_000, 250_000, 500_000, 1_000_000] {
        let cfg = gs_usb::xcan_channel_config(bitrate, None, 800, CanModeFlags::default()).unwrap();
        assert!(cfg.data.is_none());
        assert_eq!(gs_usb::validate_fdcan_config(&cfg).unwrap(), 0);
        let tq = 1 + cfg.nominal.prop_seg + cfg.nominal.phase_seg1 + cfg.nominal.phase_seg2;
        assert_eq!(XCAN_FDCAN_CLOCK_HZ / (cfg.nominal.brp * tq), bitrate);
    }

    // CAN-FD data bitrates 1M/2M/4M/8M must succeed with brp <= 2.
    let fd_modes = CanModeFlags {
        fd: true,
        hw_timestamp: true,
        berr_reporting: true,
        ..CanModeFlags::default()
    };
    for data_rate in [1_000_000, 2_000_000, 4_000_000, 8_000_000] {
        let cfg = gs_usb::xcan_channel_config(500_000, Some(data_rate), 750, fd_modes).unwrap();
        let data = cfg.data.unwrap();
        assert!(data.brp <= 2);
        let tq = 1 + data.prop_seg + data.phase_seg1 + data.phase_seg2;
        assert_eq!(XCAN_FDCAN_CLOCK_HZ / (data.brp * tq), data_rate);
        let tdco = gs_usb::validate_fdcan_config(&cfg).unwrap();
        assert_eq!(tdco > 0, data_rate > 1_000_000);
    }

    // Reject 5 Mbit/s and unsupported combinations.
    assert!(gs_usb::xcan_channel_config(500_000, Some(5_000_000), 750, fd_modes).is_err());
    assert!(gs_usb::xcan_channel_config(10_000, None, 800, CanModeFlags::default()).is_err());
    assert!(gs_usb::xcan_channel_config(2_000_000, None, 800, CanModeFlags::default()).is_err());
    assert!(gs_usb::xcan_channel_config(500_000, None, 800, fd_modes).is_err());
    assert!(
        gs_usb::xcan_channel_config(500_000, Some(2_000_000), 750, CanModeFlags::default())
            .is_err()
    );
    assert!(
        gs_usb::xcan_channel_config(
            500_000,
            None,
            800,
            CanModeFlags {
                listen_only: true,
                loopback: true,
                ..CanModeFlags::default()
            }
        )
        .is_err()
    );
}

// ============================================================================
// Fake ControlTransport for ControlClient + InjectGuard state machine tests
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum ControlFault {
    Stall,
    Timeout,
    Disconnect,
}

struct FakeAppState {
    capabilities: u32,
    can_started: bool,
    inject_state: InjectState,
    lock_reason: InjectLockReason,
    remaining: u16,
    unlock_remaining_ms: u32,
    injected: u32,
    missed: u32,
    last_ns: u32,
    min_ns: u32,
    max_ns: u32,
    requests: Vec<(u8, u16, Vec<u8>)>,
    faults: HashMap<u8, VecDeque<ControlFault>>,
    status_script: VecDeque<std::result::Result<InjectStatus, ControlFault>>,
}

struct FakeAppTransport {
    mode: DeviceMode,
    state: Mutex<FakeAppState>,
}

impl FakeAppTransport {
    fn new(mode: DeviceMode, capabilities: u32) -> Self {
        Self {
            mode,
            state: Mutex::new(FakeAppState {
                capabilities,
                can_started: true,
                inject_state: InjectState::Locked,
                lock_reason: InjectLockReason::PowerOn,
                remaining: 0,
                unlock_remaining_ms: 0,
                injected: 0,
                missed: 0,
                last_ns: 0,
                min_ns: 0,
                max_ns: 0,
                requests: Vec::new(),
                faults: HashMap::new(),
                status_script: VecDeque::new(),
            }),
        }
    }

    fn push_fault(&self, req: u8, fault: ControlFault) {
        self.state
            .lock()
            .unwrap()
            .faults
            .entry(req)
            .or_default()
            .push_back(fault);
    }

    fn push_status_step(&self, step: std::result::Result<InjectStatus, ControlFault>) {
        self.state.lock().unwrap().status_script.push_back(step);
    }

    fn requests(&self) -> Vec<(u8, u16, Vec<u8>)> {
        self.state.lock().unwrap().requests.clone()
    }
}

fn fault_to_error(fault: ControlFault, op: &str) -> XcanError {
    match fault {
        ControlFault::Stall => XcanError::Stall {
            operation: op.to_string(),
        },
        ControlFault::Timeout => XcanError::Timeout {
            operation: op.to_string(),
        },
        ControlFault::Disconnect => XcanError::Disconnected {
            operation: op.to_string(),
        },
    }
}

fn encode_inject_status_wire(st: InjectStatus) -> Vec<u8> {
    let mut out = vec![0u8; INJECT_STATUS_LEN];
    out[0] = st.state as u8;
    out[1] = st.lock_reason as u8;
    out[2..4].copy_from_slice(&st.remaining.to_le_bytes());
    out[4..8].copy_from_slice(&st.unlock_remaining_ms.to_le_bytes());
    out[8..12].copy_from_slice(&st.injected.to_le_bytes());
    out[12..16].copy_from_slice(&st.missed.to_le_bytes());
    out[16..20].copy_from_slice(&st.last_ns.to_le_bytes());
    out[20..24].copy_from_slice(&st.min_ns.to_le_bytes());
    out[24..28].copy_from_slice(&st.max_ns.to_le_bytes());
    out
}

impl ControlTransport for FakeAppTransport {
    fn mode(&self) -> DeviceMode {
        self.mode
    }

    fn serial(&self) -> &'static str {
        "FAKE-XCAN"
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>> {
        assert_eq!(interface, usb_ids::INTERFACE_CONTROL);
        assert_eq!(value, 0);
        let mut st = self.state.lock().unwrap();
        st.requests.push((request, value, Vec::new()));

        if let Some(fault) = st.faults.get_mut(&request).and_then(VecDeque::pop_front) {
            return Err(fault_to_error(fault, "control_in"));
        }

        match request {
            control::REQ_GET_INFO => {
                let mut buf = vec![0u8; APP_INFO_LEN];
                buf[0..2].copy_from_slice(&1u16.to_le_bytes());
                buf[4] = 0;
                buf[5] = 3;
                buf[6] = 1;
                buf[7] = 2;
                buf[8..12].copy_from_slice(&st.capabilities.to_le_bytes());
                buf.truncate(length);
                Ok(buf)
            }
            control::REQ_GET_STATUS => {
                let mut buf = vec![0u8; APP_STATUS_LEN];
                buf[6] = if st.can_started {
                    CanState::ErrorActive as u8
                } else {
                    CanState::Stopped as u8
                };
                buf.truncate(length);
                Ok(buf)
            }
            control::REQ_INJECT_STATUS => {
                if let Some(step) = st.status_script.pop_front() {
                    let next = step.map_err(|f| fault_to_error(f, "INJECT_STATUS"))?;
                    st.inject_state = next.state;
                    st.lock_reason = next.lock_reason;
                    st.remaining = next.remaining;
                    st.unlock_remaining_ms = next.unlock_remaining_ms;
                    st.injected = next.injected;
                    st.missed = next.missed;
                    st.last_ns = next.last_ns;
                    st.min_ns = next.min_ns;
                    st.max_ns = next.max_ns;
                }
                let mut buf = encode_inject_status_wire(InjectStatus {
                    state: st.inject_state,
                    lock_reason: st.lock_reason,
                    remaining: st.remaining,
                    unlock_remaining_ms: st.unlock_remaining_ms,
                    injected: st.injected,
                    missed: st.missed,
                    last_ns: st.last_ns,
                    min_ns: st.min_ns,
                    max_ns: st.max_ns,
                });
                buf.truncate(length);
                Ok(buf)
            }
            _ => Err(XcanError::Stall {
                operation: format!("req 0x{request:02X}"),
            }),
        }
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<()> {
        assert_eq!(interface, usb_ids::INTERFACE_CONTROL);
        let mut st = self.state.lock().unwrap();
        st.requests.push((request, value, data.to_vec()));

        if let Some(fault) = st.faults.get_mut(&request).and_then(VecDeque::pop_front) {
            return Err(fault_to_error(fault, "control_out"));
        }

        match request {
            control::REQ_ENTER_BOOT => Ok(()),
            control::REQ_INJECT_UNLOCK => {
                if !st.can_started || !(1..=60).contains(&value) || data != b"UNLK" {
                    return Err(XcanError::Stall {
                        operation: "INJECT_UNLOCK".to_string(),
                    });
                }
                if st.inject_state == InjectState::Locked {
                    st.inject_state = InjectState::Unlocked;
                }
                st.unlock_remaining_ms = u32::from(value) * 1000;
                Ok(())
            }
            control::REQ_INJECT_START => {
                if !st.can_started || st.inject_state != InjectState::Unlocked || data.len() != 16 {
                    return Err(XcanError::Stall {
                        operation: "INJECT_START".to_string(),
                    });
                }
                let count = u16::from_le_bytes([data[2], data[3]]);
                let width_ns = u32::from_le_bytes(data[4..8].try_into().unwrap());
                st.inject_state = InjectState::Running;
                st.remaining = count;
                st.injected = 0;
                if st.status_script.is_empty() {
                    let unlock_rem = st.unlock_remaining_ms;
                    st.status_script.push_back(Ok(InjectStatus {
                        state: InjectState::Running,
                        lock_reason: InjectLockReason::PowerOn,
                        remaining: count,
                        unlock_remaining_ms: unlock_rem,
                        injected: 0,
                        missed: 0,
                        last_ns: 0,
                        min_ns: 0,
                        max_ns: 0,
                    }));
                    st.status_script.push_back(Ok(InjectStatus {
                        state: InjectState::Unlocked,
                        lock_reason: InjectLockReason::PowerOn,
                        remaining: 0,
                        unlock_remaining_ms: unlock_rem.saturating_sub(50),
                        injected: u32::from(count),
                        missed: 0,
                        last_ns: width_ns + 28,
                        min_ns: width_ns + 28,
                        max_ns: width_ns + 28,
                    }));
                }
                Ok(())
            }
            control::REQ_INJECT_LOCK => {
                st.status_script.clear();
                st.inject_state = InjectState::Locked;
                st.lock_reason = InjectLockReason::Host;
                st.remaining = 0;
                st.unlock_remaining_ms = 0;
                Ok(())
            }
            _ => Err(XcanError::Stall {
                operation: format!("req 0x{request:02X}"),
            }),
        }
    }
}

#[test]
fn inject_guard_explicit_lock_and_drop_auto_lock() {
    let dev = FakeAppTransport::new(DeviceMode::App, 0x07);
    let client = ControlClient::new(&dev);

    // Explicit lock should send INJECT_LOCK once and NOT send again on drop.
    {
        let guard = client.unlock_guarded(5).unwrap();
        guard.lock().unwrap();
    }
    let lock_count = dev
        .requests()
        .iter()
        .filter(|(req, _, _)| *req == control::REQ_INJECT_LOCK)
        .count();
    assert_eq!(lock_count, 1);

    // Dropping without calling lock() must automatically send INJECT_LOCK.
    {
        let _guard = client.unlock_guarded(5).unwrap();
    }
    let lock_count_after_drop = dev
        .requests()
        .iter()
        .filter(|(req, _, _)| *req == control::REQ_INJECT_LOCK)
        .count();
    assert_eq!(lock_count_after_drop, 2);

    // Explicit lock surfaces transport error.
    dev.push_fault(control::REQ_INJECT_LOCK, ControlFault::Disconnect);
    let guard = client.unlock_guarded(5).unwrap();
    assert!(matches!(guard.lock(), Err(XcanError::Disconnected { .. })));
}

#[test]
fn injection_retries_status_timeout_and_returns_status_after_lock() {
    let pulse = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };

    let dev = FakeAppTransport::new(DeviceMode::App, 0x07);
    dev.push_status_step(Err(ControlFault::Timeout));
    dev.push_status_step(Ok(InjectStatus {
        state: InjectState::Unlocked,
        lock_reason: InjectLockReason::PowerOn,
        remaining: 0,
        unlock_remaining_ms: 9_000,
        injected: 1,
        missed: 0,
        last_ns: 2_528,
        min_ns: 2_528,
        max_ns: 2_528,
    }));
    let client = ControlClient::new(&dev);
    let result = client
        .run_inject_task(&pulse, 5, Duration::ZERO)
        .expect("inject task should succeed after transient status timeout");
    assert_eq!(result.injected, 1);
    assert_eq!(result.last_ns, 2_528);
    assert_eq!(result.state, InjectState::Locked);
    assert_eq!(result.lock_reason, InjectLockReason::Host);
    let requests = dev.requests();
    let last = &requests[requests.len() - 2..];
    assert_eq!(
        (last[0].0, last[1].0),
        (control::REQ_INJECT_LOCK, control::REQ_INJECT_STATUS)
    );
}

#[test]
fn injection_relocks_after_task_errors() {
    let pulse = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };

    // An INJECT_START STALL still sends INJECT_LOCK.
    let dev_stall = FakeAppTransport::new(DeviceMode::App, 0x07);
    dev_stall.push_fault(control::REQ_INJECT_START, ControlFault::Stall);
    let err = ControlClient::new(&dev_stall)
        .run_inject_task(&pulse, 5, Duration::ZERO)
        .unwrap_err();
    assert!(matches!(err, XcanError::Stall { .. }));
    assert_eq!(
        dev_stall.requests().last().unwrap().0,
        control::REQ_INJECT_LOCK
    );

    // Driver rejected start (lock_reason = 4) returns error and sends lock.
    let dev_reject = FakeAppTransport::new(DeviceMode::App, 0x07);
    dev_reject.push_status_step(Ok(InjectStatus {
        state: InjectState::Locked,
        lock_reason: InjectLockReason::DriverRejected,
        remaining: 1,
        unlock_remaining_ms: 0,
        injected: 0,
        missed: 0,
        last_ns: 0,
        min_ns: 0,
        max_ns: 0,
    }));
    let err = ControlClient::new(&dev_reject)
        .run_inject_task(&pulse, 5, Duration::ZERO)
        .unwrap_err();
    assert!(matches!(err, XcanError::Protocol(_)));
    assert_eq!(
        dev_reject.requests().last().unwrap().0,
        control::REQ_INJECT_LOCK
    );

    // Unsupported capability and Boot mode rejected without unlocking.
    let dev_nocap = FakeAppTransport::new(DeviceMode::App, AppCapabilities::CAN_DIAG);
    assert!(matches!(
        ControlClient::new(&dev_nocap).run_inject_task(&pulse, 5, Duration::ZERO),
        Err(XcanError::Unsupported(_))
    ));
    assert!(
        !dev_nocap
            .requests()
            .iter()
            .any(|(req, _, _)| *req == control::REQ_INJECT_UNLOCK)
    );

    let dev_boot = FakeAppTransport::new(DeviceMode::Boot, 0x07);
    assert!(matches!(
        ControlClient::new(&dev_boot).get_can_diag(),
        Err(XcanError::WrongMode {
            expected: "App",
            actual: "Boot"
        })
    ));

    // Polling past the deadline returns Timeout and sends INJECT_LOCK.
    let dev_timeout = FakeAppTransport::new(DeviceMode::App, 0x07);
    dev_timeout.push_status_step(Ok(InjectStatus {
        state: InjectState::Running,
        lock_reason: InjectLockReason::PowerOn,
        remaining: 1,
        unlock_remaining_ms: 500,
        injected: 0,
        missed: 0,
        last_ns: 0,
        min_ns: 0,
        max_ns: 0,
    }));
    let err = ControlClient::new(&dev_timeout)
        .run_inject_task(&pulse, 1, Duration::from_millis(10))
        .unwrap_err();
    assert!(matches!(err, XcanError::Timeout { .. }));
    assert_eq!(
        dev_timeout.requests().last().unwrap().0,
        control::REQ_INJECT_LOCK
    );
}

#[test]
fn injection_relocks_when_unlock_times_out() {
    let device = FakeAppTransport::new(DeviceMode::App, 0x07);
    device.push_fault(control::REQ_INJECT_UNLOCK, ControlFault::Timeout);
    let pulse = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };
    assert!(matches!(
        ControlClient::new(&device).run_inject_task(&pulse, 5, Duration::ZERO),
        Err(XcanError::Timeout { .. })
    ));
    assert_eq!(
        device.requests().last().unwrap().0,
        control::REQ_INJECT_LOCK
    );
}

#[test]
fn injection_checks_can_state_before_unlock() {
    let device = FakeAppTransport::new(DeviceMode::App, 0x07);
    device.state.lock().unwrap().can_started = false;
    let pulse = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };
    assert!(matches!(
        ControlClient::new(&device).run_inject_task(&pulse, 5, Duration::ZERO),
        Err(XcanError::CanStopped)
    ));
    let requests: Vec<_> = device.requests().iter().map(|entry| entry.0).collect();
    assert_eq!(requests, [control::REQ_GET_INFO, control::REQ_GET_STATUS]);
}

#[test]
fn running_injection_cancels_and_locks() {
    let device = FakeAppTransport::new(DeviceMode::App, 0x07);
    let client = ControlClient::new(&device);
    let pulse = InjectStartRequest {
        mode: InjectMode::FrameSync,
        count: 2,
        width_ns: 2_500,
        delay_ns: 0,
    };
    let polls = Cell::new(0);
    let outcome = client.run_inject_task_cancellable(&pulse, 5, Duration::ZERO, || {
        polls.set(polls.get() + 1);
        polls.get() >= 4
    });
    assert!(matches!(outcome, Err(XcanError::InjectionCancelled)));
    let requests: Vec<_> = device.requests().iter().map(|entry| entry.0).collect();
    assert!(requests.ends_with(&[
        control::REQ_INJECT_START,
        control::REQ_INJECT_STATUS,
        control::REQ_INJECT_LOCK
    ]));
    let status = client.inject_status().unwrap();
    assert_eq!(status.state, InjectState::Locked);
    assert_eq!(status.lock_reason, InjectLockReason::Host);
}

#[test]
fn injection_reports_both_task_and_lock_failures() {
    let device = FakeAppTransport::new(DeviceMode::App, 0x07);
    device.push_fault(control::REQ_INJECT_STATUS, ControlFault::Stall);
    device.push_fault(control::REQ_INJECT_LOCK, ControlFault::Disconnect);
    let pulse = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 2_500,
        delay_ns: 0,
    };
    let error = ControlClient::new(&device)
        .run_inject_task(&pulse, 5, Duration::ZERO)
        .unwrap_err();
    assert!(matches!(error, XcanError::InjectionAndLock { task, lock }
        if matches!(*task, XcanError::Stall { .. }) && matches!(*lock, XcanError::Disconnected { .. })));
    assert_eq!(
        device.requests().last().unwrap().0,
        control::REQ_INJECT_LOCK
    );
}

// ============================================================================
// Fake Boot ControlTransport for BootClient upgrade, retry, and config tests
// ============================================================================

fn make_signed_image(size: usize) -> Vec<u8> {
    make_image_with_tlvs(size, &[])
}

const PROTECTED_TLVS: [u8; 12] = [0x08, 0x69, 12, 0, 0x50, 0, 4, 0, 1, 0, 0, 0];

fn make_image_with_tlvs(size: usize, protected: &[u8]) -> Vec<u8> {
    // The fake Boot checks CRC, so only the layout and image digest need to be real.
    let signature = [0x30, 6, 2, 1, 1, 2, 1, 1];
    let unprotected_size = 4 + 3 * 4 + 32 + 32 + signature.len();
    let payload_end = size - protected.len() - unprotected_size;
    let image_size = (payload_end - HEADER_SIZE) as u32;
    let mut data = vec![0xF1u8; payload_end];
    data[0..4].copy_from_slice(&IMAGE_MAGIC.to_le_bytes());
    data[8..10].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
    data[10..12].copy_from_slice(&(protected.len() as u16).to_le_bytes());
    data[12..16].copy_from_slice(&image_size.to_le_bytes());
    data[16..20].fill(0);
    data.extend_from_slice(protected);
    let digest = Sha256::digest(&data);
    data.extend_from_slice(&[0x07, 0x69]);
    data.extend_from_slice(&(unprotected_size as u16).to_le_bytes());
    data.extend_from_slice(&[0x10, 0, 32, 0]);
    data.extend_from_slice(&digest);
    data.extend_from_slice(&[0x01, 0, 32, 0]);
    data.extend_from_slice(&[0x2A; 32]);
    data.extend_from_slice(&[0x22, 0, signature.len() as u8, 0]);
    data.extend_from_slice(&signature);
    data
}

#[derive(Debug, Clone)]
enum BootFault {
    Stall,
    TimeoutBeforeAccept,
    TimeoutAfterAccept,
    Disconnect,
}

struct FakeBootState {
    online: bool,
    app_valid: bool,
    state: BootUpdateState,
    busy_polls: usize,
    error: u8,
    received: Vec<u8>,
    size: u32,
    crc: u32,
    next_block: u32,
    pending: Option<(u8, u16, Vec<u8>)>,
    config: [u8; BOOT_CONFIG_LEN],
    bad_readback: bool,
    block_size: u16,
    app_capacity: u32,
    status_errors: HashMap<u8, u8>,
    faults: HashMap<(u8, u16), VecDeque<BootFault>>,
    requests: Vec<(u8, u16, Vec<u8>)>,
}

struct FakeBootTransport {
    mode: DeviceMode,
    state: Mutex<FakeBootState>,
}

impl FakeBootTransport {
    fn new() -> Self {
        let default_cfg = boot::encode_boot_config(&BootConfig {
            hw_revision: 7,
            serial: "original".to_string(),
            label: "bench".to_string(),
        })
        .unwrap();
        Self {
            mode: DeviceMode::Boot,
            state: Mutex::new(FakeBootState {
                online: true,
                app_valid: true,
                state: BootUpdateState::Idle,
                busy_polls: 2, // Simulate initial FW_ABORT busy with stale error=8.
                error: 8,
                received: Vec::new(),
                size: 0,
                crc: 0,
                next_block: 0,
                pending: None,
                config: default_cfg,
                bad_readback: false,
                block_size: BLOCK_SIZE as u16,
                app_capacity: APP_CAPACITY as u32,
                status_errors: HashMap::new(),
                faults: HashMap::new(),
                requests: Vec::new(),
            }),
        }
    }

    fn fail(&self, req: u8, val: u16, fault: BootFault) {
        self.state
            .lock()
            .unwrap()
            .faults
            .entry((req, val))
            .or_default()
            .push_back(fault);
    }

    fn block_attempts(&self, block_num: u16) -> usize {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|(req, val, _)| *req == boot::REQ_FW_DATA && *val == block_num)
            .count()
    }
}

impl FakeBootState {
    fn complete_pending(&mut self) {
        let Some((req, val, payload)) = self.pending.take() else {
            return;
        };
        if let Some(&err_code) = self.status_errors.get(&req) {
            self.error = err_code;
            if matches!(
                req,
                boot::REQ_FW_BEGIN | boot::REQ_FW_DATA | boot::REQ_FW_FINISH
            ) {
                self.state = BootUpdateState::Failed;
            }
            return;
        }
        self.error = 0;
        match req {
            boot::REQ_FW_BEGIN => {
                self.app_valid = false;
                self.size = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                self.crc = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                self.received.clear();
                self.next_block = 0;
                self.state = BootUpdateState::Receiving;
            }
            boot::REQ_FW_DATA => {
                self.received.extend_from_slice(&payload);
                self.next_block += 1;
            }
            boot::REQ_FW_FINISH => {
                if self.received.len() != self.size as usize {
                    self.error = 3;
                    self.state = BootUpdateState::Failed;
                } else if crc32fast::hash(&self.received) != self.crc {
                    self.error = 4;
                    self.state = BootUpdateState::Failed;
                } else {
                    self.app_valid = true;
                    self.state = BootUpdateState::Done;
                }
            }
            boot::REQ_FW_ABORT => {
                self.state = BootUpdateState::Idle;
                self.error = 8;
                self.size = 0;
                self.next_block = 0;
                self.received.clear();
            }
            boot::REQ_CFG_WRITE => {
                if boot::decode_boot_config(&payload).is_err() {
                    self.error = 7;
                } else if !self.bad_readback {
                    self.config.copy_from_slice(&payload);
                }
            }
            boot::REQ_REBOOT if val == 0 => {
                self.online = false;
            }
            _ => {}
        }
    }
}

impl ControlTransport for FakeBootTransport {
    fn mode(&self) -> DeviceMode {
        self.mode
    }

    fn serial(&self) -> &'static str {
        "FAKE-XCAN"
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>> {
        assert_eq!(interface, usb_ids::INTERFACE_BOOT);
        assert_eq!(value, 0);
        let mut st = self.state.lock().unwrap();
        if !st.online {
            return Err(XcanError::Disconnected {
                operation: "boot control_in".to_string(),
            });
        }
        st.requests.push((request, value, Vec::new()));

        if let Some(fault) = st
            .faults
            .get_mut(&(request, value))
            .and_then(VecDeque::pop_front)
        {
            return match fault {
                BootFault::Stall => Err(XcanError::Stall {
                    operation: "boot IN".to_string(),
                }),
                BootFault::TimeoutBeforeAccept | BootFault::TimeoutAfterAccept => {
                    Err(XcanError::Timeout {
                        operation: "boot IN".to_string(),
                    })
                }
                BootFault::Disconnect => {
                    st.online = false;
                    Err(XcanError::Disconnected {
                        operation: "boot IN".to_string(),
                    })
                }
            };
        }

        match request {
            boot::REQ_GET_INFO => {
                let mut buf = vec![0u8; BOOT_INFO_LEN];
                buf[0..2].copy_from_slice(&1u16.to_le_bytes());
                buf[2..5].copy_from_slice(&[1, 2, 3]);
                buf[5] = 0b101 | (u8::from(st.app_valid) << 1);
                buf[6..8].copy_from_slice(&st.block_size.to_le_bytes());
                buf[8..12].copy_from_slice(&st.app_capacity.to_le_bytes());
                buf.truncate(length);
                Ok(buf)
            }
            boot::REQ_GET_STATUS => {
                if st.busy_polls == 0 && st.pending.is_some() {
                    st.complete_pending();
                    if !st.online {
                        return Err(XcanError::Disconnected {
                            operation: "device rebooted".to_string(),
                        });
                    }
                }
                let busy = st.busy_polls > 0;
                if st.busy_polls > 0 {
                    st.busy_polls -= 1;
                }
                let mut buf = vec![0u8; BOOT_STATUS_LEN];
                buf[0] = st.state as u8;
                buf[1] = u8::from(busy);
                buf[2] = st.error;
                buf[4..8].copy_from_slice(&(st.received.len() as u32).to_le_bytes());
                buf[8..12].copy_from_slice(&st.size.to_le_bytes());
                buf[12..16].copy_from_slice(&st.next_block.to_le_bytes());
                buf.truncate(length);
                Ok(buf)
            }
            boot::REQ_CFG_READ => Ok(st.config[..length.min(BOOT_CONFIG_LEN)].to_vec()),
            _ => Err(XcanError::Stall {
                operation: format!("boot IN 0x{request:02X}"),
            }),
        }
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<()> {
        assert_eq!(interface, usb_ids::INTERFACE_BOOT);
        let mut st = self.state.lock().unwrap();
        if !st.online {
            return Err(XcanError::Disconnected {
                operation: "boot control_out".to_string(),
            });
        }
        st.requests.push((request, value, data.to_vec()));

        let fault = st
            .faults
            .get_mut(&(request, value))
            .and_then(VecDeque::pop_front);

        match fault {
            Some(BootFault::Stall) => {
                return Err(XcanError::Stall {
                    operation: "boot OUT".to_string(),
                });
            }
            Some(BootFault::TimeoutBeforeAccept) => {
                return Err(XcanError::Timeout {
                    operation: "boot OUT timeout before accept".to_string(),
                });
            }
            Some(BootFault::Disconnect) => {
                st.online = false;
                return Err(XcanError::Disconnected {
                    operation: "boot OUT disconnect".to_string(),
                });
            }
            Some(BootFault::TimeoutAfterAccept) | None => {}
        }

        if st.busy_polls > 0 || st.pending.is_some() {
            return Err(XcanError::Stall {
                operation: "boot busy".to_string(),
            });
        }

        let valid = match request {
            boot::REQ_FW_BEGIN => {
                value == 0
                    && data.len() == 8
                    && (1..=APP_CAPACITY as u32)
                        .contains(&u32::from_le_bytes(data[0..4].try_into().unwrap()))
            }
            boot::REQ_FW_DATA => {
                st.state == BootUpdateState::Receiving
                    && u32::from(value) == st.next_block
                    && data.len() == (st.size as usize - st.received.len()).min(BLOCK_SIZE)
            }
            boot::REQ_FW_FINISH => {
                st.state == BootUpdateState::Receiving && value == 0 && data.is_empty()
            }
            boot::REQ_FW_ABORT => value == 0 && data.is_empty(),
            boot::REQ_CFG_WRITE => value == 0 && data.len() == BOOT_CONFIG_LEN,
            boot::REQ_REBOOT => matches!(value, 0 | 1) && data.is_empty(),
            _ => false,
        };
        if !valid {
            return Err(XcanError::Stall {
                operation: format!("invalid boot OUT 0x{request:02X}"),
            });
        }

        st.pending = Some((request, value, data.to_vec()));
        st.busy_polls = 1;

        if matches!(fault, Some(BootFault::TimeoutAfterAccept)) {
            return Err(XcanError::Timeout {
                operation: "boot OUT status stage timeout".to_string(),
            });
        }
        Ok(())
    }
}

struct MaintenanceState {
    mode: DeviceMode,
    claimed: bool,
    reboot_read_error: Option<XcanError>,
    open_errors: VecDeque<XcanError>,
    opens: Vec<DeviceMode>,
    scans: usize,
}

struct FakeDiscovery {
    app: Arc<FakeAppTransport>,
    boot: Arc<FakeBootTransport>,
    state: Arc<Mutex<MaintenanceState>>,
}

impl FakeDiscovery {
    fn new(mode: DeviceMode) -> Self {
        Self {
            app: Arc::new(FakeAppTransport::new(DeviceMode::App, 0x07)),
            boot: Arc::new(FakeBootTransport::new()),
            state: Arc::new(Mutex::new(MaintenanceState {
                mode,
                claimed: false,
                reboot_read_error: None,
                open_errors: VecDeque::new(),
                opens: Vec::new(),
                scans: 0,
            })),
        }
    }
}

impl DeviceDiscovery for FakeDiscovery {
    fn scan(&self, modes: &[DeviceMode]) -> Result<Vec<DeviceDescriptor>> {
        let mut state = self.state.lock().unwrap();
        state.scans += 1;
        Ok(modes
            .contains(&state.mode)
            .then(|| DeviceDescriptor {
                serial: self.app.serial().into(),
                mode: state.mode,
                bus_id: "fake".into(),
                device_address: 1,
            })
            .into_iter()
            .collect())
    }

    fn open_control(&self, serial: &str, mode: DeviceMode) -> Result<Box<dyn ControlTransport>> {
        let mut state = self.state.lock().unwrap();
        assert!(serial.eq_ignore_ascii_case(self.app.serial()));
        assert!(!state.claimed, "previous interface was not released");
        if mode != state.mode {
            return Err(XcanError::NotFound(serial.into()));
        }
        if let Some(error) = state.open_errors.pop_front() {
            return Err(error);
        }
        state.opens.push(mode);
        state.claimed = true;
        Ok(Box::new(MaintenanceDevice {
            app: Arc::clone(&self.app),
            boot: Arc::clone(&self.boot),
            state: Arc::clone(&self.state),
            mode,
        }))
    }
}

struct MaintenanceDevice {
    app: Arc<FakeAppTransport>,
    boot: Arc<FakeBootTransport>,
    state: Arc<Mutex<MaintenanceState>>,
    mode: DeviceMode,
}

impl MaintenanceDevice {
    fn transport(&self) -> &dyn ControlTransport {
        match self.mode {
            DeviceMode::App => &*self.app,
            DeviceMode::Boot => &*self.boot,
        }
    }
}

impl ControlTransport for MaintenanceDevice {
    fn mode(&self) -> DeviceMode {
        self.mode
    }

    fn serial(&self) -> &str {
        self.transport().serial()
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let result = self
            .transport()
            .control_in(interface, request, value, length, timeout);
        if self.mode == DeviceMode::Boot && matches!(result, Err(XcanError::Disconnected { .. })) {
            let mut state = self.state.lock().unwrap();
            state.mode = DeviceMode::App;
            if let Some(error) = state.reboot_read_error.take() {
                return Err(error);
            }
        }
        result
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<()> {
        self.transport()
            .control_out(interface, request, value, data, timeout)?;
        if self.mode == DeviceMode::App && request == control::REQ_ENTER_BOOT {
            let mut state = self.state.lock().unwrap();
            state.mode = DeviceMode::Boot;
            state.open_errors.extend([
                XcanError::NotFound("boot interface has not enumerated".into()),
                XcanError::Io(std::io::Error::from(std::io::ErrorKind::Unsupported)),
                XcanError::Permission {
                    operation: "claiming Boot".into(),
                    hint: "udev pending".into(),
                },
            ]);
            return Err(XcanError::Timeout {
                operation: "ENTER_BOOT status stage".into(),
            });
        }
        Ok(())
    }
}

impl Drop for MaintenanceDevice {
    fn drop(&mut self) {
        self.state.lock().unwrap().claimed = false;
    }
}

#[test]
fn maintenance_flashes_from_app_and_reopens_both_mode_interfaces() {
    let discovery = FakeDiscovery::new(DeviceMode::App);
    let image = make_image_with_tlvs(721, &PROTECTED_TLVS);
    let mut progress = Vec::new();
    let result = flash(
        &discovery,
        Some("fake-xcan"),
        &image,
        false,
        &mut |done, total| progress.push((done, total)),
    )
    .unwrap();
    assert_eq!(result.serial, discovery.app.serial());
    let app = result.app.unwrap();
    let expected = ControlClient::new(&*discovery.app).get_info().unwrap();
    assert_eq!(app, expected);
    assert_eq!(progress.last(), Some(&(image.len(), image.len())));
    assert_eq!(discovery.boot.state.lock().unwrap().received, image);
    assert_eq!(
        discovery.state.lock().unwrap().opens,
        [DeviceMode::App, DeviceMode::Boot, DeviceMode::App]
    );
}

#[test]
fn maintenance_recovers_an_incomplete_app_directly_from_boot() {
    for no_reboot in [false, true] {
        let discovery = FakeDiscovery::new(DeviceMode::Boot);
        {
            let mut boot = discovery.boot.state.lock().unwrap();
            boot.app_valid = false;
            boot.state = BootUpdateState::Receiving;
            boot.received = vec![0; BLOCK_SIZE];
            boot.next_block = 1;
        }
        let boot = open_selected(&discovery, None).unwrap();
        assert!(matches!(
            switch_mode(&discovery, boot, DeviceMode::App),
            Err(XcanError::InvalidArgument(_))
        ));
        let image = make_signed_image(701);
        let result = flash(&discovery, None, &image, no_reboot, &mut |_, _| {}).unwrap();
        assert_eq!(result.app.is_none(), no_reboot);
        let observed_mode = discovery.state.lock().unwrap().mode;
        assert_eq!(
            observed_mode,
            if no_reboot {
                DeviceMode::Boot
            } else {
                DeviceMode::App
            }
        );
        let boot = discovery.boot.state.lock().unwrap();
        assert!(boot.app_valid);
        assert_eq!(boot.received, image);
    }
}

#[test]
fn maintenance_rejects_bad_image_before_discovery() {
    let discovery = FakeDiscovery::new(DeviceMode::App);
    let image = make_image_with_tlvs(721, &PROTECTED_TLVS);
    let protected_at = 721 - PROTECTED_TLVS.len() - 88;
    let unprotected_at = protected_at + PROTECTED_TLVS.len();
    let mut trailing = image.clone();
    trailing.extend_from_slice(&[0xff, 0x00, 0xff]);
    let mut bad_images = vec![image[..image.len() - 16].to_vec(), trailing];
    for offset in [
        HEADER_SIZE,        // payload bit flip
        protected_at,       // protected TLV info magic
        protected_at + 2,   // protected total disagrees with the image header
        protected_at + 6,   // protected record crosses the section boundary
        protected_at + 8,   // protected value is covered by SHA-256
        unprotected_at,     // unprotected TLV info magic
        unprotected_at + 8, // SHA-256 TLV value
        image.len() - 12,   // ECDSA signature TLV type
        image.len() - 10,   // ECDSA TLV extends beyond the file
    ] {
        let mut corrupt = image.clone();
        corrupt[offset] ^= 0x80;
        bad_images.push(corrupt);
    }
    for data in bad_images {
        assert!(matches!(
            flash(&discovery, None, &data, false, &mut |_, _| panic!(
                "unexpected upload"
            )),
            Err(XcanError::InvalidArgument(_))
        ));
    }
    let state = discovery.state.lock().unwrap();
    assert_eq!(state.scans, 0);
    assert_eq!(state.opens, [] as [DeviceMode; 0]);
}

#[test]
fn maintenance_flashes_an_image_with_erased_padding_after_its_tlvs() {
    let discovery = FakeDiscovery::new(DeviceMode::Boot);
    let mut image = make_image_with_tlvs(721, &PROTECTED_TLVS);
    image.extend_from_slice(&[0xff; 43]);
    flash(&discovery, None, &image, true, &mut |_, _| {}).unwrap();
    assert_eq!(discovery.boot.state.lock().unwrap().received, image);
}

#[test]
fn maintenance_reboot_verifies_reenumeration_after_boot_status_stall_or_io_error() {
    for error in [
        XcanError::Stall {
            operation: "control IN".into(),
        },
        XcanError::Io(std::io::Error::from(std::io::ErrorKind::NotConnected)),
        XcanError::Timeout {
            operation: "control IN".into(),
        },
    ] {
        let discovery = FakeDiscovery::new(DeviceMode::Boot);
        discovery.state.lock().unwrap().reboot_read_error = Some(error);
        let boot = open_selected(&discovery, None).unwrap();
        let app = switch_mode(&discovery, boot, DeviceMode::App).unwrap();
        assert_eq!(app.mode(), DeviceMode::App);
        assert!(ControlClient::new(&*app).get_info().is_ok());
    }
}

#[test]
fn maintenance_preserves_explicit_mode_switch_rejections() {
    let discovery = FakeDiscovery::new(DeviceMode::Boot);
    discovery
        .boot
        .state
        .lock()
        .unwrap()
        .status_errors
        .insert(boot::REQ_REBOOT, 5);
    let boot = open_selected(&discovery, None).unwrap();
    assert!(matches!(
        switch_mode(&discovery, boot, DeviceMode::App),
        Err(XcanError::BootError { code: 5, .. })
    ));
    discovery.boot.fail(boot::REQ_REBOOT, 0, BootFault::Stall);
    let boot = open_selected(&discovery, None).unwrap();
    assert!(matches!(
        switch_mode(&discovery, boot, DeviceMode::App),
        Err(XcanError::Stall { .. })
    ));

    let discovery = FakeDiscovery::new(DeviceMode::App);
    discovery
        .app
        .push_fault(control::REQ_ENTER_BOOT, ControlFault::Stall);
    let app = open_selected(&discovery, None).unwrap();
    assert!(matches!(
        switch_mode(&discovery, app, DeviceMode::Boot),
        Err(XcanError::Stall { .. })
    ));
}

#[test]
fn selecting_an_app_reports_boot_mode_and_recovery_commands() {
    let discovery = FakeDiscovery::new(DeviceMode::Boot);
    for serial in [None, Some(discovery.boot.serial())] {
        let error = select_app(&discovery, serial).unwrap_err().to_string();
        for text in [
            discovery.boot.serial(),
            "Boot mode",
            "xcan-tui reboot",
            "flash",
        ] {
            assert!(error.contains(text), "{error}");
        }
    }
    assert!(matches!(
        select_app(&discovery, Some("absent")),
        Err(XcanError::NotFound(_))
    ));
}

#[test]
fn maintenance_config_patch_preserves_fields_and_checks_readback() {
    let transport = FakeBootTransport::new();
    let boot = BootClient::new(&transport).with_poll_interval(Duration::ZERO);
    let result = ConfigPatch {
        label: Some(String::new()),
        ..ConfigPatch::default()
    }
    .apply(&boot)
    .unwrap();
    assert_eq!(
        result,
        BootConfig {
            hw_revision: 7,
            serial: "original".into(),
            label: String::new()
        }
    );
    assert_eq!(boot.read_config().unwrap(), result);

    transport.state.lock().unwrap().bad_readback = true;
    let error = ConfigPatch {
        hw_revision: Some(41),
        ..ConfigPatch::default()
    }
    .apply(&boot)
    .unwrap_err();
    assert!(matches!(error, XcanError::Protocol(detail) if detail.contains("readback")));
    assert_eq!(boot.read_config().unwrap(), result);
}

#[test]
fn boot_client_upload_timeout_recovery_and_progress() {
    let image = make_signed_image(773); // 6 full blocks + 5-byte tail
    let dev = FakeBootTransport::new();
    // Block 0: device accepts before USB status stage times out -> must NOT resend.
    dev.fail(boot::REQ_FW_DATA, 0, BootFault::TimeoutAfterAccept);
    // Block 1: first attempt times out before accept -> retry once -> accepted_timeout -> proceed!
    dev.fail(boot::REQ_FW_DATA, 1, BootFault::TimeoutBeforeAccept);
    dev.fail(boot::REQ_FW_DATA, 1, BootFault::TimeoutAfterAccept);
    // Read-only GET_STATUS timeout must retry cleanly.
    dev.fail(boot::REQ_GET_STATUS, 0, BootFault::TimeoutBeforeAccept);

    let client = BootClient::new(&dev).with_poll_interval(Duration::ZERO);
    let mut progress = Vec::new();
    client
        .upload_image(&image, &mut |done, total| progress.push((done, total)))
        .expect("upload should recover from single block timeout");

    assert_eq!(dev.state.lock().unwrap().received, image);
    assert_eq!(dev.block_attempts(0), 1);
    assert_eq!(dev.block_attempts(1), 2);
    assert_eq!(progress.last(), Some(&(773, 773)));
    assert_eq!(progress.len(), 7);

    // Reboot(0) triggers reset disconnect and returns Ok(()).
    client.reboot(false).unwrap();
}

#[test]
fn boot_client_errors_abort_and_config_readback() {
    // 1. Repeated FW_DATA timeout stops after 2 attempts.
    let image = make_signed_image(773);
    let dev = FakeBootTransport::new();
    dev.fail(boot::REQ_FW_DATA, 0, BootFault::TimeoutBeforeAccept);
    dev.fail(boot::REQ_FW_DATA, 0, BootFault::TimeoutBeforeAccept);
    let client = BootClient::new(&dev).with_poll_interval(Duration::ZERO);
    assert!(matches!(
        client.upload_image(&image, &mut |_, _| {}),
        Err(XcanError::Timeout { .. })
    ));
    assert_eq!(dev.block_attempts(0), 2);
    assert_eq!(dev.block_attempts(1), 0);

    // 2. Abort transitions back to Idle even though Boot sets error=8.
    let aborted = client.abort().unwrap();
    assert_eq!(aborted.state, BootUpdateState::Idle);
    assert_eq!(aborted.error, 8);

    // 3. Boot error codes 1..=8 surface as XcanError::BootError.
    for code in 1..=8u8 {
        let dev_err = FakeBootTransport::new();
        dev_err
            .state
            .lock()
            .unwrap()
            .status_errors
            .insert(boot::REQ_FW_FINISH, code);
        let client_err = BootClient::new(&dev_err).with_poll_interval(Duration::ZERO);
        let err = client_err.upload_image(&image, &mut |_, _| {}).unwrap_err();
        match err {
            XcanError::BootError { code: got, detail } => {
                assert_eq!(got, code);
                assert_eq!(detail, boot::boot_error_detail(code));
            }
            other => panic!("expected BootError({code}), got {other:?}"),
        }
    }

    // 4. Config write + readback verification (good and mismatched readback).
    let dev_cfg = FakeBootTransport::new();
    let client_cfg = BootClient::new(&dev_cfg).with_poll_interval(Duration::ZERO);
    let new_cfg = BootConfig {
        hw_revision: 12,
        serial: "SN-2026-0001".to_string(),
        label: "lab-rig-A".to_string(),
    };
    client_cfg.write_config_verified(&new_cfg).unwrap();
    assert_eq!(client_cfg.read_config().unwrap(), new_cfg);

    dev_cfg.state.lock().unwrap().bad_readback = true;
    let changed_cfg = BootConfig {
        hw_revision: 99,
        serial: "SN-MISMATCH".to_string(),
        label: "bad".to_string(),
    };
    assert!(matches!(
        client_cfg.write_config_verified(&changed_cfg),
        Err(XcanError::Protocol(_))
    ));

    // 5. STALL and Disconnect on FW_DATA stop immediately without retry.
    let dev_stall = FakeBootTransport::new();
    dev_stall.fail(boot::REQ_FW_DATA, 0, BootFault::Stall);
    let client_stall = BootClient::new(&dev_stall).with_poll_interval(Duration::ZERO);
    assert!(matches!(
        client_stall.upload_image(&image, &mut |_, _| {}),
        Err(XcanError::Stall { .. })
    ));
    assert_eq!(dev_stall.block_attempts(0), 1);

    let dev_disc = FakeBootTransport::new();
    dev_disc.fail(boot::REQ_FW_DATA, 2, BootFault::Disconnect);
    let client_disc = BootClient::new(&dev_disc).with_poll_interval(Duration::ZERO);
    assert!(matches!(
        client_disc.upload_image(&image, &mut |_, _| {}),
        Err(XcanError::Disconnected { .. })
    ));
    assert_eq!(dev_disc.block_attempts(2), 1);

    // 6. Preflight signed image checks reject bad images before touching USB.
    let dev_preflight = FakeBootTransport::new();
    let client_pf = BootClient::new(&dev_preflight).with_poll_interval(Duration::ZERO);
    let bad_magic = vec![0u8; 773];
    let truncated = image[..image.len() - 1].to_vec();
    let too_large = make_signed_image(APP_CAPACITY + 1);
    for bad in [Vec::new(), bad_magic, truncated, too_large] {
        assert!(matches!(
            client_pf.upload_image(&bad, &mut |_, _| {}),
            Err(XcanError::InvalidArgument(_))
        ));
    }
    assert_eq!(dev_preflight.state.lock().unwrap().requests.len(), 0);
}

// ============================================================================
// Stream utilities: FrameRing, FrameFilter, StreamStats, CSV & JSONL roundtrip
// ============================================================================

fn sample_stream_frames() -> Vec<CanFrame> {
    vec![
        CanFrame {
            id: 0x123,
            extended: false,
            rtr: false,
            error: false,
            fd: false,
            brs: false,
            esi: false,
            overflow: false,
            direction: FrameDirection::Rx,
            timestamp_us: Some(1_000),
            data: vec![0x01, 0x02, 0x03],
        },
        CanFrame {
            id: 0x123,
            extended: true,
            rtr: true,
            error: false,
            fd: false,
            brs: false,
            esi: false,
            overflow: false,
            direction: FrameDirection::TxEcho,
            timestamp_us: None,
            data: vec![0x00, 0x00, 0x00, 0x00],
        },
        CanFrame {
            id: 0x18FE_E001,
            extended: true,
            rtr: false,
            error: false,
            fd: true,
            brs: true,
            esi: true,
            overflow: true,
            direction: FrameDirection::Rx,
            timestamp_us: Some(u32::MAX),
            data: (0u8..64).collect(),
        },
        CanFrame {
            id: 0x0000_0244,
            extended: false,
            rtr: false,
            error: true,
            fd: false,
            brs: false,
            esi: false,
            overflow: false,
            direction: FrameDirection::Error,
            timestamp_us: Some(55_555),
            data: vec![0, 0x10, 0x04, 0, 0, 0, 128, 96],
        },
        CanFrame {
            id: 0x000,
            extended: false,
            rtr: false,
            error: false,
            fd: false,
            brs: false,
            esi: false,
            overflow: false,
            direction: FrameDirection::Rx,
            timestamp_us: None,
            data: Vec::new(),
        },
    ]
}

#[test]
fn stream_csv_and_jsonl_roundtrip() {
    let frames = sample_stream_frames();

    assert_eq!(CSV_HEADER.split(',').count(), 11);
    for frame in &frames {
        let csv = format_csv_line(frame);
        assert_eq!(parse_csv_line(&csv).unwrap(), *frame);
        assert_eq!(parse_csv_line(&format!("{csv}\r\n")).unwrap(), *frame);

        let jsonl = format_jsonl_line(frame);
        assert_eq!(parse_jsonl_line(&jsonl).unwrap(), *frame);
    }

    // JSONL handles arbitrary key order and whitespace.
    let reordered = r#" { "data": "A0B1", "overflow": false, "esi": false, "brs": false, "fd": false, "error": false, "rtr": false, "extended": false, "id": 291, "direction": "rx", "timestamp_us": null } "#;
    let parsed_reordered = parse_jsonl_line(reordered).unwrap();
    assert_eq!(parsed_reordered.id, 0x123);
    assert_eq!(parsed_reordered.data, vec![0xA0, 0xB1]);
    assert_eq!(parsed_reordered.timestamp_us, None);

    // Invalid CSV/JSONL rejected.
    assert!(parse_csv_line("not,enough,columns").is_err());
    assert!(parse_csv_line("100,rx,0x123,false,false,false,false,false,false,false,ABC").is_err());
    assert!(parse_jsonl_line("{}").is_err());
    assert!(parse_jsonl_line("{\"id\":1} trailing").is_err());
}

#[test]
fn stream_ring_filter_and_stats() {
    let frames = sample_stream_frames();

    // FrameRing eviction and 0-capacity edge case.
    let mut ring = FrameRing::new(3);
    for frame in &frames {
        ring.push(frame.clone());
    }
    assert_eq!(ring.len(), 3);
    assert_eq!(ring.dropped(), 2);
    assert_eq!(ring.iter().next().unwrap().id, 0x18FE_E001);

    let mut zero_ring = FrameRing::new(0);
    zero_ring.push(frames[0].clone());
    assert_eq!(zero_ring.len(), 0);
    assert_eq!(zero_ring.dropped(), 1);

    // FrameFilter criteria.
    let fd_rx_filter = FrameFilter {
        id_range: Some((0x1800_0000, 0x18FF_FFFF)),
        id_mask: Some((0x18FE_0000, 0x1FFF_0000)),
        extended: Some(true),
        fd: Some(true),
        rtr: Some(false),
        error: Some(false),
        direction: Some(FrameDirection::Rx),
    };
    let matched: Vec<u32> = frames
        .iter()
        .filter(|f| fd_rx_filter.matches(f))
        .map(|f| f.id)
        .collect();
    assert_eq!(matched, vec![0x18FE_E001]);

    // StreamStats totals and byte-change diff mask (standard vs extended isolated).
    let mut stats = StreamStats::new();
    for frame in &frames {
        let _ = stats.record(frame);
    }
    assert_eq!(stats.rx_count(), 3);
    assert_eq!(stats.tx_count(), 1);
    assert_eq!(stats.err_count(), 1);
    assert_eq!(stats.total_count(), 5);
    assert_eq!(stats.id_count(0x123, false), 1);
    assert_eq!(stats.id_count(0x123, true), 1);

    // Next standard 0x123 frame changes byte 1 and adds byte 3.
    let mut next_123 = frames[0].clone();
    next_123.data = vec![0x01, 0xFF, 0x03, 0x04];
    assert_eq!(stats.changed_bytes_mask(&next_123), (1 << 1) | (1 << 3));
    assert_eq!(stats.record(&next_123), (1 << 1) | (1 << 3));
    assert_eq!(stats.changed_bytes_mask(&next_123), 0);
}

#[test]
fn stream_stats_keep_error_frames_out_of_id_history() {
    let data = CanFrame {
        id: 0x004,
        extended: false,
        rtr: false,
        error: false,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: None,
        data: vec![1; 8],
    };
    let error = CanFrame {
        error: true,
        direction: FrameDirection::Error,
        data: vec![0; 8],
        ..data.clone()
    };

    let mut stats = StreamStats::new();
    assert_eq!(stats.record(&data), 0);
    assert_eq!(stats.record(&error), 0);
    assert_eq!(stats.record(&data), 0);
    assert_eq!(stats.id_count(0x004, false), 2);
    assert_eq!((stats.rx_count(), stats.err_count()), (2, 1));
}

#[test]
fn stream_stats_ignore_remote_frame_payloads() {
    let data = CanFrame {
        id: 0x004,
        extended: false,
        rtr: false,
        error: false,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: None,
        data: vec![1; 8],
    };
    let remote = CanFrame {
        rtr: true,
        data: vec![0; 8],
        ..data.clone()
    };

    // A remote request before the first data frame, and one between equal data frames.
    let mut stats = StreamStats::new();
    for frame in [&remote, &data, &remote, &data] {
        assert_eq!(stats.record(frame), 0);
    }
    assert_eq!(stats.id_count(0x004, false), 4);
}
