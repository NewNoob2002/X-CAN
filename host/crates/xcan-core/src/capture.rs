//! Frame text syntax and capture output shared by the session and command line.

use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::protocol::gs_usb::{CAN_ERR_FLAG, len_to_dlc};
use crate::stream::{
    CSV_HEADER, decode_hex, encode_hex, format_csv_line, format_jsonl_line, hex_nibble,
    validate_parsed_frame,
};
use crate::{CanFrame, FrameDirection, Result, XcanError};

/// A frame and the host wall-clock time at which the session observed it. The frame's
/// `timestamp_us` is still the device clock, when available, and may wrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFrame {
    pub frame: CanFrame,
    pub host_time: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureFormat {
    Csv,
    Jsonl,
    Candump,
}

impl CaptureFormat {
    pub fn write_header(self, out: &mut impl Write) -> io::Result<()> {
        if self == Self::Csv {
            writeln!(out, "{CSV_HEADER}")?;
        }
        Ok(())
    }

    /// Write one line. `interface` must be a single whitespace-free interface token.
    /// CSV/JSONL keep the device timestamp field. Candump uses host Unix time.
    pub fn write_frame(
        self,
        out: &mut impl Write,
        interface: &str,
        captured: &CapturedFrame,
    ) -> io::Result<()> {
        match self {
            Self::Csv => writeln!(out, "{}", format_csv_line(&captured.frame)),
            Self::Jsonl => writeln!(out, "{}", format_jsonl_line(&captured.frame)),
            Self::Candump => {
                let stamp = captured
                    .host_time
                    .duration_since(UNIX_EPOCH)
                    .map_err(io::Error::other)?;
                writeln!(
                    out,
                    "({}.{:06}) {interface} {}",
                    stamp.as_secs(),
                    stamp.subsec_micros(),
                    format_frame(&captured.frame),
                )
            }
        }
    }
}

/// Encode a CAN or CAN-FD frame in the compact can-utils syntax.
pub fn format_frame(frame: &CanFrame) -> String {
    let id = if frame.error {
        format!("{:08X}", frame.id | CAN_ERR_FLAG)
    } else if frame.extended {
        format!("{:08X}", frame.id)
    } else {
        format!("{:03X}", frame.id)
    };
    if frame.fd {
        let flags = u8::from(frame.brs) | (u8::from(frame.esi) << 1);
        format!("{id}##{flags:X}{}", encode_hex(&frame.data))
    } else if frame.rtr {
        if frame.data.is_empty() {
            format!("{id}#R")
        } else {
            format!("{id}#R{}", frame.data.len())
        }
    } else {
        format!("{id}#{}", encode_hex(&frame.data))
    }
}

/// Parse a compact can-utils CAN or CAN-FD frame. Classic DLC overrides and CAN XL
/// are outside the frame model. FD accepts BRS, ESI and the conventional FDF bit.
pub fn parse_frame(text: &str) -> Result<CanFrame> {
    let invalid = || XcanError::InvalidArgument(format!("invalid CAN frame '{text}'"));
    let (id, body) = text.split_once('#').ok_or_else(invalid)?;
    if !matches!(id.len(), 3 | 8) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let wide = id.len() == 8;
    let id = u32::from_str_radix(id, 16).map_err(|_| invalid())?;
    let error = id & CAN_ERR_FLAG != 0;
    let mut frame = CanFrame {
        id: id & !CAN_ERR_FLAG,
        extended: wide && !error,
        rtr: false,
        error,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: if error {
            FrameDirection::Error
        } else {
            FrameDirection::Rx
        },
        timestamp_us: None,
        data: Vec::new(),
    };
    if let Some(fd) = body.strip_prefix('#') {
        let Some((&flags, _)) = fd.as_bytes().split_first() else {
            return Err(invalid());
        };
        let flags = hex_nibble(flags)?;
        if error || flags > 7 {
            return Err(invalid());
        }
        frame.fd = true;
        frame.brs = flags & 1 != 0;
        frame.esi = flags & 2 != 0;
        frame.data = parse_payload(&fd[1..], 64)?;
    } else if let Some(rtr) = body.strip_prefix(['R', 'r']) {
        let dlc = match rtr.as_bytes() {
            [] => 0,
            [dlc @ b'0'..=b'8'] if !error => *dlc - b'0',
            _ => return Err(invalid()),
        };
        if error {
            return Err(invalid());
        }
        frame.rtr = true;
        frame.data.resize(usize::from(dlc), 0);
    } else {
        frame.data = parse_payload(body, 8)?;
    }
    validate_parsed_frame(&frame)?;
    Ok(frame)
}

/// Parse a compact data or remote frame that can be transmitted on CAN/CAN-FD.
pub fn parse_transmit_frame(text: &str) -> Result<CanFrame> {
    let frame = parse_frame(text)?;
    validate_tx_frame(&frame)?;
    Ok(frame)
}

fn parse_payload(text: &str, max_bytes: usize) -> Result<Vec<u8>> {
    if !text.contains('.') && text.len() <= max_bytes * 2 {
        return decode_hex(text);
    }
    if text.len() < max_bytes * 3 && text.split('.').all(|byte| byte.len() == 2) {
        return decode_hex(&text.replace('.', ""));
    }
    Err(XcanError::InvalidArgument(
        "invalid CAN payload length or separators".into(),
    ))
}

/// Verify a frame for transmission before accepting a session command.
pub(crate) fn validate_tx_frame(frame: &CanFrame) -> Result<()> {
    validate_parsed_frame(frame)?;
    if frame.error
        || frame.direction == FrameDirection::Error
        || (frame.fd && frame.rtr)
        || (!frame.fd && (frame.brs || frame.esi))
    {
        return Err(XcanError::InvalidArgument(
            "invalid CAN transmit frame flags".into(),
        ));
    }
    len_to_dlc(frame.data.len(), frame.fd)?;
    Ok(())
}

/// Match on-wire frame contents. ESI on receive is controlled by the transmitter's state.
pub(crate) fn matches_tx_echo(sent: &CanFrame, echo: &CanFrame) -> bool {
    sent.id == echo.id
        && sent.extended == echo.extended
        && sent.rtr == echo.rtr
        && sent.fd == echo.fd
        && sent.brs == echo.brs
        && if sent.rtr {
            sent.data.len() == echo.data.len()
        } else {
            sent.data == echo.data
        }
}
