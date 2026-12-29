//! JCAN (JTool-CAN) USB protocol, see `docs/protocol/jcan.md`.
//!
//! The vendor publishes no protocol description. This one was worked out from USB captures and
//! checked against firmware of December 2026.

use crate::error::{Result, XcanError};
use crate::protocol::gs_usb::{self, GsTimingLimits};
use crate::types::{CanBitTiming, CanChannelConfig, CanFrame, CanModeFlags, FrameDirection};

/// FDCAN kernel clock, measured against X-CAN at 500 kbit/s.
pub const CLOCK_HZ: u32 = 120_000_000;
/// Frames the device can hold. It drops further ones but still reports success.
pub const TX_QUEUE_LEN: usize = 3;

pub const NOMINAL_LIMITS: GsTimingLimits = GsTimingLimits {
    tseg1_min: 2,
    tseg1_max: 256,
    tseg2_min: 2,
    tseg2_max: 128,
    sjw_max: 128,
    brp_min: 1,
    brp_max: 512,
    brp_step: 1,
};
pub const DATA_LIMITS: GsTimingLimits = GsTimingLimits {
    tseg1_min: 1,
    tseg1_max: 32,
    tseg2_min: 1,
    tseg2_max: 16,
    sjw_max: 16,
    brp_min: 1,
    brp_max: 32,
    brp_step: 1,
};

pub const MODULE_PARAM: u8 = 0;
pub const MODULE_CAN: u8 = 5;
pub const PARAM_GET: u8 = 1;
pub const PARAM_SET: u8 = 2;
pub const CAN_SEND: u8 = 0;
pub const CAN_START: u8 = 1;
pub const CAN_STOP: u8 = 2;
/// Command byte of the messages the device sends on its own.
pub const CAN_EVENTS: u8 = 0xff;

pub const MODE_NORMAL: u8 = 0;
pub const MODE_SILENT: u8 = 1;
pub const MODE_SILENT_LOOPBACK: u8 = 3;

pub const PARAM_NOMINAL_TIMING: &str = "can_customval";
pub const PARAM_DATA_TIMING: &str = "fd_customval";
/// 0 is ISO CAN FD, 1 is Bosch CAN FD.
pub const PARAM_FD_STANDARD: &str = "standard";
pub const PARAM_TERMINATION: &str = "term_res";
pub const PARAM_BUS_OFF_RECOVERY: &str = "busoff_recovery";
pub const PARAM_RETRANSMIT: &str = "auto_retrans";

const MAGIC: u8 = 0x4a;
const DIR_REQUEST: u8 = 0;
const DIR_RESPONSE: u8 = 1;
pub const HEADER_LEN: usize = 6;
pub(crate) const SEND_LEN: usize = 73;

const RECORD_MARK: u8 = 0xff;
const RECORD_FRAME: u8 = 0xaa;
const RECORD_COUNTERS: u8 = 0xab;
const RECORD_ERROR: u8 = 0xac;
const RECORD_STATUS: u8 = 0xad;
const RECORD_STATS: u8 = 0xae;
const RECORD_TX_DONE: u8 = 0xb0;
/// Mark, tag, flags, ID, and a timestamp that current firmware leaves at zero.
const FRAME_HEADER_LEN: usize = 9;

const FRAME_EXTENDED: u8 = 1 << 7;
const FRAME_BRS: u8 = 1 << 6;
const FRAME_REMOTE: u8 = 1 << 5;
const FRAME_FD: u8 = 1 << 4;

/// Bits of [`Event::Status`].
pub const STATUS_WARNING: u8 = 1 << 0;
pub const STATUS_PASSIVE: u8 = 1 << 1;
pub const STATUS_BUS_OFF: u8 = 1 << 2;
/// Bus-off with automatic recovery in progress.
pub const STATUS_RECOVERING: u8 = 1 << 3;

/// One record of the device's event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Frame(CanFrame),
    /// Error counters.
    Counters {
        tx: u8,
        rx: u8,
    },
    /// FDCAN last error code: 1 stuff, 2 form, 3 ACK, 4 bit recessive, 5 bit dominant, 6 CRC.
    BusError(u8),
    /// `STATUS_*` bits, sent on change.
    Status(u8),
    /// Traffic of the last second; load is in 0.01 %.
    Stats {
        tx: u16,
        rx: u16,
        load: u16,
    },
    /// Frames sent since the last such record. After a pause it follows the frame at once, in
    /// steady traffic it comes every 100 ms.
    TxDone(u16),
}

fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| {
            (crc << 1) ^ if crc & 0x80 != 0 { 0x07 } else { 0 }
        })
    })
}

pub fn encode_request(module: u8, command: u8, payload: &[u8]) -> Vec<u8> {
    let length = (payload.len() as u16).to_le_bytes();
    let mut out = vec![MAGIC, module, DIR_REQUEST, command, length[0], length[1]];
    out.extend_from_slice(payload);
    out
}

/// Return the payload if `data` is the response to this request, `None` if it belongs to another.
pub fn decode_response(data: &[u8], module: u8, command: u8) -> Result<Option<&[u8]>> {
    let (Some(header), Some(payload)) = (data.get(..HEADER_LEN), data.get(HEADER_LEN..)) else {
        return Err(malformed("response", data));
    };
    if header[0] != MAGIC
        || header[2] != DIR_RESPONSE
        || usize::from(u16::from_le_bytes([header[4], header[5]])) != payload.len()
    {
        return Err(malformed("response", data));
    }
    Ok((header[1] == module && header[3] == command).then_some(payload))
}

pub fn encode_param_name(name: &str) -> Vec<u8> {
    let mut out = name.as_bytes().to_vec();
    out.push(0);
    out
}

/// Extract the value from a `PARAM_GET` response payload.
pub fn decode_param_value(payload: &[u8]) -> Result<&[u8]> {
    const VALUE_OFFSET: usize = 17;
    let value = match payload {
        [1, _, _, _, _, low, high, ..] => {
            let length = usize::from(u16::from_le_bytes([*low, *high]));
            payload.get(VALUE_OFFSET..VALUE_OFFSET + length)
        }
        _ => None,
    };
    value.ok_or_else(|| malformed("parameter", payload))
}

/// Encode a timing parameter; the leading 1 selects it over the preset bitrates.
pub fn encode_bit_timing(timing: &CanBitTiming) -> Vec<u8> {
    [
        1,
        timing.brp,
        timing.sjw,
        timing.prop_seg + timing.phase_seg1,
        timing.phase_seg2,
    ]
    .iter()
    .flat_map(|&field| (field as u16).to_le_bytes())
    .collect()
}

/// Build a channel configuration from bitrates and one sample point for both phases.
pub fn channel_config(
    bitrate: u32,
    data_bitrate: Option<u32>,
    sample_point_permille: u16,
    modes: CanModeFlags,
) -> Result<CanChannelConfig> {
    let timing = |bitrate, limits| {
        gs_usb::calculate_bit_timing(CLOCK_HZ, bitrate, sample_point_permille, limits)
    };
    let config = CanChannelConfig {
        nominal: timing(bitrate, &NOMINAL_LIMITS)?,
        data: data_bitrate
            .map(|bitrate| timing(bitrate, &DATA_LIMITS))
            .transpose()?,
        modes,
    };
    validate_config(&config)?;
    Ok(config)
}

pub fn validate_config(config: &CanChannelConfig) -> Result<()> {
    let modes = config.modes;
    if modes.one_shot || modes.hw_timestamp {
        return Err(XcanError::Unsupported(
            "JCAN one-shot mode and hardware timestamps".into(),
        ));
    }
    if modes.listen_only && modes.loopback {
        return Err(XcanError::InvalidArgument(
            "listen_only and loopback modes cannot be enabled simultaneously".into(),
        ));
    }
    if modes.fd != config.data.is_some() {
        return Err(XcanError::InvalidArgument(
            "FD mode and data bit timing must be given together".into(),
        ));
    }
    if !gs_usb::timing_fits(&config.nominal, &NOMINAL_LIMITS)
        || config
            .data
            .is_some_and(|data| !gs_usb::timing_fits(&data, &DATA_LIMITS))
    {
        return Err(XcanError::InvalidArgument(
            "bit timing violates JCAN limits".into(),
        ));
    }
    Ok(())
}

/// Encode the payload of a `CAN_SEND` request.
pub fn encode_frame(frame: &CanFrame, fd_mode: bool) -> Result<[u8; SEND_LEN]> {
    // JCAN frames obey the same rules as gs_usb frames, except that ESI cannot be set.
    gs_usb::encode_tx_frame(frame, 0, 0, fd_mode, false)?;
    if frame.esi {
        return Err(XcanError::Unsupported("sending ESI with JCAN".into()));
    }
    let mut out = [0; SEND_LEN];
    out[0] = u8::from(frame.fd);
    out[1] = u8::from(frame.rtr);
    out[2] = u8::from(frame.brs);
    out[3] = u8::from(frame.extended);
    out[4..8].copy_from_slice(&frame.id.to_le_bytes());
    out[8] = frame.data.len() as u8;
    if !frame.rtr {
        out[9..9 + frame.data.len()].copy_from_slice(&frame.data);
    }
    Ok(out)
}

/// Longest time a frame can occupy the bus without errors, in nanoseconds.
pub fn max_frame_ns(frame: &CanFrame, config: &CanChannelConfig) -> u64 {
    let bit_clocks = |timing: &CanBitTiming| {
        u64::from(1 + timing.prop_seg + timing.phase_seg1 + timing.phase_seg2)
            * u64::from(timing.brp)
    };
    let nominal = bit_clocks(&config.nominal);
    let data = match &config.data {
        Some(data) if frame.brs => bit_clocks(data),
        _ => nominal,
    };
    let payload = if frame.rtr {
        0
    } else {
        8 * frame.data.len() as u64
    };
    // Up to one stuff bit per four bits, then CRC delimiter, ACK, EOF, and intermission.
    let stuffed = |bits: u64| bits + bits / 4;
    let id_bits = if frame.extended { 32 } else { 12 };
    let clocks = if frame.fd {
        // IDE, FDF, res, BRS | ESI, DLC, payload, stuff count, CRC and fixed stuff bits.
        (stuffed(id_bits + 6) + 13) * nominal + (stuffed(5 + payload) + 32) * data
    } else {
        (stuffed(id_bits + 7 + payload + 15) + 13) * nominal
    };
    clocks * 1_000_000_000 / u64::from(CLOCK_HZ)
}

/// Splits the event endpoint's byte stream into records.
///
/// Records can continue in the next message. After damaged data the decoder looks for the next
/// valid record and marks the next frame with `overflow`.
#[derive(Debug, Default)]
pub struct EventDecoder {
    messages: Vec<u8>,
    records: Vec<u8>,
    damaged: bool,
}

impl EventDecoder {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Event> {
        self.messages.extend_from_slice(data);
        let mut at = 0;
        while let Some(rest) = self.messages.get(at..).filter(|rest| !rest.is_empty()) {
            let expected = [MAGIC, MODULE_CAN, DIR_RESPONSE, CAN_EVENTS];
            if !rest.iter().zip(&expected).all(|(a, b)| a == b) {
                self.damaged = true;
                at += 1;
                continue;
            }
            let Some(header) = rest.get(..HEADER_LEN) else {
                break;
            };
            let end = HEADER_LEN + usize::from(u16::from_le_bytes([header[4], header[5]]));
            let Some(payload) = rest.get(HEADER_LEN..end) else {
                break;
            };
            self.records.extend_from_slice(payload);
            at += end;
        }
        self.messages.drain(..at);

        let mut events = Vec::new();
        let mut at = 0;
        while at < self.records.len() {
            let rest = &self.records[at..];
            let Some(length) = record_len(rest) else {
                self.damaged = true;
                at += 1;
                continue;
            };
            let Some(record) = rest.get(..length) else {
                break;
            };
            let (body, crc) = record.split_at(length - 1);
            if crc8(body) != crc[0] {
                self.damaged = true;
                at += 1;
                continue;
            }
            let mut event = decode_record(body);
            if let Event::Frame(frame) = &mut event {
                frame.overflow = std::mem::take(&mut self.damaged);
            }
            events.push(event);
            at += length;
        }
        self.records.drain(..at);
        events
    }
}

/// Length of the record at the start of `data`, `None` if no record can start there. A record
/// that is cut off has a length beyond `data`.
fn record_len(data: &[u8]) -> Option<usize> {
    if data[0] != RECORD_MARK {
        return None;
    }
    match data.get(1) {
        None => Some(2),
        Some(&RECORD_FRAME) => Some(match data.get(2) {
            None => 3,
            Some(&flags) => FRAME_HEADER_LEN + frame_data_len(flags)? + 1,
        }),
        Some(&(RECORD_COUNTERS | RECORD_TX_DONE)) => Some(5),
        Some(&(RECORD_ERROR | RECORD_STATUS)) => Some(4),
        Some(&RECORD_STATS) => Some(9),
        Some(_) => None,
    }
}

fn frame_data_len(flags: u8) -> Option<usize> {
    if flags & FRAME_REMOTE != 0 {
        return Some(0);
    }
    gs_usb::dlc_to_len(flags & 0x0f, flags & FRAME_FD != 0).ok()
}

/// Decode a complete record without its CRC.
fn decode_record(body: &[u8]) -> Event {
    let word = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
    match body[1] {
        RECORD_COUNTERS => Event::Counters {
            tx: body[2],
            rx: body[3],
        },
        RECORD_ERROR => Event::BusError(body[2]),
        RECORD_STATUS => Event::Status(body[2]),
        RECORD_STATS => Event::Stats {
            tx: word(2),
            rx: word(4),
            load: word(6),
        },
        RECORD_TX_DONE => Event::TxDone(word(2)),
        // `record_len` admits no other tag.
        _ => {
            let flags = body[2];
            let rtr = flags & FRAME_REMOTE != 0;
            Event::Frame(CanFrame {
                id: u32::from_le_bytes([body[3], body[4], body[5], body[6]]),
                extended: flags & FRAME_EXTENDED != 0,
                rtr,
                error: false,
                fd: flags & FRAME_FD != 0,
                brs: flags & FRAME_BRS != 0,
                esi: false,
                overflow: false,
                direction: FrameDirection::Rx,
                timestamp_us: None,
                // Like gs_usb, a remote frame carries its DLC as the length of a zero payload.
                data: if rtr {
                    vec![0; usize::from(flags & 0x0f).min(8)]
                } else {
                    body[FRAME_HEADER_LEN..].to_vec()
                },
            })
        }
    }
}

fn malformed(what: &str, data: &[u8]) -> XcanError {
    let start = &data[..data.len().min(16)];
    XcanError::Protocol(format!("malformed JCAN {what}: {start:02x?}"))
}
