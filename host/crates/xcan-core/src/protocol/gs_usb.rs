//! Interface 0 `gs_usb` control/data wire codec and STM32G431 FDCAN bit-timing calculator.
//!
//! Matches `module/gs_usb/gs_usb.h`, `module/gs_usb/gs_usb.c`,
//! `driver/bus/can_fdcan_limits.h`, and `driver/bus/fdcan_logic.c`.

use crate::error::{Result, XcanError};
use crate::types::{
    CanBitTiming, CanChannelConfig, CanFrame, CanModeFlags, CanState, FrameDirection,
};

// --- gs_usb vendor control request numbers (Linux drivers/net/can/usb/gs_usb.c) ---

pub const BREQ_HOST_FORMAT: u8 = 0;
pub const BREQ_BITTIMING: u8 = 1;
pub const BREQ_MODE: u8 = 2;
pub const BREQ_BERR: u8 = 3;
pub const BREQ_BT_CONST: u8 = 4;
pub const BREQ_DEVICE_CONFIG: u8 = 5;
pub const BREQ_TIMESTAMP: u8 = 6;
pub const BREQ_IDENTIFY: u8 = 7;
pub const BREQ_GET_USER_ID: u8 = 8;
pub const BREQ_SET_USER_ID: u8 = 9;
pub const BREQ_DATA_BITTIMING: u8 = 10;
pub const BREQ_BT_CONST_EXT: u8 = 11;
pub const BREQ_SET_TERM: u8 = 12;
pub const BREQ_GET_TERM: u8 = 13;
pub const BREQ_GET_STATE: u8 = 14;

// --- Wire protocol version and magic constants ---

pub const HOST_FORMAT_LE: u32 = 0x0000_BEEF;
pub const SW_VERSION: u32 = 2;
pub const HW_VERSION: u32 = 1;

// --- Mode command constants ---

pub const MODE_RESET: u32 = 0;
pub const MODE_START: u32 = 1;

// --- gs_usb feature and start-mode bits ---

pub const FEATURE_LISTEN_ONLY: u32 = 1 << 0;
pub const FEATURE_LOOP_BACK: u32 = 1 << 1;
pub const FEATURE_TRIPLE_SAMPLE: u32 = 1 << 2;
pub const FEATURE_ONE_SHOT: u32 = 1 << 3;
pub const FEATURE_HW_TIMESTAMP: u32 = 1 << 4;
pub const FEATURE_IDENTIFY: u32 = 1 << 5;
pub const FEATURE_USER_ID: u32 = 1 << 6;
pub const FEATURE_PAD_PKTS_TO_MAX_PKT_SIZE: u32 = 1 << 7;
pub const FEATURE_FD: u32 = 1 << 8;
pub const FEATURE_REQ_USB_QUIRK_LPC546XX: u32 = 1 << 9;
pub const FEATURE_BT_CONST_EXT: u32 = 1 << 10;
pub const FEATURE_TERMINATION: u32 = 1 << 11;
pub const FEATURE_BERR_REPORTING: u32 = 1 << 12;
pub const FEATURE_GET_STATE: u32 = 1 << 13;

// --- Bulk frame flags byte ---

pub const FLAG_OVERFLOW: u8 = 1 << 0;
pub const FLAG_FD: u8 = 1 << 1;
pub const FLAG_BRS: u8 = 1 << 2;
pub const FLAG_ESI: u8 = 1 << 3;
const KNOWN_FRAME_FLAGS: u8 = FLAG_OVERFLOW | FLAG_FD | FLAG_BRS | FLAG_ESI;

// --- Linux SocketCAN can_id bits and masks ---

pub const CAN_EFF_FLAG: u32 = 0x8000_0000;
pub const CAN_RTR_FLAG: u32 = 0x4000_0000;
pub const CAN_ERR_FLAG: u32 = 0x2000_0000;
pub const CAN_SFF_MASK: u32 = 0x0000_07FF;
pub const CAN_EFF_MASK: u32 = 0x1FFF_FFFF;

// --- Bulk frame echo_id and wire lengths ---

pub const ECHO_ID_RX: u32 = 0xFFFF_FFFF;
pub const HEADER_LEN: usize = 12;
pub const FRAME_LEN_CLASSIC: usize = 20;
pub const FRAME_LEN_CLASSIC_TS: usize = 24;
pub const FRAME_LEN_FD: usize = 76;
pub const FRAME_LEN_FD_TS: usize = 80;

// --- Control payload fixed lengths ---

pub const LEN_HOST_FORMAT: usize = 4;
pub const LEN_DEVICE_CONFIG: usize = 12;
pub const LEN_BT_CONST: usize = 40;
pub const LEN_BT_CONST_EXT: usize = 72;
pub const LEN_BITTIMING: usize = 20;
pub const LEN_MODE: usize = 8;
pub const LEN_TIMESTAMP: usize = 4;
pub const LEN_GET_STATE: usize = 12;

// --- STM32G431 FDCAN 48 MHz clock and limits (driver/bus/can_fdcan_limits.h) ---

pub const XCAN_FDCAN_CLOCK_HZ: u32 = 48_000_000;
pub const XCAN_NOMINAL_MIN_BITRATE: u32 = 20_000;
pub const XCAN_NOMINAL_MAX_BITRATE: u32 = 1_000_000;
pub const XCAN_DATA_MAX_BITRATE: u32 = 8_000_000;

/// Nominal bit-timing limits for STM32G431 FDCAN (`FDCAN_NBTP`).
pub const XCAN_NOMINAL_LIMITS: GsTimingLimits = GsTimingLimits {
    tseg1_min: 1,
    tseg1_max: 256,
    tseg2_min: 1,
    tseg2_max: 128,
    sjw_max: 128,
    brp_min: 1,
    brp_max: 512,
    brp_step: 1,
};

/// Data-phase bit-timing limits for STM32G431 FDCAN (`FDCAN_DBTP`, `brp <= 2` for TDC).
pub const XCAN_DATA_LIMITS: GsTimingLimits = GsTimingLimits {
    tseg1_min: 1,
    tseg1_max: 32,
    tseg2_min: 1,
    tseg2_max: 16,
    sjw_max: 16,
    brp_min: 1,
    brp_max: 2,
    brp_step: 1,
};

const FD_DLC_TO_LEN: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

/// Maximum relative bitrate tolerance (5 permille = 0.5%) accepted by `calculate_bit_timing`.
const MAX_BITRATE_ERROR_PERMILLE: u64 = 5;

/// Decoded `GS_USB_BREQ_DEVICE_CONFIG` response (12 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsDeviceConfig {
    pub reserved1: u8,
    pub reserved2: u8,
    pub reserved3: u8,
    /// Number of CAN channels minus 1 (`0` means 1 channel).
    pub icount: u8,
    pub sw_version: u32,
    pub hw_version: u32,
}

impl GsDeviceConfig {
    /// Total number of CAN channels exposed by the device.
    pub const fn channel_count(self) -> usize {
        self.icount as usize + 1
    }
}

/// Hardware bit-timing register limits from `BT_CONST` / `BT_CONST_EXT` (32 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsTimingLimits {
    pub tseg1_min: u32,
    pub tseg1_max: u32,
    pub tseg2_min: u32,
    pub tseg2_max: u32,
    pub sjw_max: u32,
    pub brp_min: u32,
    pub brp_max: u32,
    pub brp_step: u32,
}

/// Decoded `GS_USB_BREQ_BT_CONST` response (40 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsBtConst {
    pub feature: u32,
    pub fclk_can: u32,
    pub nominal: GsTimingLimits,
}

/// Decoded `GS_USB_BREQ_BT_CONST_EXT` response (72 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsBtConstExt {
    pub feature: u32,
    pub fclk_can: u32,
    pub nominal: GsTimingLimits,
    pub data: GsTimingLimits,
}

/// Decoded `GS_USB_BREQ_GET_STATE` response (12 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GsChannelState {
    pub state: CanState,
    pub rxerr: u32,
    pub txerr: u32,
}

fn read_le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn decode_timing_limits(data: &[u8]) -> GsTimingLimits {
    GsTimingLimits {
        tseg1_min: read_le_u32(data, 0),
        tseg1_max: read_le_u32(data, 4),
        tseg2_min: read_le_u32(data, 8),
        tseg2_max: read_le_u32(data, 12),
        sjw_max: read_le_u32(data, 16),
        brp_min: read_le_u32(data, 20),
        brp_max: read_le_u32(data, 24),
        brp_step: read_le_u32(data, 28),
    }
}

/// Convert [`CanModeFlags`] into the `gs_usb` `MODE_START` flags bitmask.
pub const fn mode_flags_to_wire(modes: CanModeFlags) -> u32 {
    let mut flags = 0u32;
    if modes.listen_only {
        flags |= FEATURE_LISTEN_ONLY;
    }
    if modes.loopback {
        flags |= FEATURE_LOOP_BACK;
    }
    if modes.one_shot {
        flags |= FEATURE_ONE_SHOT;
    }
    if modes.hw_timestamp {
        flags |= FEATURE_HW_TIMESTAMP;
    }
    if modes.fd {
        flags |= FEATURE_FD;
    }
    if modes.berr_reporting {
        flags |= FEATURE_BERR_REPORTING;
    }
    flags
}

/// Encode 4-byte `HOST_FORMAT` payload (`0x0000BEEF` little-endian).
pub const fn encode_host_format() -> [u8; LEN_HOST_FORMAT] {
    HOST_FORMAT_LE.to_le_bytes()
}

/// Decode 12-byte `DEVICE_CONFIG` response.
pub fn decode_device_config(data: &[u8]) -> Result<GsDeviceConfig> {
    if data.len() != LEN_DEVICE_CONFIG {
        return Err(XcanError::Protocol(format!(
            "gs_usb DEVICE_CONFIG must be {LEN_DEVICE_CONFIG} bytes, got {}",
            data.len()
        )));
    }
    Ok(GsDeviceConfig {
        reserved1: data[0],
        reserved2: data[1],
        reserved3: data[2],
        icount: data[3],
        sw_version: read_le_u32(data, 4),
        hw_version: read_le_u32(data, 8),
    })
}

/// Decode 40-byte `BT_CONST` response.
pub fn decode_bt_const(data: &[u8]) -> Result<GsBtConst> {
    if data.len() != LEN_BT_CONST {
        return Err(XcanError::Protocol(format!(
            "gs_usb BT_CONST must be {LEN_BT_CONST} bytes, got {}",
            data.len()
        )));
    }
    Ok(GsBtConst {
        feature: read_le_u32(data, 0),
        fclk_can: read_le_u32(data, 4),
        nominal: decode_timing_limits(&data[8..40]),
    })
}

/// Decode 72-byte `BT_CONST_EXT` response.
pub fn decode_bt_const_ext(data: &[u8]) -> Result<GsBtConstExt> {
    if data.len() != LEN_BT_CONST_EXT {
        return Err(XcanError::Protocol(format!(
            "gs_usb BT_CONST_EXT must be {LEN_BT_CONST_EXT} bytes, got {}",
            data.len()
        )));
    }
    Ok(GsBtConstExt {
        feature: read_le_u32(data, 0),
        fclk_can: read_le_u32(data, 4),
        nominal: decode_timing_limits(&data[8..40]),
        data: decode_timing_limits(&data[40..72]),
    })
}

/// Encode 20-byte `BITTIMING` / `DATA_BITTIMING` payload.
pub fn encode_bit_timing(timing: &CanBitTiming) -> [u8; LEN_BITTIMING] {
    let mut out = [0u8; LEN_BITTIMING];
    out[0..4].copy_from_slice(&timing.prop_seg.to_le_bytes());
    out[4..8].copy_from_slice(&timing.phase_seg1.to_le_bytes());
    out[8..12].copy_from_slice(&timing.phase_seg2.to_le_bytes());
    out[12..16].copy_from_slice(&timing.sjw.to_le_bytes());
    out[16..20].copy_from_slice(&timing.brp.to_le_bytes());
    out
}

/// Decode 20-byte `BITTIMING` / `DATA_BITTIMING` payload.
pub fn decode_bit_timing(data: &[u8]) -> Result<CanBitTiming> {
    if data.len() != LEN_BITTIMING {
        return Err(XcanError::Protocol(format!(
            "gs_usb BITTIMING must be {LEN_BITTIMING} bytes, got {}",
            data.len()
        )));
    }
    Ok(CanBitTiming {
        prop_seg: read_le_u32(data, 0),
        phase_seg1: read_le_u32(data, 4),
        phase_seg2: read_le_u32(data, 8),
        sjw: read_le_u32(data, 12),
        brp: read_le_u32(data, 16),
    })
}

/// Encode 8-byte `MODE` payload (`mode`, `flags`).
pub fn encode_mode(start: bool, flags: u32) -> [u8; LEN_MODE] {
    let mut out = [0u8; LEN_MODE];
    let mode = if start { MODE_START } else { MODE_RESET };
    out[0..4].copy_from_slice(&mode.to_le_bytes());
    out[4..8].copy_from_slice(&flags.to_le_bytes());
    out
}

/// Decode 8-byte `MODE` payload into `(mode, flags)`.
pub fn decode_mode(data: &[u8]) -> Result<(u32, u32)> {
    if data.len() != LEN_MODE {
        return Err(XcanError::Protocol(format!(
            "gs_usb MODE must be {LEN_MODE} bytes, got {}",
            data.len()
        )));
    }
    Ok((read_le_u32(data, 0), read_le_u32(data, 4)))
}

/// Decode 4-byte `TIMESTAMP` response (microseconds).
pub fn decode_timestamp(data: &[u8]) -> Result<u32> {
    if data.len() != LEN_TIMESTAMP {
        return Err(XcanError::Protocol(format!(
            "gs_usb TIMESTAMP must be {LEN_TIMESTAMP} bytes, got {}",
            data.len()
        )));
    }
    Ok(read_le_u32(data, 0))
}

/// Decode 12-byte `GET_STATE` response.
pub fn decode_channel_state(data: &[u8]) -> Result<GsChannelState> {
    if data.len() != LEN_GET_STATE {
        return Err(XcanError::Protocol(format!(
            "gs_usb GET_STATE must be {LEN_GET_STATE} bytes, got {}",
            data.len()
        )));
    }
    let raw_state = read_le_u32(data, 0);
    let state = u8::try_from(raw_state)
        .ok()
        .and_then(CanState::from_raw)
        .ok_or_else(|| XcanError::Protocol(format!("unknown gs_usb channel state {raw_state}")))?;
    Ok(GsChannelState {
        state,
        rxerr: read_le_u32(data, 4),
        txerr: read_le_u32(data, 8),
    })
}

/// Map CAN / CAN-FD DLC (`0..=8` classic, `0..=15` FD) to payload byte length.
pub fn dlc_to_len(dlc: u8, fd: bool) -> Result<usize> {
    if fd {
        FD_DLC_TO_LEN.get(usize::from(dlc)).copied().ok_or_else(|| {
            XcanError::Protocol(format!("invalid CAN-FD DLC {dlc} (expected 0..=15)"))
        })
    } else if dlc <= 8 {
        Ok(usize::from(dlc))
    } else {
        Err(XcanError::Protocol(format!(
            "invalid classic CAN DLC {dlc} (expected 0..=8)"
        )))
    }
}

/// Map payload byte length (`0..=8` classic; `0..=8, 12, 16, 20, 24, 32, 48, 64` FD) to DLC.
pub fn len_to_dlc(len: usize, fd: bool) -> Result<u8> {
    if !fd {
        if len <= 8 {
            return Ok(len as u8);
        }
        return Err(XcanError::InvalidArgument(format!(
            "classic CAN payload length {len} exceeds 8 bytes"
        )));
    }

    FD_DLC_TO_LEN
        .iter()
        .position(|&candidate| candidate == len)
        .map(|idx| idx as u8)
        .ok_or_else(|| {
            XcanError::InvalidArgument(format!(
                "invalid CAN-FD payload length {len} (must be 0..=8, 12, 16, 20, 24, 32, 48, or 64)"
            ))
        })
}

/// Encode a host-to-device `gs_usb` bulk OUT frame (20/24 B classic or 76/80 B FD).
pub fn encode_tx_frame(
    frame: &CanFrame,
    echo_id: u32,
    channel: u8,
    fd_mode: bool,
    hw_timestamp: bool,
) -> Result<Vec<u8>> {
    if echo_id == ECHO_ID_RX {
        return Err(XcanError::InvalidArgument(
            "TX echo_id must not equal ECHO_ID_RX (0xFFFFFFFF)".to_string(),
        ));
    }
    if frame.error {
        return Err(XcanError::InvalidArgument(
            "cannot transmit a CAN error frame".to_string(),
        ));
    }

    let id_limit = if frame.extended {
        CAN_EFF_MASK
    } else {
        CAN_SFF_MASK
    };
    if frame.id > id_limit {
        return Err(XcanError::InvalidArgument(format!(
            "CAN ID 0x{:X} exceeds {} limit 0x{id_limit:X}",
            frame.id,
            if frame.extended {
                "extended"
            } else {
                "standard"
            }
        )));
    }

    let (dlc, flags) = if frame.fd {
        if !fd_mode {
            return Err(XcanError::InvalidArgument(
                "cannot encode CAN-FD frame while channel is in classic mode".to_string(),
            ));
        }
        if frame.rtr {
            return Err(XcanError::InvalidArgument(
                "CAN-FD frames cannot set RTR".to_string(),
            ));
        }
        let dlc = len_to_dlc(frame.data.len(), true)?;
        let mut flags = FLAG_FD;
        if frame.brs {
            flags |= FLAG_BRS;
        }
        if frame.esi {
            flags |= FLAG_ESI;
        }
        (dlc, flags)
    } else {
        if frame.brs || frame.esi {
            return Err(XcanError::InvalidArgument(
                "classic CAN frames cannot set BRS or ESI".to_string(),
            ));
        }
        let dlc = len_to_dlc(frame.data.len(), false)?;
        (dlc, 0u8)
    };

    let wire_len = match (fd_mode, hw_timestamp) {
        (false, false) => FRAME_LEN_CLASSIC,
        (false, true) => FRAME_LEN_CLASSIC_TS,
        (true, false) => FRAME_LEN_FD,
        (true, true) => FRAME_LEN_FD_TS,
    };

    let mut wire_can_id = frame.id;
    if frame.extended {
        wire_can_id |= CAN_EFF_FLAG;
    }
    if frame.rtr {
        wire_can_id |= CAN_RTR_FLAG;
    }

    let mut out = vec![0u8; wire_len];
    out[0..4].copy_from_slice(&echo_id.to_le_bytes());
    out[4..8].copy_from_slice(&wire_can_id.to_le_bytes());
    out[8] = dlc;
    out[9] = channel;
    out[10] = flags;
    out[11] = 0;

    if !frame.rtr && !frame.data.is_empty() {
        out[HEADER_LEN..HEADER_LEN + frame.data.len()].copy_from_slice(&frame.data);
    }

    Ok(out)
}

fn decode_error_frame(
    data: &[u8],
    echo_id: u32,
    wire_can_id: u32,
    dlc: u8,
    flags: u8,
    timestamp_us: Option<u32>,
) -> Result<(CanFrame, u32)> {
    if (flags & (FLAG_FD | FLAG_BRS | FLAG_ESI)) != 0 {
        return Err(XcanError::Protocol(
            "CAN error frame must not carry FD/BRS/ESI flags".to_string(),
        ));
    }
    if echo_id != ECHO_ID_RX {
        return Err(XcanError::Protocol(format!(
            "CAN error frame must use ECHO_ID_RX, got 0x{echo_id:08X}"
        )));
    }
    let payload_len = dlc_to_len(dlc, false)?;
    let frame = CanFrame {
        id: wire_can_id & CAN_EFF_MASK,
        extended: false,
        rtr: false,
        error: true,
        fd: false,
        brs: false,
        esi: false,
        overflow: (flags & FLAG_OVERFLOW) != 0,
        direction: FrameDirection::Error,
        timestamp_us,
        data: data[HEADER_LEN..HEADER_LEN + payload_len].to_vec(),
    };
    Ok((frame, echo_id))
}

/// Decode a device-to-host `gs_usb` bulk IN frame (20/24 B classic or 76/80 B FD).
///
/// Returns `(CanFrame, echo_id)` where `echo_id == ECHO_ID_RX` indicates an RX or error frame.
pub fn decode_rx_frame(data: &[u8], hw_timestamp: bool) -> Result<(CanFrame, u32)> {
    let is_fd_wire_len = match (data.len(), hw_timestamp) {
        (FRAME_LEN_CLASSIC, false) | (FRAME_LEN_CLASSIC_TS, true) => false,
        (FRAME_LEN_FD, false) | (FRAME_LEN_FD_TS, true) => true,
        _ => {
            return Err(XcanError::Protocol(format!(
                "invalid gs_usb frame length {} (hw_timestamp={hw_timestamp})",
                data.len()
            )));
        }
    };

    let echo_id = read_le_u32(data, 0);
    let wire_can_id = read_le_u32(data, 4);
    let dlc = data[8];
    let channel = data[9];
    let flags = data[10];

    if channel != 0 {
        return Err(XcanError::Protocol(format!(
            "unsupported gs_usb channel {channel} (expected 0)"
        )));
    }
    if (flags & !KNOWN_FRAME_FLAGS) != 0 {
        return Err(XcanError::Protocol(format!(
            "unknown gs_usb frame flag bits 0x{flags:02X}"
        )));
    }

    let timestamp_us = hw_timestamp.then(|| read_le_u32(data, data.len() - 4));
    if (wire_can_id & CAN_ERR_FLAG) != 0 {
        return decode_error_frame(data, echo_id, wire_can_id, dlc, flags, timestamp_us);
    }

    let overflow = (flags & FLAG_OVERFLOW) != 0;
    let fd = (flags & FLAG_FD) != 0;
    let brs = (flags & FLAG_BRS) != 0;
    let esi = (flags & FLAG_ESI) != 0;
    let extended = (wire_can_id & CAN_EFF_FLAG) != 0;
    let rtr = (wire_can_id & CAN_RTR_FLAG) != 0;
    let raw_id = wire_can_id & CAN_EFF_MASK;

    if !extended && raw_id > CAN_SFF_MASK {
        return Err(XcanError::Protocol(format!(
            "standard CAN frame carries out-of-range ID 0x{raw_id:X}"
        )));
    }

    let payload_len = if fd {
        if !is_fd_wire_len {
            return Err(XcanError::Protocol(
                "FD flag set on classic-length gs_usb frame".to_string(),
            ));
        }
        if rtr {
            return Err(XcanError::Protocol(
                "CAN-FD frame must not set RTR flag".to_string(),
            ));
        }
        dlc_to_len(dlc, true)?
    } else {
        if brs || esi {
            return Err(XcanError::Protocol(
                "classic CAN frame must not set BRS or ESI flags".to_string(),
            ));
        }
        dlc_to_len(dlc, false)?
    };

    let direction = if echo_id == ECHO_ID_RX {
        FrameDirection::Rx
    } else {
        FrameDirection::TxEcho
    };

    let payload = if rtr {
        vec![0u8; payload_len]
    } else {
        data[HEADER_LEN..HEADER_LEN + payload_len].to_vec()
    };

    Ok((
        CanFrame {
            id: raw_id,
            extended,
            rtr,
            error: false,
            fd,
            brs,
            esi,
            overflow,
            direction,
            timestamp_us,
            data: payload,
        },
        echo_id,
    ))
}

fn validate_limits(limits: &GsTimingLimits) -> Result<()> {
    if limits.brp_step == 0
        || limits.brp_min == 0
        || limits.brp_min > limits.brp_max
        || limits.tseg1_min == 0
        || limits.tseg1_min > limits.tseg1_max
        || limits.tseg2_min == 0
        || limits.tseg2_min > limits.tseg2_max
        || limits.sjw_max == 0
    {
        return Err(XcanError::InvalidArgument(format!(
            "invalid gs_usb timing limits: {limits:?}"
        )));
    }
    Ok(())
}

/// Check whether `timing` fits within `limits` (matching `gs_usb.c::is_timing_valid`
/// and `fdcan_logic.c::timing_fits`).
pub fn timing_fits(timing: &CanBitTiming, limits: &GsTimingLimits) -> bool {
    if validate_limits(limits).is_err() {
        return false;
    }
    if timing.prop_seg > limits.tseg1_max || timing.phase_seg1 > limits.tseg1_max {
        return false;
    }
    let Some(tseg1) = timing.prop_seg.checked_add(timing.phase_seg1) else {
        return false;
    };
    if tseg1 < limits.tseg1_min || tseg1 > limits.tseg1_max {
        return false;
    }
    if timing.phase_seg2 < limits.tseg2_min || timing.phase_seg2 > limits.tseg2_max {
        return false;
    }
    if timing.sjw == 0 || timing.sjw > limits.sjw_max || timing.sjw > timing.phase_seg2 {
        return false;
    }
    if timing.brp == 0 || timing.brp < limits.brp_min || timing.brp > limits.brp_max {
        return false;
    }
    (timing.brp - limits.brp_min).is_multiple_of(limits.brp_step)
}

fn bit_clocks(timing: &CanBitTiming) -> Option<u64> {
    let tq = 1u64
        .checked_add(u64::from(timing.prop_seg))?
        .checked_add(u64::from(timing.phase_seg1))?
        .checked_add(u64::from(timing.phase_seg2))?;
    tq.checked_mul(u64::from(timing.brp))
}

#[derive(Clone, Copy)]
struct TimingCandidate {
    rate_err: u64,
    sp_err_num: u64,
    tq: u64,
    brp: u32,
    tseg1: u32,
    tseg2: u32,
}

fn is_better_candidate(cand: TimingCandidate, prev: TimingCandidate) -> bool {
    if cand.rate_err == prev.rate_err {
        let lhs = u128::from(cand.sp_err_num) * u128::from(prev.tq);
        let rhs = u128::from(prev.sp_err_num) * u128::from(cand.tq);
        if lhs == rhs {
            if cand.brp == prev.brp {
                // Prefer slightly larger phase_seg2 when sample-point error ties.
                cand.tseg2 > prev.tseg2
            } else {
                cand.brp < prev.brp
            }
        } else {
            lhs < rhs
        }
    } else {
        cand.rate_err < prev.rate_err
    }
}

fn evaluate_tq_candidates(
    clock: u64,
    target_rate: u64,
    target_sp: u64,
    brp: u32,
    limits: &GsTimingLimits,
    best: &mut Option<TimingCandidate>,
) {
    let tq_min = 1u64 + u64::from(limits.tseg1_min) + u64::from(limits.tseg2_min);
    let tq_max = 1u64 + u64::from(limits.tseg1_max) + u64::from(limits.tseg2_max);
    let denom = target_rate.saturating_mul(u64::from(brp));
    if denom == 0 {
        return;
    }

    let approx_tq = clock / denom;
    for tq in [approx_tq.saturating_sub(1), approx_tq, approx_tq + 1] {
        if tq < tq_min || tq > tq_max {
            continue;
        }
        let total_clocks = tq.saturating_mul(u64::from(brp));
        if total_clocks == 0 {
            continue;
        }
        let actual_rate = (clock + total_clocks / 2) / total_clocks;
        let rate_err = actual_rate.abs_diff(target_rate);

        // Reject excessive bitrate error (e.g. 5 Mbit/s on a 48 MHz clock).
        if rate_err.saturating_mul(1000) > target_rate.saturating_mul(MAX_BITRATE_ERROR_PERMILLE) {
            continue;
        }

        let tseg1_lo =
            u64::from(limits.tseg1_min).max(tq.saturating_sub(1 + u64::from(limits.tseg2_max)));
        let tseg1_hi =
            u64::from(limits.tseg1_max).min(tq.saturating_sub(1 + u64::from(limits.tseg2_min)));
        if tseg1_lo > tseg1_hi {
            continue;
        }

        let ideal_tseg1 = (tq * target_sp + 500) / 1000;
        let base = ideal_tseg1.saturating_sub(1);
        for tseg1 in [
            base.saturating_sub(1).clamp(tseg1_lo, tseg1_hi),
            base.clamp(tseg1_lo, tseg1_hi),
            (base + 1).clamp(tseg1_lo, tseg1_hi),
        ] {
            let tseg2 = tq - 1 - tseg1;
            if tseg2 < u64::from(limits.tseg2_min) || tseg2 > u64::from(limits.tseg2_max) {
                continue;
            }
            let cand = TimingCandidate {
                rate_err,
                sp_err_num: ((1 + tseg1) * 1000).abs_diff(target_sp * tq),
                tq,
                brp,
                tseg1: tseg1 as u32,
                tseg2: tseg2 as u32,
            };
            if best.is_none_or(|prev| is_better_candidate(cand, prev)) {
                *best = Some(cand);
            }
        }
    }
}

/// Calculate CAN/CAN-FD bit-timing registers for a given kernel clock, target bitrate,
/// desired sample point (in permille, e.g. `800` for 80.0%), and hardware register limits.
///
/// Uses integer-only arithmetic. Rejects solutions whose bitrate deviates by more than 0.5%.
pub fn calculate_bit_timing(
    clock_hz: u32,
    bitrate: u32,
    sample_point_permille: u16,
    limits: &GsTimingLimits,
) -> Result<CanBitTiming> {
    if clock_hz == 0 || bitrate == 0 {
        return Err(XcanError::InvalidArgument(format!(
            "clock_hz ({clock_hz}) and bitrate ({bitrate}) must be positive"
        )));
    }
    if !(500..=950).contains(&sample_point_permille) {
        return Err(XcanError::InvalidArgument(format!(
            "sample_point_permille {sample_point_permille} out of supported range 500..=950"
        )));
    }
    validate_limits(limits)?;

    let mut best: Option<TimingCandidate> = None;
    let mut brp = limits.brp_min;
    loop {
        evaluate_tq_candidates(
            u64::from(clock_hz),
            u64::from(bitrate),
            u64::from(sample_point_permille),
            brp,
            limits,
            &mut best,
        );
        match brp.checked_add(limits.brp_step) {
            Some(next) if next <= limits.brp_max => brp = next,
            _ => break,
        }
    }

    let chosen = best.ok_or_else(|| {
        XcanError::InvalidArgument(format!(
            "cannot derive valid bit timing for {bitrate} bit/s at {clock_hz} Hz within hardware limits"
        ))
    })?;

    let prop_seg = chosen.tseg1 / 2;
    let phase_seg1 = chosen.tseg1 - prop_seg;
    let phase_seg2 = chosen.tseg2;
    let sjw = (phase_seg2 / 2).max(1).min(limits.sjw_max).min(phase_seg2);

    let timing = CanBitTiming {
        prop_seg,
        phase_seg1,
        phase_seg2,
        sjw,
        brp: chosen.brp,
    };

    if !timing_fits(&timing, limits) {
        return Err(XcanError::InvalidArgument(format!(
            "derived bit timing failed limits check for {bitrate} bit/s"
        )));
    }

    Ok(timing)
}

/// Validate a [`CanChannelConfig`] against STM32G431 48 MHz FDCAN constraints
/// (`driver/bus/fdcan_logic.c::fdcan_validate_config`), returning the computed TDCO offset.
pub fn validate_fdcan_config(config: &CanChannelConfig) -> Result<u32> {
    if config.modes.listen_only && config.modes.loopback {
        return Err(XcanError::InvalidArgument(
            "listen_only and loopback modes cannot be enabled simultaneously".to_string(),
        ));
    }
    if !timing_fits(&config.nominal, &XCAN_NOMINAL_LIMITS) {
        return Err(XcanError::InvalidArgument(
            "nominal bit timing violates STM32G431 FDCAN limits".to_string(),
        ));
    }

    let nominal_clocks = bit_clocks(&config.nominal).ok_or_else(|| {
        XcanError::InvalidArgument("nominal bit timing overflows clock count".to_string())
    })?;
    let min_nominal_clocks = u64::from(XCAN_FDCAN_CLOCK_HZ / XCAN_NOMINAL_MAX_BITRATE);
    let max_nominal_clocks = u64::from(XCAN_FDCAN_CLOCK_HZ / XCAN_NOMINAL_MIN_BITRATE);
    if nominal_clocks < min_nominal_clocks || nominal_clocks > max_nominal_clocks {
        return Err(XcanError::InvalidArgument(format!(
            "nominal bit clocks {nominal_clocks} outside allowed range {min_nominal_clocks}..={max_nominal_clocks}"
        )));
    }

    let mut tdco = 0u32;
    if config.modes.fd {
        let Some(data) = config.data else {
            return Err(XcanError::InvalidArgument(
                "FD mode requires data bit timing".to_string(),
            ));
        };
        if !timing_fits(&data, &XCAN_DATA_LIMITS) {
            return Err(XcanError::InvalidArgument(
                "data bit timing violates STM32G431 FDCAN limits (brp <= 2)".to_string(),
            ));
        }
        let data_clocks = bit_clocks(&data).ok_or_else(|| {
            XcanError::InvalidArgument("data bit timing overflows clock count".to_string())
        })?;
        let min_data_clocks = u64::from(XCAN_FDCAN_CLOCK_HZ / XCAN_DATA_MAX_BITRATE);
        if data_clocks > nominal_clocks || data_clocks < min_data_clocks {
            return Err(XcanError::InvalidArgument(format!(
                "data bit clocks {data_clocks} outside allowed range {min_data_clocks}..={nominal_clocks}"
            )));
        }
        if data_clocks < min_nominal_clocks {
            tdco = (1 + data.prop_seg + data.phase_seg1) * data.brp;
        }
    } else if config.data.is_some() {
        return Err(XcanError::InvalidArgument(
            "data bit timing provided while FD mode is disabled".to_string(),
        ));
    }

    Ok(tdco)
}

/// Build an X-CAN STM32G431 (48 MHz FDCAN) [`CanChannelConfig`] guaranteed to satisfy
/// firmware `fdcan_validate_config`.
///
/// - Nominal bitrate: `20_000..=1_000_000` bit/s.
/// - Data bitrate (when `modes.fd` is enabled): `1_000_000`, `2_000_000`, `4_000_000`,
///   or `8_000_000` bit/s with `brp <= 2` (`5_000_000` and unsupported combinations rejected).
pub fn xcan_channel_config(
    nominal_bitrate: u32,
    data_bitrate: Option<u32>,
    sample_point_permille: u16,
    modes: CanModeFlags,
) -> Result<CanChannelConfig> {
    if modes.listen_only && modes.loopback {
        return Err(XcanError::InvalidArgument(
            "listen_only and loopback modes are mutually exclusive".to_string(),
        ));
    }

    if !(XCAN_NOMINAL_MIN_BITRATE..=XCAN_NOMINAL_MAX_BITRATE).contains(&nominal_bitrate) {
        return Err(XcanError::InvalidArgument(format!(
            "nominal bitrate {nominal_bitrate} bit/s outside supported range {XCAN_NOMINAL_MIN_BITRATE}..={XCAN_NOMINAL_MAX_BITRATE}"
        )));
    }

    let data_timing = match (modes.fd, data_bitrate) {
        (false, None) => None,
        (false, Some(_)) => {
            return Err(XcanError::InvalidArgument(
                "data_bitrate requires modes.fd = true".to_string(),
            ));
        }
        (true, None) => {
            return Err(XcanError::InvalidArgument(
                "modes.fd = true requires data_bitrate (1/2/4/8 Mbit/s)".to_string(),
            ));
        }
        (true, Some(dbr)) => {
            if !matches!(dbr, 1_000_000 | 2_000_000 | 4_000_000 | 8_000_000) {
                return Err(XcanError::InvalidArgument(format!(
                    "unsupported CAN-FD data bitrate {dbr} bit/s on 48 MHz FDCAN (supported: 1M, 2M, 4M, 8M)"
                )));
            }
            if dbr < nominal_bitrate {
                return Err(XcanError::InvalidArgument(format!(
                    "data bitrate {dbr} bit/s cannot be lower than nominal bitrate {nominal_bitrate} bit/s"
                )));
            }
            Some(calculate_bit_timing(
                XCAN_FDCAN_CLOCK_HZ,
                dbr,
                sample_point_permille,
                &XCAN_DATA_LIMITS,
            )?)
        }
    };

    let nominal = calculate_bit_timing(
        XCAN_FDCAN_CLOCK_HZ,
        nominal_bitrate,
        sample_point_permille,
        &XCAN_NOMINAL_LIMITS,
    )?;

    let config = CanChannelConfig {
        nominal,
        data: data_timing,
        modes,
    };

    let _ = validate_fdcan_config(&config)?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dlc_mapping_matches_iso_11898() {
        let expected = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];
        for (dlc, &len) in expected.iter().enumerate() {
            assert_eq!(dlc_to_len(dlc as u8, true).unwrap(), len);
            assert_eq!(len_to_dlc(len, true).unwrap(), dlc as u8);
        }
        assert!(dlc_to_len(9, false).is_err());
        assert!(dlc_to_len(16, true).is_err());
        assert!(len_to_dlc(9, false).is_err());
        assert!(len_to_dlc(63, true).is_err());
    }

    #[test]
    fn xcan_48mhz_bit_timing_supported_and_rejected() {
        for nom in [20_000, 125_000, 250_000, 500_000, 1_000_000] {
            let cfg = xcan_channel_config(nom, None, 800, CanModeFlags::default()).unwrap();
            let clocks = bit_clocks(&cfg.nominal).unwrap();
            assert_eq!(u64::from(XCAN_FDCAN_CLOCK_HZ) / clocks, u64::from(nom));
            assert_eq!(validate_fdcan_config(&cfg).unwrap(), 0);
        }

        let fd_modes = CanModeFlags {
            fd: true,
            hw_timestamp: true,
            ..CanModeFlags::default()
        };
        for data_rate in [1_000_000, 2_000_000, 4_000_000, 8_000_000] {
            let cfg = xcan_channel_config(500_000, Some(data_rate), 750, fd_modes).unwrap();
            let data = cfg.data.unwrap();
            assert!(data.brp <= 2);
            let clocks = bit_clocks(&data).unwrap();
            assert_eq!(
                u64::from(XCAN_FDCAN_CLOCK_HZ) / clocks,
                u64::from(data_rate)
            );
            let tdco = validate_fdcan_config(&cfg).unwrap();
            if data_rate > 1_000_000 {
                assert!(tdco > 0);
            } else {
                assert_eq!(tdco, 0);
            }
        }

        // 5 Mbit/s is unachievable cleanly on 48 MHz FDCAN and must be rejected.
        assert!(xcan_channel_config(500_000, Some(5_000_000), 750, fd_modes).is_err());
        assert!(
            calculate_bit_timing(XCAN_FDCAN_CLOCK_HZ, 5_000_000, 750, &XCAN_DATA_LIMITS).is_err()
        );
        // Incompatible modes rejected.
        let bad_modes = CanModeFlags {
            listen_only: true,
            loopback: true,
            ..CanModeFlags::default()
        };
        assert!(xcan_channel_config(500_000, None, 800, bad_modes).is_err());
    }
}
