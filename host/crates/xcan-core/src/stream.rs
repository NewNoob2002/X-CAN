//! Bounded frame ring buffer, filtering, live statistics, and zero-dependency CSV/JSONL codecs.

use std::collections::{HashMap, VecDeque, vec_deque};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::error::{Result, XcanError};
use crate::protocol::gs_usb::{CAN_EFF_MASK, CAN_SFF_MASK};
use crate::types::{CanFrame, FrameDirection};

/// Header line matching [`format_csv_line`] and [`parse_csv_line`].
pub const CSV_HEADER: &str =
    "timestamp_us,direction,id,extended,rtr,error,fd,brs,esi,overflow,data";

/// Fixed-capacity ring buffer that drops the oldest frame when full.
#[derive(Debug, Clone)]
pub struct FrameRing<T = CanFrame> {
    frames: VecDeque<T>,
    capacity: usize,
    dropped: u64,
}

impl<T> FrameRing<T> {
    /// Create a ring buffer that retains at most `capacity` frames.
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::with_capacity(capacity),
            capacity,
            dropped: 0,
        }
    }

    /// Push a frame, evicting the oldest frame and incrementing [`Self::dropped`] if full.
    pub fn push(&mut self, frame: T) {
        if self.capacity == 0 {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        if self.frames.len() >= self.capacity {
            let _ = self.frames.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.frames.push_back(frame);
    }

    /// Iterate over retained frames from oldest to newest.
    pub fn iter(&self) -> vec_deque::Iter<'_, T> {
        self.frames.iter()
    }

    /// Remove the oldest retained frame.
    pub fn pop_front(&mut self) -> Option<T> {
        self.frames.pop_front()
    }

    /// Drain retained frames in arrival order, keeping the allocated capacity.
    pub fn drain(&mut self) -> vec_deque::Drain<'_, T> {
        self.frames.drain(..)
    }

    /// Current number of retained frames.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether the ring buffer currently holds zero frames.
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Configured maximum capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Remove all retained frames without resetting the cumulative drop counter.
    pub fn clear(&mut self) {
        self.frames.clear();
    }

    /// Total number of frames dropped due to capacity eviction.
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl<'a, T> IntoIterator for &'a FrameRing<T> {
    type Item = &'a T;
    type IntoIter = vec_deque::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Predicate filter over [`CanFrame`] attributes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrameFilter {
    /// Inclusive arbitration ID range `(min, max)`.
    pub id_range: Option<(u32, u32)>,
    /// Bitmask match `(id, mask)`: matches when `(frame.id & mask) == (id & mask)`.
    pub id_mask: Option<(u32, u32)>,
    /// `Some(true)` = extended only, `Some(false)` = standard only, `None` = any.
    pub extended: Option<bool>,
    /// `Some(true)` = CAN-FD only, `Some(false)` = classic CAN only, `None` = any.
    pub fd: Option<bool>,
    /// `Some(true)` = RTR only, `Some(false)` = non-RTR only, `None` = any.
    pub rtr: Option<bool>,
    /// `Some(true)` = error frames only, `Some(false)` = non-error frames only, `None` = any.
    pub error: Option<bool>,
    /// Direction filter (`Rx`, `TxEcho`, or `Error`).
    pub direction: Option<FrameDirection>,
}

impl FrameFilter {
    /// Return `true` when `frame` satisfies every active filter criterion.
    pub fn matches(&self, frame: &CanFrame) -> bool {
        if let Some((min_id, max_id)) = self.id_range
            && (frame.id < min_id || frame.id > max_id)
        {
            return false;
        }
        if let Some((expected_id, mask)) = self.id_mask
            && (frame.id & mask) != (expected_id & mask)
        {
            return false;
        }
        if let Some(ext) = self.extended
            && frame.extended != ext
        {
            return false;
        }
        if let Some(fd) = self.fd
            && frame.fd != fd
        {
            return false;
        }
        if let Some(rtr) = self.rtr
            && frame.rtr != rtr
        {
            return false;
        }
        if let Some(err) = self.error
            && frame.error != err
        {
            return false;
        }
        if let Some(dir) = self.direction
            && frame.direction != dir
        {
            return false;
        }
        true
    }
}

/// Per-ID tracking entry maintained by [`StreamStats`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdStats {
    pub count: u64,
    /// Payload of the last data frame, or `None` if only remote frames were seen.
    pub last_data: Option<Vec<u8>>,
    pub last_timestamp_us: Option<u32>,
    pub last_frame: CanFrame,
    /// Time between the two most recent frames of this ID, using device timing when available.
    /// Count-only transmit receipts have no individual frame time.
    pub period: Option<Duration>,
    pub changed_bytes: u64,
    observed_at: Instant,
}

/// Live stream counters and per-ID last-payload tracker for TUI/GUI diff highlighting.
#[derive(Debug, Clone)]
pub struct StreamStats {
    rx_count: u64,
    tx_count: u64,
    err_count: u64,
    by_id: HashMap<(u32, bool), IdStats>,
    id_capacity: usize,
    untracked_frames: u64,
}

impl Default for StreamStats {
    fn default() -> Self {
        Self::with_id_capacity(usize::MAX)
    }
}

impl StreamStats {
    /// Create empty stream statistics.
    pub fn new() -> Self {
        Self::default()
    }

    /// Limit the number of distinct IDs tracked, retaining existing IDs when the table fills.
    pub fn with_id_capacity(id_capacity: usize) -> Self {
        Self {
            rx_count: 0,
            tx_count: 0,
            err_count: 0,
            by_id: HashMap::new(),
            id_capacity,
            untracked_frames: 0,
        }
    }

    /// Frames counted in totals whose ID could not be added to the table.
    pub const fn untracked_frames(&self) -> u64 {
        self.untracked_frames
    }

    /// Compute a 64-bit byte-change bitmask comparing `frame.data` against the last
    /// recorded payload for the same `(id, extended)` pair.
    ///
    /// Bit `i` (`1u64 << i`) is set when byte `i` differs from the previous frame or
    /// extends past the previous frame's length. Returns `0` for the first data frame of
    /// an ID, for remote frames, which carry no payload, and for error frames, whose `id` holds
    /// error class bits rather than an arbitration ID.
    pub fn changed_bytes_mask(&self, frame: &CanFrame) -> u64 {
        if is_error(frame) || frame.rtr {
            return 0;
        }
        let Some(last_data) = self
            .id_stats(frame.id, frame.extended)
            .and_then(|stats| stats.last_data.as_ref())
        else {
            return 0;
        };

        let mut mask = 0u64;
        for (idx, &byte) in frame.data.iter().take(64).enumerate() {
            if last_data.get(idx).copied() != Some(byte) {
                mask |= 1u64 << idx;
            }
        }
        mask
    }

    /// Record a frame into totals and per-ID history, returning the changed-bytes mask
    /// relative to the previous payload for that ID. Error frames only count towards totals.
    pub fn record(&mut self, frame: &CanFrame) -> u64 {
        self.record_at(frame, Instant::now())
    }

    pub(crate) fn record_at(&mut self, frame: &CanFrame, observed_at: Instant) -> u64 {
        if is_error(frame) {
            self.err_count = self.err_count.saturating_add(1);
            return 0;
        }
        if frame.direction == FrameDirection::TxEcho {
            self.tx_count = self.tx_count.saturating_add(1);
        } else {
            self.rx_count = self.rx_count.saturating_add(1);
        }

        let mask = self.changed_bytes_mask(frame);

        let at_capacity = self.by_id.len() >= self.id_capacity;
        let entry = match self.by_id.entry((frame.id, frame.extended)) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                let entry = entry.into_mut();
                let elapsed = observed_at.saturating_duration_since(entry.observed_at);
                entry.period = match (entry.last_timestamp_us, frame.timestamp_us) {
                    (Some(prev), Some(now)) if elapsed.as_micros() <= u128::from(u32::MAX) => {
                        Some(Duration::from_micros(u64::from(now.wrapping_sub(prev))))
                    }
                    _ if entry.last_frame.direction == FrameDirection::TxEcho
                        || frame.direction == FrameDirection::TxEcho =>
                    {
                        None
                    }
                    _ => Some(elapsed),
                };
                entry.last_frame.data.clone_from(&frame.data);
                let data = std::mem::take(&mut entry.last_frame.data);
                entry.last_frame = CanFrame { data, ..*frame };
                entry
            }
            std::collections::hash_map::Entry::Vacant(_) if at_capacity => {
                self.untracked_frames = self.untracked_frames.saturating_add(1);
                return mask;
            }
            std::collections::hash_map::Entry::Vacant(slot) => slot.insert(IdStats {
                count: 0,
                last_data: None,
                last_timestamp_us: None,
                last_frame: frame.clone(),
                period: None,
                changed_bytes: 0,
                observed_at,
            }),
        };
        entry.count = entry.count.saturating_add(1);
        entry.observed_at = observed_at;
        entry.changed_bytes = mask;
        if !frame.rtr {
            let last_data = entry.last_data.get_or_insert_default();
            last_data.clear();
            last_data.extend_from_slice(&frame.data);
        }
        entry.last_timestamp_us = frame.timestamp_us;

        mask
    }

    /// Total received data/remote frames.
    pub const fn rx_count(&self) -> u64 {
        self.rx_count
    }

    /// Total TX echo frames.
    pub const fn tx_count(&self) -> u64 {
        self.tx_count
    }

    /// Total error frames.
    pub const fn err_count(&self) -> u64 {
        self.err_count
    }

    /// Combined frame count across RX, TX echo, and error frames.
    pub const fn total_count(&self) -> u64 {
        self.rx_count
            .saturating_add(self.tx_count)
            .saturating_add(self.err_count)
    }

    /// Look up per-ID statistics by `(id, extended)`.
    pub fn id_stats(&self, id: u32, extended: bool) -> Option<&IdStats> {
        self.by_id.get(&(id, extended))
    }

    /// Return the frame count for `(id, extended)`, or `0` if unseen.
    pub fn id_count(&self, id: u32, extended: bool) -> u64 {
        self.by_id.get(&(id, extended)).map_or(0, |s| s.count)
    }

    /// Access the full per-ID statistics table.
    pub const fn entries(&self) -> &HashMap<(u32, bool), IdStats> {
        &self.by_id
    }

    /// Reset all counters and per-ID history.
    pub fn clear(&mut self) {
        self.rx_count = 0;
        self.tx_count = 0;
        self.err_count = 0;
        self.untracked_frames = 0;
        self.by_id.clear();
    }
}

#[cfg(test)]
#[test]
fn measures_device_period_across_wrap_and_marks_counted_echo_time_unknown() {
    let frame = crate::capture::parse_frame("123#00").unwrap();
    let mut stats = StreamStats::new();
    let host = Instant::now();
    stats.record_at(
        &CanFrame {
            timestamp_us: Some(u32::MAX - 4),
            ..frame.clone()
        },
        host,
    );
    stats.record_at(
        &CanFrame {
            timestamp_us: Some(5),
            ..frame.clone()
        },
        host + Duration::from_millis(2),
    );
    assert_eq!(
        stats.id_stats(0x123, false).unwrap().period,
        Some(Duration::from_micros(10))
    );
    let echo = CanFrame {
        direction: FrameDirection::TxEcho,
        ..frame
    };
    stats.record_at(&echo, host + Duration::from_millis(100));
    stats.record_at(&echo, host + Duration::from_millis(100));
    assert_eq!(stats.id_stats(0x123, false).unwrap().period, None);
}

fn is_error(frame: &CanFrame) -> bool {
    frame.error || frame.direction == FrameDirection::Error
}

const fn direction_to_str(dir: FrameDirection) -> &'static str {
    match dir {
        FrameDirection::Rx => "rx",
        FrameDirection::TxEcho => "tx_echo",
        FrameDirection::Error => "error",
    }
}

fn parse_direction(s: &str) -> Result<FrameDirection> {
    match s {
        "rx" => Ok(FrameDirection::Rx),
        "tx_echo" => Ok(FrameDirection::TxEcho),
        "error" => Ok(FrameDirection::Error),
        other => Err(XcanError::InvalidArgument(format!(
            "invalid frame direction '{other}' (expected rx, tx_echo, or error)"
        ))),
    }
}

pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

pub(crate) fn decode_hex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err(XcanError::InvalidArgument(format!(
            "hex payload '{s}' must have an even number of digits"
        )));
    }
    let (pairs, _) = s.as_bytes().as_chunks::<2>();
    let mut out = Vec::with_capacity(pairs.len());
    for &[hi, lo] in pairs {
        let hi = hex_nibble(hi)?;
        let lo = hex_nibble(lo)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

pub(crate) fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(XcanError::InvalidArgument(format!(
            "invalid hex character 0x{b:02X}"
        ))),
    }
}

fn parse_bool_field(s: &str, field: &str) -> Result<bool> {
    match s {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(XcanError::InvalidArgument(format!(
            "invalid boolean '{other}' for field '{field}'"
        ))),
    }
}

pub(crate) fn validate_parsed_frame(frame: &CanFrame) -> Result<()> {
    let max_id = if frame.extended || frame.error {
        CAN_EFF_MASK
    } else {
        CAN_SFF_MASK
    };
    if frame.id > max_id {
        return Err(XcanError::InvalidArgument(format!(
            "CAN ID 0x{:X} exceeds limit 0x{max_id:X}",
            frame.id
        )));
    }
    let max_len = if frame.fd { 64 } else { 8 };
    if frame.data.len() > max_len {
        return Err(XcanError::InvalidArgument(format!(
            "frame payload length {} exceeds maximum {max_len}",
            frame.data.len()
        )));
    }
    Ok(())
}

/// Format a [`CanFrame`] as a single CSV line preserving all fields (without trailing newline).
pub fn format_csv_line(frame: &CanFrame) -> String {
    let mut out = String::with_capacity(64 + frame.data.len() * 2);
    if let Some(ts) = frame.timestamp_us {
        let _ = write!(&mut out, "{ts}");
    }
    let id_fmt = if frame.extended || frame.error {
        format!("0x{:08X}", frame.id)
    } else {
        format!("0x{:03X}", frame.id)
    };
    let _ = write!(
        &mut out,
        ",{},{},{},{},{},{},{},{},{},{}",
        direction_to_str(frame.direction),
        id_fmt,
        frame.extended,
        frame.rtr,
        frame.error,
        frame.fd,
        frame.brs,
        frame.esi,
        frame.overflow,
        encode_hex(&frame.data),
    );
    out
}

/// Parse a single CSV line produced by [`format_csv_line`] back into a [`CanFrame`].
pub fn parse_csv_line(line: &str) -> Result<CanFrame> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let fields: Vec<&str> = trimmed.split(',').collect();
    if fields.len() != 11 {
        return Err(XcanError::InvalidArgument(format!(
            "CSV frame line must have 11 fields, got {}",
            fields.len()
        )));
    }

    let timestamp_us = if fields[0].is_empty() {
        None
    } else {
        Some(fields[0].parse::<u32>().map_err(|err| {
            XcanError::InvalidArgument(format!("invalid CSV timestamp_us '{}': {err}", fields[0]))
        })?)
    };

    let direction = parse_direction(fields[1])?;
    let id_hex = fields[2]
        .strip_prefix("0x")
        .or_else(|| fields[2].strip_prefix("0X"))
        .unwrap_or(fields[2]);
    let id = u32::from_str_radix(id_hex, 16).map_err(|err| {
        XcanError::InvalidArgument(format!("invalid CSV CAN ID '{}': {err}", fields[2]))
    })?;

    let frame = CanFrame {
        id,
        extended: parse_bool_field(fields[3], "extended")?,
        rtr: parse_bool_field(fields[4], "rtr")?,
        error: parse_bool_field(fields[5], "error")?,
        fd: parse_bool_field(fields[6], "fd")?,
        brs: parse_bool_field(fields[7], "brs")?,
        esi: parse_bool_field(fields[8], "esi")?,
        overflow: parse_bool_field(fields[9], "overflow")?,
        direction,
        timestamp_us,
        data: decode_hex(fields[10])?,
    };

    validate_parsed_frame(&frame)?;
    Ok(frame)
}

/// Format a [`CanFrame`] as a single compact JSONL line preserving all fields
/// (without trailing newline).
pub fn format_jsonl_line(frame: &CanFrame) -> String {
    let mut out = String::with_capacity(160 + frame.data.len() * 2);
    out.push_str("{\"timestamp_us\":");
    match frame.timestamp_us {
        Some(ts) => {
            let _ = write!(&mut out, "{ts}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(
        &mut out,
        ",\"direction\":\"{}\",\"id\":{},\"extended\":{},\"rtr\":{},\"error\":{},\"fd\":{},\"brs\":{},\"esi\":{},\"overflow\":{},\"data\":\"{}\"}}",
        direction_to_str(frame.direction),
        frame.id,
        frame.extended,
        frame.rtr,
        frame.error,
        frame.fd,
        frame.brs,
        frame.esi,
        frame.overflow,
        encode_hex(&frame.data),
    );
    out
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    const fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => Err(XcanError::InvalidArgument(format!(
                "JSON syntax error at byte {}: expected '{}', found '{}'",
                self.pos, expected as char, b as char
            ))),
            None => Err(XcanError::InvalidArgument(format!(
                "unexpected end of JSON input: expected '{}'",
                expected as char
            ))),
        }
    }

    fn parse_string(&mut self) -> Result<String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.bytes.get(self.pos).copied().ok_or_else(|| {
                        XcanError::InvalidArgument("unterminated JSON escape sequence".to_string())
                    })?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        _ => {
                            return Err(XcanError::InvalidArgument(format!(
                                "unsupported JSON escape '\\{}'",
                                esc as char
                            )));
                        }
                    }
                }
                0x00..=0x1F => {
                    return Err(XcanError::InvalidArgument(format!(
                        "unescaped control byte 0x{b:02X} in JSON string"
                    )));
                }
                _ => out.push(b as char),
            }
        }
        Err(XcanError::InvalidArgument(
            "unterminated JSON string".to_string(),
        ))
    }

    fn parse_bool(&mut self) -> Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(XcanError::InvalidArgument(format!(
                "expected JSON boolean at byte {}",
                self.pos
            )))
        }
    }

    fn parse_u32(&mut self) -> Result<u32> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(XcanError::InvalidArgument(format!(
                "expected unsigned integer at byte {}",
                self.pos
            )));
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|err| XcanError::InvalidArgument(format!("UTF-8 error: {err}")))?;
        slice.parse::<u32>().map_err(|err| {
            XcanError::InvalidArgument(format!("invalid u32 '{slice}' in JSON: {err}"))
        })
    }

    fn parse_opt_u32(&mut self) -> Result<Option<u32>> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(None)
        } else {
            self.parse_u32().map(Some)
        }
    }
}

#[derive(Default)]
enum TimestampField {
    #[default]
    Missing,
    Null,
    Value(u32),
}

#[derive(Default)]
struct JsonFrameBuilder {
    timestamp_us: TimestampField,
    direction: Option<FrameDirection>,
    id: Option<u32>,
    extended: Option<bool>,
    rtr: Option<bool>,
    error: Option<bool>,
    fd: Option<bool>,
    brs: Option<bool>,
    esi: Option<bool>,
    overflow: Option<bool>,
    data: Option<Vec<u8>>,
}

impl JsonFrameBuilder {
    fn set_once<T>(slot: &mut Option<T>, value: T, key: &str) -> Result<()> {
        if slot.replace(value).is_some() {
            return Err(XcanError::InvalidArgument(format!(
                "duplicate JSON key '{key}'"
            )));
        }
        Ok(())
    }

    fn require<T>(slot: Option<T>, key: &str) -> Result<T> {
        slot.ok_or_else(|| XcanError::InvalidArgument(format!("missing JSON key '{key}'")))
    }

    fn parse_field(&mut self, key: &str, cur: &mut JsonCursor<'_>) -> Result<()> {
        match key {
            "timestamp_us" => {
                if !matches!(self.timestamp_us, TimestampField::Missing) {
                    return Err(XcanError::InvalidArgument(
                        "duplicate JSON key 'timestamp_us'".to_string(),
                    ));
                }
                self.timestamp_us = match cur.parse_opt_u32()? {
                    Some(v) => TimestampField::Value(v),
                    None => TimestampField::Null,
                };
                Ok(())
            }
            "direction" => {
                let s = cur.parse_string()?;
                Self::set_once(&mut self.direction, parse_direction(&s)?, key)
            }
            "id" => Self::set_once(&mut self.id, cur.parse_u32()?, key),
            "extended" => Self::set_once(&mut self.extended, cur.parse_bool()?, key),
            "rtr" => Self::set_once(&mut self.rtr, cur.parse_bool()?, key),
            "error" => Self::set_once(&mut self.error, cur.parse_bool()?, key),
            "fd" => Self::set_once(&mut self.fd, cur.parse_bool()?, key),
            "brs" => Self::set_once(&mut self.brs, cur.parse_bool()?, key),
            "esi" => Self::set_once(&mut self.esi, cur.parse_bool()?, key),
            "overflow" => Self::set_once(&mut self.overflow, cur.parse_bool()?, key),
            "data" => {
                let s = cur.parse_string()?;
                Self::set_once(&mut self.data, decode_hex(&s)?, key)
            }
            unknown => Err(XcanError::InvalidArgument(format!(
                "unknown JSON key '{unknown}' in CAN frame"
            ))),
        }
    }

    fn finish(self) -> Result<CanFrame> {
        let timestamp_us = match self.timestamp_us {
            TimestampField::Missing => {
                return Err(XcanError::InvalidArgument(
                    "missing JSON key 'timestamp_us'".to_string(),
                ));
            }
            TimestampField::Null => None,
            TimestampField::Value(v) => Some(v),
        };
        let frame = CanFrame {
            id: Self::require(self.id, "id")?,
            extended: Self::require(self.extended, "extended")?,
            rtr: Self::require(self.rtr, "rtr")?,
            error: Self::require(self.error, "error")?,
            fd: Self::require(self.fd, "fd")?,
            brs: Self::require(self.brs, "brs")?,
            esi: Self::require(self.esi, "esi")?,
            overflow: Self::require(self.overflow, "overflow")?,
            direction: Self::require(self.direction, "direction")?,
            timestamp_us,
            data: Self::require(self.data, "data")?,
        };
        validate_parsed_frame(&frame)?;
        Ok(frame)
    }
}

/// Parse a single JSONL line produced by [`format_jsonl_line`] back into a [`CanFrame`].
pub fn parse_jsonl_line(line: &str) -> Result<CanFrame> {
    let mut cur = JsonCursor::new(line.trim());
    cur.expect_byte(b'{')?;

    let mut builder = JsonFrameBuilder::default();
    cur.skip_ws();
    if cur.peek() != Some(b'}') {
        loop {
            let key = cur.parse_string()?;
            cur.expect_byte(b':')?;
            builder.parse_field(&key, &mut cur)?;

            cur.skip_ws();
            match cur.peek() {
                Some(b',') => cur.pos += 1,
                Some(b'}') => break,
                _ => {
                    return Err(XcanError::InvalidArgument(format!(
                        "expected ',' or '}}' at byte {}",
                        cur.pos
                    )));
                }
            }
        }
    }

    cur.expect_byte(b'}')?;
    cur.skip_ws();
    if cur.pos != cur.bytes.len() {
        return Err(XcanError::InvalidArgument(format!(
            "unexpected trailing content in JSONL line at byte {}",
            cur.pos
        )));
    }

    builder.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame(id: u32, data: Vec<u8>) -> CanFrame {
        CanFrame {
            id,
            extended: false,
            rtr: false,
            error: false,
            fd: false,
            brs: false,
            esi: false,
            overflow: false,
            direction: FrameDirection::Rx,
            timestamp_us: Some(42),
            data,
        }
    }

    #[test]
    fn frame_ring_drops_oldest_and_counts() {
        let mut ring = FrameRing::new(2);
        ring.push(sample_frame(0x100, vec![1]));
        ring.push(sample_frame(0x101, vec![2]));
        ring.push(sample_frame(0x102, vec![3]));

        assert_eq!(ring.len(), 2);
        assert_eq!(ring.dropped(), 1);
        let ids: Vec<u32> = ring.iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![0x101, 0x102]);

        ring.clear();
        assert!(ring.is_empty());
        assert_eq!(ring.dropped(), 1);
    }

    #[test]
    fn stream_stats_changed_bytes_mask_tracks_64_byte_fd() {
        let mut stats = StreamStats::new();
        let mut f1 = sample_frame(0x200, vec![0xAA; 64]);
        f1.fd = true;
        assert_eq!(stats.changed_bytes_mask(&f1), 0);
        assert_eq!(stats.record(&f1), 0);

        let mut f2 = f1.clone();
        f2.data[0] = 0xBB;
        f2.data[63] = 0xCC;
        let expected_mask = (1u64 << 0) | (1u64 << 63);
        assert_eq!(stats.changed_bytes_mask(&f2), expected_mask);
        assert_eq!(stats.record(&f2), expected_mask);
        assert_eq!(stats.id_count(0x200, false), 2);
    }
}
