//! Pure formatting and parsing helpers for CAN frames, channel timings, and UI inputs.

use std::fmt::Write as _;
use std::time::{Duration, UNIX_EPOCH};

use xcan_core::capture::{CaptureFormat, CapturedFrame};
use xcan_core::protocol::gs_usb::len_to_dlc;
use xcan_core::{BusLoad, CanFrame, FrameDirection};

use crate::i18n::Text;
use crate::model::{InputError, Source, UsbChannel};
use crate::tx::{FrameKind, PeriodicDraft, TxDraft};

/// Format a CAN bitrate in human-readable engineering units (`20k`, `500k`, `2M`).
pub fn format_bitrate(bps: u32) -> String {
    if bps >= 1_000_000 && bps.is_multiple_of(1_000_000) {
        format!("{}M", bps / 1_000_000)
    } else if bps >= 1_000 && bps.is_multiple_of(1_000) {
        format!("{}k", bps / 1_000)
    } else {
        format!("{bps} bps")
    }
}

/// Format a sample point in permille (e.g. `875` -> `"87.5%"`).
pub fn format_sample_point(permille: u16) -> String {
    format!("{}.{}%", permille / 10, permille % 10)
}

/// Format a concise timing summary for the Top App Bar and Setup action bar.
pub fn format_channel_timing(source: &Source, usb: &UsbChannel, text: &Text) -> String {
    if matches!(source, Source::SocketCan(_)) {
        return text.socketcan_short.to_owned();
    }
    let nom = format_bitrate(usb.nominal_bitrate);
    let sp = format_sample_point(usb.sample_point);
    match usb.data_bitrate {
        Some(data_bps) => {
            let data = format_bitrate(data_bps);
            let dsp = usb
                .data_sample_point
                .map_or_else(|| sp.clone(), format_sample_point);
            format!("{nom} ({sp}) / {data} FD ({dsp})")
        }
        None => format!("{nom} ({sp}) · Classic"),
    }
}

/// Format a CAN arbitration ID as fixed-width uppercase hex (`0x123` or `0x12345678`).
pub fn format_can_id(id: u32, extended: bool) -> String {
    if extended {
        format!("0x{id:08X}")
    } else {
        format!("0x{id:03X}")
    }
}

/// Format frame timestamp using hardware microsecond counter when available,
/// falling back to host wall-clock seconds/microseconds modulo 24h.
pub fn format_timestamp(entry: &CapturedFrame) -> String {
    if let Some(us) = entry.frame.timestamp_us {
        let secs = us / 1_000_000;
        let rem_us = us % 1_000_000;
        format!("{secs:>4}.{rem_us:06}s")
    } else {
        match entry.host_time.duration_since(UNIX_EPOCH) {
            Ok(dur) => {
                let secs = dur.as_secs() % 86_400;
                let h = secs / 3_600;
                let m = (secs % 3_600) / 60;
                let s = secs % 60;
                let ms = dur.subsec_millis();
                format!("{h:02}:{m:02}:{s:02}.{ms:03}")
            }
            Err(_) => "--.------".to_owned(),
        }
    }
}

/// Return the encoded CAN/CAN-FD DLC label (0..=15) or fallback byte length.
pub fn format_dlc(frame: &CanFrame) -> String {
    len_to_dlc(frame.data.len(), frame.fd)
        .map_or_else(|_| frame.data.len().to_string(), |dlc| dlc.to_string())
}

/// Format payload bytes as space-separated uppercase hex (`01 02 AA`).
pub fn format_hex_bytes(data: &[u8]) -> String {
    if data.is_empty() {
        return "—".to_owned();
    }
    let mut out = String::with_capacity(data.len() * 3);
    for (index, byte) in data.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02X}");
    }
    out
}

/// Format printable ASCII preview for a frame payload (`.` for non-printable bytes).
pub fn format_ascii_preview(data: &[u8], rtr: bool) -> String {
    if rtr {
        return format!("RTR({})", data.len());
    }
    if data.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(data.len());
    for &byte in data {
        if (0x20..=0x7E).contains(&byte) {
            out.push(byte as char);
        } else {
            out.push('.');
        }
    }
    out
}

/// Format a per-ID period duration in milliseconds (e.g. `10.00 ms`, `125.0 ms`, `250 µs`).
pub fn format_period(period: Option<Duration>) -> String {
    match period {
        None => "—".to_owned(),
        Some(dur) => {
            let us = dur.as_micros();
            if us < 1_000 {
                format!("{us} µs")
            } else if us < 100_000 {
                format!("{}.{:02} ms", us / 1_000, (us % 1_000) / 10)
            } else {
                format!("{}.{} ms", us / 1_000, (us % 1_000) / 100)
            }
        }
    }
}

/// Format bus load in percent from hundredths of a percent.
pub fn format_bus_load(load: Option<BusLoad>) -> Option<String> {
    match load? {
        BusLoad::DeviceReported(bp) => Some(format!("{}.{:02}%", bp / 100, bp % 100)),
        BusLoad::LowerBound(bp) => Some(format!("≥{}.{:02}%", bp / 100, bp % 100)),
    }
}

/// Format the direction badge label for a CAN frame.
pub const fn format_direction(direction: FrameDirection) -> &'static str {
    match direction {
        FrameDirection::Rx => "RX",
        FrameDirection::TxEcho => "TX",
        FrameDirection::Error => "ERR",
    }
}

/// Normalize whitespace-separated byte pairs (`"01 02 AA"`) into dot-separated
/// hex (`"01.02.AA"`) accepted by [`TxDraft::validate`]. Non-pair tokens are left
/// untouched so invalid inputs still produce `InputError::Payload`.
pub fn normalize_payload_input(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.contains(char::is_whitespace) {
        return trimmed.to_owned();
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts
        .iter()
        .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        parts.join(".")
    } else {
        trimmed.to_owned()
    }
}

/// Parse an optional DLC input field (empty => `None`, valid `0..=15` => `Some(dlc)`).
pub fn parse_optional_dlc(raw: &str) -> Result<Option<u8>, InputError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let value = trimmed.parse::<u8>().map_err(|_| InputError::Dlc)?;
    if value > 15 {
        return Err(InputError::Dlc);
    }
    Ok(Some(value))
}

/// Parse a positive period in milliseconds.
pub fn parse_period_ms(raw: &str) -> Result<u64, InputError> {
    let trimmed = raw.trim();
    let value = trimmed.parse::<u64>().map_err(|_| InputError::Period)?;
    if value == 0 {
        return Err(InputError::Period);
    }
    Ok(value)
}

/// Parse an optional positive count (empty => `None` for unlimited).
pub fn parse_optional_count(raw: &str) -> Result<Option<u64>, InputError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let value = trimmed.parse::<u64>().map_err(|_| InputError::Count)?;
    if value == 0 {
        return Err(InputError::Count);
    }
    Ok(Some(value))
}

/// Build a [`TxDraft`] from text-field inputs, normalizing whitespace hex pairs.
pub fn build_tx_draft(
    id: &str,
    extended: bool,
    kind: FrameKind,
    dlc_raw: &str,
    payload_raw: &str,
) -> Result<TxDraft, InputError> {
    let dlc = parse_optional_dlc(dlc_raw)?;
    let payload = if kind == FrameKind::Rtr {
        payload_raw.trim().to_owned()
    } else {
        normalize_payload_input(payload_raw)
    };
    Ok(TxDraft {
        id: id.trim().to_owned(),
        extended,
        kind,
        dlc,
        payload,
    })
}

/// Build a [`PeriodicDraft`] from text-field inputs.
pub fn build_periodic_draft(
    id: &str,
    extended: bool,
    kind: FrameKind,
    dlc_raw: &str,
    payload_raw: &str,
    period_raw: &str,
    count_raw: &str,
) -> Result<PeriodicDraft, InputError> {
    let frame = build_tx_draft(id, extended, kind, dlc_raw, payload_raw)?;
    let period_ms = parse_period_ms(period_raw)?;
    let count = parse_optional_count(count_raw)?;
    let draft = PeriodicDraft {
        frame,
        period_ms,
        count,
    };
    draft.validate()?;
    Ok(draft)
}

/// Format a concise single-line summary of a [`PeriodicDraft`] for job lists and confirmation dialogs.
pub fn format_periodic_summary(draft: &PeriodicDraft, text: &Text) -> String {
    let id_display = draft.frame.validate().map_or_else(
        |_| draft.frame.id.clone(),
        |frame| format_can_id(frame.id, frame.extended),
    );
    let kind = text.frame_kind(draft.frame.kind);
    let count_str = match draft.count {
        Some(n) => format!("×{n}"),
        None => text.unlimited.to_owned(),
    };
    let data = if draft.frame.kind == FrameKind::Rtr {
        format!("RTR({})", draft.frame.dlc.unwrap_or(0))
    } else if draft.frame.payload.is_empty() {
        "∅".to_owned()
    } else {
        draft.frame.payload.replace('.', " ").to_ascii_uppercase()
    };
    format!(
        "{id_display} · {kind} · [{data}] · {} ms · {count_str}",
        draft.period_ms
    )
}

/// Suggested default file extension for a [`CaptureFormat`].
pub const fn format_extension(format: CaptureFormat) -> &'static str {
    match format {
        CaptureFormat::Csv => "csv",
        CaptureFormat::Jsonl => "jsonl",
        CaptureFormat::Candump => "log",
    }
}

/// Update a path's extension when the user switches capture format if it currently
/// uses one of the standard capture extensions (`csv`, `jsonl`, `log`).
pub fn sync_recording_extension(path: &str, format: CaptureFormat) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return format!("capture.{}", format_extension(format));
    }
    let ext = format_extension(format);
    for known in ["csv", "jsonl", "log"] {
        if let Some(stem) = trimmed.strip_suffix(&format!(".{known}")) {
            return format!("{stem}.{ext}");
        }
    }
    trimmed.to_owned()
}
