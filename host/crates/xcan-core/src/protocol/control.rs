//! App Interface 1 control, diagnostics, mode handoff, and fault injection protocol (`v1`).
//!
//! Pure wire codecs and transport-abstracted client matching `docs/protocol/control.md`.

use std::time::{Duration, Instant};

use rust_decimal::{Decimal, RoundingStrategy};

use crate::error::{Result, XcanError};
use crate::transport::{ControlTransport, usb_ids};
use crate::types::{
    AppCapabilities, AppInfo, AppStatus, CanDiag, CanState, DeviceMode, InjectLockReason,
    InjectMode, InjectStartRequest, InjectState, InjectStatus,
};

/// Protocol version supported by this codec.
pub const PROTOCOL_VERSION: u16 = 1;

/// `GET_INFO` vendor control request (IN, 24 B).
pub const REQ_GET_INFO: u8 = 0x01;
/// `GET_STATUS` vendor control request (IN, 20 B).
pub const REQ_GET_STATUS: u8 = 0x02;
/// `GET_CAN_DIAG` vendor control request (IN, 64 B).
pub const REQ_GET_CAN_DIAG: u8 = 0x03;
/// `ENTER_BOOT` vendor control request (OUT, 0 B).
pub const REQ_ENTER_BOOT: u8 = 0x10;
/// `INJECT_UNLOCK` vendor control request (OUT, 4 B).
pub const REQ_INJECT_UNLOCK: u8 = 0x20;
/// `INJECT_START` vendor control request (OUT, 16 B).
pub const REQ_INJECT_START: u8 = 0x21;
/// `INJECT_LOCK` vendor control request (OUT, 0 B).
pub const REQ_INJECT_LOCK: u8 = 0x22;
/// `INJECT_STATUS` vendor control request (IN, 32 B).
pub const REQ_INJECT_STATUS: u8 = 0x23;

/// Little-endian `"UNLK"` magic payload required by `INJECT_UNLOCK`.
pub const UNLOCK_MAGIC: u32 = 0x4B4C_4E55;

/// Minimum allowed fault injection pulse width (ns).
pub const WIDTH_MIN_NS: u32 = 100;
/// Maximum allowed fault injection pulse width (ns).
pub const WIDTH_MAX_NS: u32 = 500_000;
/// Maximum allowed frame-sync delay from SOF (ns).
pub const DELAY_MAX_NS: u32 = 10_000_000;
/// Maximum injection pulse count per task.
pub const COUNT_MAX: u16 = 256;
/// Minimum unlock duration (seconds).
pub const UNLOCK_MIN_S: u16 = 1;
/// Maximum unlock duration (seconds).
pub const UNLOCK_MAX_S: u16 = 60;

/// Minimum wire payload length of `GET_INFO`.
pub const APP_INFO_LEN: usize = 24;
/// Minimum wire payload length of `GET_STATUS`.
pub const APP_STATUS_LEN: usize = 20;
/// Minimum wire payload length of `GET_CAN_DIAG`.
pub const CAN_DIAG_LEN: usize = 64;
/// Wire payload length of `INJECT_START`.
pub const INJECT_START_LEN: usize = 16;
/// Minimum wire payload length of `INJECT_STATUS`.
pub const INJECT_STATUS_LEN: usize = 32;

/// Default timeout for read-only control IN transfers.
pub const DEFAULT_IN_TIMEOUT: Duration = Duration::from_millis(250);
/// Default timeout for control OUT transfers.
pub const DEFAULT_OUT_TIMEOUT: Duration = Duration::from_millis(1000);

fn read_le_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

fn read_le_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn decode_bool_u8(byte: u8, field: &str) -> Result<bool> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(XcanError::Protocol(format!(
            "invalid boolean value {other} for {field}"
        ))),
    }
}

/// Decode App `0x01 GET_INFO` response (`len >= 24`, `protocol_version == 1`).
///
/// Trailing extension bytes beyond byte 24 are ignored for forward compatibility.
pub fn decode_app_info(data: &[u8]) -> Result<AppInfo> {
    if data.len() < APP_INFO_LEN {
        return Err(XcanError::Protocol(format!(
            "GET_INFO payload too short: got {} bytes, expected at least {APP_INFO_LEN}",
            data.len()
        )));
    }

    let protocol_version = read_le_u16(data, 0);
    if protocol_version != PROTOCOL_VERSION {
        return Err(XcanError::Protocol(format!(
            "unsupported App control protocol version {protocol_version} (expected {PROTOCOL_VERSION})"
        )));
    }

    let mut device_id = [0u8; 12];
    device_id.copy_from_slice(&data[12..24]);

    Ok(AppInfo {
        protocol_version,
        fw_major: data[4],
        fw_minor: data[5],
        fw_patch: data[6],
        hw_revision: data[7],
        capabilities: AppCapabilities(read_le_u32(data, 8)),
        device_id,
    })
}

/// Decode App `0x02 GET_STATUS` response (`len >= 20`).
///
/// Trailing extension bytes beyond byte 20 are ignored for forward compatibility.
pub fn decode_app_status(data: &[u8]) -> Result<AppStatus> {
    if data.len() < APP_STATUS_LEN {
        return Err(XcanError::Protocol(format!(
            "GET_STATUS payload too short: got {} bytes, expected at least {APP_STATUS_LEN}",
            data.len()
        )));
    }

    let can_state = CanState::from_raw(data[6]).ok_or_else(|| {
        XcanError::Protocol(format!("unknown can_state value {} in GET_STATUS", data[6]))
    })?;

    Ok(AppStatus {
        uptime_ms: read_le_u32(data, 0),
        termination_on: decode_bool_u8(data[4], "termination_on")?,
        clock_fault: decode_bool_u8(data[5], "clock_fault")?,
        can_state,
        can_rx_dropped: read_le_u32(data, 8),
        usb_rx_rejected: read_le_u32(data, 12),
        log_dropped: read_le_u32(data, 16),
    })
}

/// Decode App `0x03 GET_CAN_DIAG` response (`len >= 64`).
///
/// Trailing extension bytes beyond byte 64 are ignored for forward compatibility.
pub fn decode_can_diag(data: &[u8]) -> Result<CanDiag> {
    if data.len() < CAN_DIAG_LEN {
        return Err(XcanError::Protocol(format!(
            "GET_CAN_DIAG payload too short: got {} bytes, expected at least {CAN_DIAG_LEN}",
            data.len()
        )));
    }

    let can_state = CanState::from_raw(data[0]).ok_or_else(|| {
        XcanError::Protocol(format!(
            "unknown can_state value {} in GET_CAN_DIAG",
            data[0]
        ))
    })?;

    Ok(CanDiag {
        can_state,
        bus_load_permille: read_le_u16(data, 2),
        tx_errors: read_le_u32(data, 4),
        rx_errors: read_le_u32(data, 8),
        rx_dropped: read_le_u32(data, 12),
        tx_failed: read_le_u32(data, 16),
        bus_off_count: read_le_u32(data, 20),
        err_stuff: read_le_u32(data, 24),
        err_form: read_le_u32(data, 28),
        err_ack: read_le_u32(data, 32),
        err_bit_recessive: read_le_u32(data, 36),
        err_bit_dominant: read_le_u32(data, 40),
        err_crc: read_le_u32(data, 44),
        rx_frames: read_le_u32(data, 48),
        tx_frames: read_le_u32(data, 52),
        rx_fps: read_le_u32(data, 56),
        tx_fps: read_le_u32(data, 60),
    })
}

/// Encode the 4-byte `0x20 INJECT_UNLOCK` magic payload (`"UNLK"` little-endian).
pub const fn encode_inject_unlock() -> [u8; 4] {
    UNLOCK_MAGIC.to_le_bytes()
}

/// Validate and encode a 16-byte `0x21 INJECT_START` request payload.
pub fn encode_inject_start(req: &InjectStartRequest) -> Result<[u8; INJECT_START_LEN]> {
    if req.count == 0 || req.count > COUNT_MAX {
        return Err(XcanError::InvalidArgument(format!(
            "inject count {} out of range 1..={COUNT_MAX}",
            req.count
        )));
    }

    if !(WIDTH_MIN_NS..=WIDTH_MAX_NS).contains(&req.width_ns) {
        return Err(XcanError::InvalidArgument(format!(
            "inject width_ns {} out of range {WIDTH_MIN_NS}..={WIDTH_MAX_NS}",
            req.width_ns
        )));
    }

    if req.delay_ns > DELAY_MAX_NS {
        return Err(XcanError::InvalidArgument(format!(
            "inject delay_ns {} out of range 0..={DELAY_MAX_NS}",
            req.delay_ns
        )));
    }

    if req.mode == InjectMode::Immediate {
        if req.count != 1 {
            return Err(XcanError::InvalidArgument(format!(
                "immediate inject mode requires count == 1, got {}",
                req.count
            )));
        }
        if req.delay_ns != 0 {
            return Err(XcanError::InvalidArgument(format!(
                "immediate inject mode requires delay_ns == 0, got {}",
                req.delay_ns
            )));
        }
    }

    let mut out = [0u8; INJECT_START_LEN];
    out[0] = req.mode as u8;
    out[1] = 0;
    out[2..4].copy_from_slice(&req.count.to_le_bytes());
    out[4..8].copy_from_slice(&req.width_ns.to_le_bytes());
    out[8..12].copy_from_slice(&req.delay_ns.to_le_bytes());
    out[12..16].copy_from_slice(&0u32.to_le_bytes());
    Ok(out)
}

/// Decode App `0x23 INJECT_STATUS` response (`len >= 32`).
///
/// Trailing extension bytes beyond byte 32 are ignored for forward compatibility.
pub fn decode_inject_status(data: &[u8]) -> Result<InjectStatus> {
    if data.len() < INJECT_STATUS_LEN {
        return Err(XcanError::Protocol(format!(
            "INJECT_STATUS payload too short: got {} bytes, expected at least {INJECT_STATUS_LEN}",
            data.len()
        )));
    }

    let state = InjectState::from_raw(data[0]).ok_or_else(|| {
        XcanError::Protocol(format!(
            "unknown inject state value {} in INJECT_STATUS",
            data[0]
        ))
    })?;
    let lock_reason = InjectLockReason::from_raw(data[1]).ok_or_else(|| {
        XcanError::Protocol(format!(
            "unknown inject lock_reason value {} in INJECT_STATUS",
            data[1]
        ))
    })?;

    Ok(InjectStatus {
        state,
        lock_reason,
        remaining: read_le_u16(data, 2),
        unlock_remaining_ms: read_le_u32(data, 4),
        injected: read_le_u32(data, 8),
        missed: read_le_u32(data, 12),
        last_ns: read_le_u32(data, 16),
        min_ns: read_le_u32(data, 20),
        max_ns: read_le_u32(data, 24),
    })
}

fn is_unsigned_decimal_literal(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut parts = s.split('.');
    let int_part = parts.next().unwrap_or("");
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(frac_part) => {
            parts.next().is_none()
                && !frac_part.is_empty()
                && frac_part.bytes().all(|b| b.is_ascii_digit())
        }
    }
}

/// Parse a human-readable duration string (`ns`, `us`, `ms`, or `bit`, case-insensitive)
/// into integer nanoseconds using exact decimal arithmetic (no floating-point).
///
/// - For `bit`, a positive `bitrate` (bit/s) is required and the result is rounded
///   half-up (`MidpointAwayFromZero`) to the nearest integer nanosecond.
/// - For `ns`/`us`/`ms`, fractional nanoseconds are rejected.
/// - Values outside `min_ns..=max_ns` return `XcanError::InvalidArgument`.
pub fn parse_duration_ns(
    input: &str,
    min_ns: u32,
    max_ns: u32,
    bitrate: Option<u32>,
) -> Result<u32> {
    if min_ns > max_ns {
        return Err(XcanError::InvalidArgument(format!(
            "invalid duration bounds: min_ns ({min_ns}) > max_ns ({max_ns})"
        )));
    }

    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();

    let (unit, unit_len) = if lower.ends_with("bit") {
        ("bit", 3)
    } else if lower.ends_with("ns") {
        ("ns", 2)
    } else if lower.ends_with("us") {
        ("us", 2)
    } else if lower.ends_with("ms") {
        ("ms", 2)
    } else {
        return Err(XcanError::InvalidArgument(format!(
            "invalid duration '{input}': expected a non-negative number followed by ns, us, ms, or bit"
        )));
    };

    let num_str = trimmed[..trimmed.len() - unit_len].trim_end();
    if !is_unsigned_decimal_literal(num_str) {
        return Err(XcanError::InvalidArgument(format!(
            "invalid numeric duration '{input}': expected unsigned decimal digits"
        )));
    }

    let amount = Decimal::from_str_exact(num_str).map_err(|err| {
        XcanError::InvalidArgument(format!("failed to parse duration '{input}': {err}"))
    })?;

    let ns_decimal = if unit == "bit" {
        let Some(rate) = bitrate else {
            return Err(XcanError::InvalidArgument(format!(
                "duration '{input}' uses 'bit' unit and requires a positive bitrate"
            )));
        };
        if rate == 0 {
            return Err(XcanError::InvalidArgument(
                "bitrate must be greater than zero".to_string(),
            ));
        }
        let numerator = amount
            .checked_mul(Decimal::from(1_000_000_000u64))
            .ok_or_else(|| {
                XcanError::InvalidArgument(format!("duration '{input}' overflows nanosecond range"))
            })?;
        let quotient = numerator.checked_div(Decimal::from(rate)).ok_or_else(|| {
            XcanError::InvalidArgument(format!("duration '{input}' division overflow"))
        })?;
        quotient.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
    } else {
        let scale = match unit {
            "ns" => Decimal::from(1u64),
            "us" => Decimal::from(1_000u64),
            "ms" => Decimal::from(1_000_000u64),
            _ => unreachable!("unit already matched"),
        };
        let scaled = amount.checked_mul(scale).ok_or_else(|| {
            XcanError::InvalidArgument(format!("duration '{input}' overflows nanosecond range"))
        })?;
        if !scaled.fract().is_zero() {
            return Err(XcanError::InvalidArgument(format!(
                "duration '{input}' converts to fractional nanoseconds, which is not allowed"
            )));
        }
        scaled
    };

    let ns_u64 = u64::try_from(ns_decimal).map_err(|_| {
        XcanError::InvalidArgument(format!(
            "duration '{input}' is out of integer range ({min_ns}..={max_ns} ns)"
        ))
    })?;
    let value_ns = u32::try_from(ns_u64).map_err(|_| {
        XcanError::InvalidArgument(format!(
            "duration '{input}' ({ns_u64} ns) exceeds allowed range {min_ns}..={max_ns} ns"
        ))
    })?;

    if !(min_ns..=max_ns).contains(&value_ns) {
        return Err(XcanError::InvalidArgument(format!(
            "duration '{input}' ({value_ns} ns) is outside allowed range {min_ns}..={max_ns} ns"
        )));
    }

    Ok(value_ns)
}

/// Client for App Interface 1 control, diagnostics, and fault injection requests.
pub struct ControlClient<'a, T: ControlTransport + ?Sized> {
    transport: &'a T,
}

impl<'a, T: ControlTransport + ?Sized> ControlClient<'a, T> {
    /// Wrap a control transport for App Interface 1 requests.
    pub const fn new(transport: &'a T) -> Self {
        Self { transport }
    }

    /// Borrow the underlying transport.
    pub const fn transport(&self) -> &'a T {
        self.transport
    }

    fn require_app_mode(&self) -> Result<()> {
        let actual = self.transport.mode();
        if actual != DeviceMode::App {
            return Err(XcanError::WrongMode {
                expected: DeviceMode::App.as_str(),
                actual: actual.as_str(),
            });
        }
        Ok(())
    }

    /// Query `0x01 GET_INFO` (requires App mode).
    pub fn get_info(&self) -> Result<AppInfo> {
        self.require_app_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_CONTROL,
            REQ_GET_INFO,
            0,
            APP_INFO_LEN,
            DEFAULT_IN_TIMEOUT,
        )?;
        decode_app_info(&buf)
    }

    /// Query `0x02 GET_STATUS` (requires App mode).
    pub fn get_status(&self) -> Result<AppStatus> {
        self.require_app_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_CONTROL,
            REQ_GET_STATUS,
            0,
            APP_STATUS_LEN,
            DEFAULT_IN_TIMEOUT,
        )?;
        decode_app_status(&buf)
    }

    /// Query `0x03 GET_CAN_DIAG` (requires App mode).
    pub fn get_can_diag(&self) -> Result<CanDiag> {
        self.require_app_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_CONTROL,
            REQ_GET_CAN_DIAG,
            0,
            CAN_DIAG_LEN,
            DEFAULT_IN_TIMEOUT,
        )?;
        decode_can_diag(&buf)
    }

    /// Send `0x10 ENTER_BOOT` to request handoff into Boot mode (requires App mode).
    pub fn enter_boot(&self) -> Result<()> {
        self.require_app_mode()?;
        self.transport.control_out(
            usb_ids::INTERFACE_CONTROL,
            REQ_ENTER_BOOT,
            0,
            &[],
            DEFAULT_OUT_TIMEOUT,
        )
    }

    /// Query `0x23 INJECT_STATUS` with the default IN timeout.
    pub fn inject_status(&self) -> Result<InjectStatus> {
        self.inject_status_with_timeout(DEFAULT_IN_TIMEOUT)
    }

    fn inject_status_with_timeout(&self, timeout: Duration) -> Result<InjectStatus> {
        self.require_app_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_CONTROL,
            REQ_INJECT_STATUS,
            0,
            INJECT_STATUS_LEN,
            timeout,
        )?;
        decode_inject_status(&buf)
    }

    /// Send `0x20 INJECT_UNLOCK` with `seconds` in `1..=60`.
    pub fn inject_unlock(&self, seconds: u16) -> Result<()> {
        self.require_app_mode()?;
        if !(UNLOCK_MIN_S..=UNLOCK_MAX_S).contains(&seconds) {
            return Err(XcanError::InvalidArgument(format!(
                "unlock seconds {seconds} out of range {UNLOCK_MIN_S}..={UNLOCK_MAX_S}"
            )));
        }
        let payload = encode_inject_unlock();
        self.transport.control_out(
            usb_ids::INTERFACE_CONTROL,
            REQ_INJECT_UNLOCK,
            seconds,
            &payload,
            DEFAULT_OUT_TIMEOUT,
        )
    }

    /// Validate and send `0x21 INJECT_START`.
    pub fn inject_start(&self, req: &InjectStartRequest) -> Result<()> {
        self.require_app_mode()?;
        let payload = encode_inject_start(req)?;
        self.transport.control_out(
            usb_ids::INTERFACE_CONTROL,
            REQ_INJECT_START,
            0,
            &payload,
            DEFAULT_OUT_TIMEOUT,
        )
    }

    /// Send `0x22 INJECT_LOCK` to stop any running task and lock fault injection.
    pub fn inject_lock(&self) -> Result<()> {
        self.require_app_mode()?;
        self.transport.control_out(
            usb_ids::INTERFACE_CONTROL,
            REQ_INJECT_LOCK,
            0,
            &[],
            DEFAULT_OUT_TIMEOUT,
        )
    }

    /// Unlock fault injection and return an RAII guard that locks on drop unless
    /// explicitly locked with [`InjectGuard::lock`].
    pub fn unlock_guarded(&self, seconds: u16) -> Result<InjectGuard<'a, T>> {
        self.inject_unlock(seconds)?;
        Ok(InjectGuard {
            transport: self.transport,
            locked: false,
        })
    }

    /// Run an injection task and return the status read after re-locking.
    pub fn run_inject_task(
        &self,
        req: &InjectStartRequest,
        unlock_seconds: u16,
        poll_interval: Duration,
    ) -> Result<InjectStatus> {
        self.run_inject_task_cancellable(req, unlock_seconds, poll_interval, || false)
    }

    /// Run an injection task, checking `cancelled` before unlocking, before starting and while
    /// waiting for completion. Once unlocking is attempted, all paths attempt to re-lock.
    pub fn run_inject_task_cancellable(
        &self,
        req: &InjectStartRequest,
        unlock_seconds: u16,
        poll_interval: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<InjectStatus> {
        let _ = encode_inject_start(req)?;
        if !(UNLOCK_MIN_S..=UNLOCK_MAX_S).contains(&unlock_seconds) {
            return Err(XcanError::InvalidArgument(format!(
                "unlock seconds {unlock_seconds} out of range {UNLOCK_MIN_S}..={UNLOCK_MAX_S}"
            )));
        }

        let info = self.get_info()?;
        if !info.capabilities.supports_inject() {
            return Err(XcanError::Unsupported(
                "device firmware does not advertise INJECT capability (capabilities.bit1)"
                    .to_string(),
            ));
        }

        if self.get_status()?.can_state == CanState::Stopped {
            return Err(XcanError::CanStopped);
        }
        if cancelled() {
            return Err(XcanError::InjectionCancelled);
        }

        // An unlock transfer can time out after the device has accepted it.
        let guard = InjectGuard {
            transport: self.transport,
            locked: false,
        };
        let task = (|| {
            self.inject_unlock(unlock_seconds)?;
            let deadline = Instant::now() + Duration::from_secs(u64::from(unlock_seconds));
            if cancelled() {
                return Err(XcanError::InjectionCancelled);
            }
            self.inject_start(req)?;
            self.wait_for_injection(req.count, deadline, poll_interval, &cancelled)
        })();
        match (task, guard.lock()) {
            (Err(task), Err(lock)) => {
                return Err(XcanError::InjectionAndLock {
                    task: Box::new(task),
                    lock: Box::new(lock),
                });
            }
            (Err(task), Ok(())) => return Err(task),
            (Ok(()), Err(lock)) => return Err(XcanError::InjectionLock(Box::new(lock))),
            (Ok(()), Ok(())) => {}
        }

        let status = self.inject_status()?;
        if status.state != InjectState::Locked {
            return Err(XcanError::Protocol(format!(
                "device reported {:?} after INJECT_LOCK",
                status.state
            )));
        }
        Ok(status)
    }

    fn wait_for_injection(
        &self,
        count: u16,
        deadline: Instant,
        poll_interval: Duration,
        cancelled: &impl Fn() -> bool,
    ) -> Result<()> {
        let mut last_status = None;

        while Instant::now() < deadline {
            if cancelled() {
                return Err(XcanError::InjectionCancelled);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let req_timeout = remaining
                .min(DEFAULT_IN_TIMEOUT)
                .max(Duration::from_millis(1));

            match self.inject_status_with_timeout(req_timeout) {
                Ok(status) => {
                    if status.state != InjectState::Running {
                        return check_injection_complete(status);
                    }
                    last_status = Some(status);
                }
                Err(XcanError::Timeout { .. }) => {
                    // INJECT_STATUS is read-only; retry within the unlock deadline.
                }
                Err(err) => return Err(err),
            }

            let sleep_for = poll_interval.min(deadline.saturating_duration_since(Instant::now()));
            if !sleep_for.is_zero() {
                std::thread::sleep(sleep_for);
            }
        }

        if cancelled() {
            return Err(XcanError::InjectionCancelled);
        }
        let injected = last_status.map_or(0, |status| status.injected);
        let remaining = last_status.map_or(count, |status| status.remaining);
        Err(XcanError::Timeout {
            operation: format!(
                "waiting for fault injection completion (injected={injected}, remaining={remaining})"
            ),
        })
    }
}

fn check_injection_complete(status: InjectStatus) -> Result<()> {
    if status.state == InjectState::Locked && status.lock_reason == InjectLockReason::DriverRejected
    {
        return Err(XcanError::Protocol(format!(
            "driver rejected fault injection start (injected={}, remaining={})",
            status.injected, status.remaining
        )));
    }
    if status.remaining > 0 {
        return Err(XcanError::Protocol(format!(
            "fault injection ended with remaining frames (state={:?}, lock reason={:?}, injected={}, remaining={}, missed={})",
            status.state, status.lock_reason, status.injected, status.remaining, status.missed
        )));
    }
    Ok(())
}

/// RAII guard for an unlocked fault injection session.
///
/// Sends `INJECT_LOCK` on [`Drop`] if [`InjectGuard::lock`] has not been called.
pub struct InjectGuard<'a, T: ControlTransport + ?Sized> {
    transport: &'a T,
    locked: bool,
}

impl<T: ControlTransport + ?Sized> InjectGuard<'_, T> {
    /// Explicitly lock fault injection and return any transport error.
    pub fn lock(mut self) -> Result<()> {
        self.locked = true;
        ControlClient::new(self.transport).inject_lock()
    }
}

impl<T: ControlTransport + ?Sized> Drop for InjectGuard<'_, T> {
    fn drop(&mut self) {
        if !self.locked {
            let _ = ControlClient::new(self.transport).inject_lock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_units_and_rounding() {
        assert_eq!(
            parse_duration_ns("100ns", WIDTH_MIN_NS, WIDTH_MAX_NS, None).unwrap(),
            100
        );
        assert_eq!(
            parse_duration_ns(" 2.5US ", WIDTH_MIN_NS, WIDTH_MAX_NS, None).unwrap(),
            2_500
        );
        assert_eq!(
            parse_duration_ns("0.5Ms", WIDTH_MIN_NS, WIDTH_MAX_NS, None).unwrap(),
            500_000
        );
        assert_eq!(parse_duration_ns("0ns", 0, DELAY_MAX_NS, None).unwrap(), 0);
        assert_eq!(
            parse_duration_ns("10.2BIT", 0, DELAY_MAX_NS, Some(1_000_000)).unwrap(),
            10_200
        );
        // 1 bit @ 300_000 bit/s = 3333.333... ns -> 3333
        assert_eq!(
            parse_duration_ns("1bit", WIDTH_MIN_NS, WIDTH_MAX_NS, Some(300_000)).unwrap(),
            3_333
        );
        // 1 bit @ 600_000 bit/s = 1666.666... ns -> 1667
        assert_eq!(
            parse_duration_ns("1bit", WIDTH_MIN_NS, WIDTH_MAX_NS, Some(600_000)).unwrap(),
            1_667
        );
        // Exact half-up check: 0.5 bit @ 1_000_000_000 bit/s? Use 3 / 2_000_000_000 -> instead:
        // 3 bit @ 2_000_000_000 = 1.5 ns -> 2 ns (with min=0)
        assert_eq!(
            parse_duration_ns("3bit", 0, 100, Some(2_000_000_000)).unwrap(),
            2
        );
    }

    #[test]
    fn parse_duration_rejects_invalid_inputs() {
        assert!(matches!(
            parse_duration_ns("0.5ns", 0, DELAY_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns("3bit", 0, DELAY_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns("3bit", 0, DELAY_MAX_NS, Some(0)),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns("99ns", WIDTH_MIN_NS, WIDTH_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns("-5us", WIDTH_MIN_NS, WIDTH_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns("100", WIDTH_MIN_NS, WIDTH_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_duration_ns(".5us", WIDTH_MIN_NS, WIDTH_MAX_NS, None),
            Err(XcanError::InvalidArgument(_))
        ));
    }

    #[test]
    fn encode_inject_unlock_matches_unlk_magic() {
        assert_eq!(encode_inject_unlock(), *b"UNLK");
    }
}
