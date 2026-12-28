//! Boot Interface 0 firmware update and product configuration protocol (`v1`).
//!
//! Pure wire codecs and state machine matching `docs/protocol/boot.md` and `tools/xcan_fw.py`.

use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::error::{Result, XcanError};
use crate::transport::{ControlTransport, usb_ids};
use crate::types::{BootConfig, BootInfo, BootStatus, BootUpdateState, DeviceMode};

/// Supported Boot protocol version.
pub const PROTOCOL_VERSION: u16 = 1;

/// `GET_INFO` vendor control request (IN, 40 B).
pub const REQ_GET_INFO: u8 = 0x01;
/// `GET_STATUS` vendor control request (IN, 16 B).
pub const REQ_GET_STATUS: u8 = 0x02;
/// `FW_BEGIN` vendor control request (OUT, 8 B).
pub const REQ_FW_BEGIN: u8 = 0x10;
/// `FW_DATA` vendor control request (OUT, 1..=128 B, `wValue` = block index).
pub const REQ_FW_DATA: u8 = 0x11;
/// `FW_FINISH` vendor control request (OUT, 0 B).
pub const REQ_FW_FINISH: u8 = 0x12;
/// `FW_ABORT` vendor control request (OUT, 0 B).
pub const REQ_FW_ABORT: u8 = 0x13;
/// `CFG_READ` vendor control request (IN, 48 B).
pub const REQ_CFG_READ: u8 = 0x20;
/// `CFG_WRITE` vendor control request (OUT, 48 B).
pub const REQ_CFG_WRITE: u8 = 0x21;
/// `REBOOT` vendor control request (OUT, 0 B, `wValue`: 0 = normal, 1 = stay in Boot).
pub const REQ_REBOOT: u8 = 0x30;

/// Data block transfer size for `FW_DATA` (bytes).
pub const BLOCK_SIZE: usize = 128;
/// Required `MCUboot` signed image header size (bytes).
pub const HEADER_SIZE: usize = 0x200;
/// App flash slot capacity (bytes, 38 x 2 KiB pages).
pub const APP_CAPACITY: usize = 77_824;
/// `MCUboot` image header magic (`IMAGE_MAGIC`).
pub const IMAGE_MAGIC: u32 = 0x96F3_B83D;

const TLV_INFO_MAGIC: u16 = 0x6907;
const TLV_PROTECTED_INFO_MAGIC: u16 = 0x6908;
const TLV_HEADER_LEN: usize = 4;
const TLV_KEYHASH: u16 = 0x01;
const TLV_SHA256: u16 = 0x10;
const TLV_ECDSA_SIG: u16 = 0x22;
const MAX_ECDSA_TLV_LEN: usize = 128;

/// Wire length of Boot `GET_INFO` response.
pub const BOOT_INFO_LEN: usize = 40;
/// Wire length of Boot `GET_STATUS` response.
pub const BOOT_STATUS_LEN: usize = 16;
/// Wire length of `FW_BEGIN` request payload.
pub const FW_BEGIN_LEN: usize = 8;
/// Wire length of `CFG_READ` / `CFG_WRITE` payload.
pub const BOOT_CONFIG_LEN: usize = 48;
/// Maximum ASCII length of `BootConfig::serial`.
pub const CFG_SERIAL_MAX_LEN: usize = 20;
/// Maximum ASCII length of `BootConfig::label`.
pub const CFG_LABEL_MAX_LEN: usize = 24;

/// Default timeout for read-only Boot control IN transfers.
pub const IN_TIMEOUT: Duration = Duration::from_millis(250);
/// Default timeout for Boot control OUT transfers.
pub const OUT_TIMEOUT: Duration = Duration::from_millis(1000);
/// Default wait-idle deadline for quick operations (`initial_idle`, `CFG_WRITE`, `FW_ABORT`).
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(2);
/// Default wait-idle deadline for flash erase and block programming (`FW_BEGIN`, `FW_DATA`).
pub const ERASE_TIMEOUT: Duration = Duration::from_secs(3);
/// Default wait-idle deadline for full-slot CRC and signature verification (`FW_FINISH`).
pub const FINISH_TIMEOUT: Duration = Duration::from_secs(5);
/// Default polling interval while waiting for `busy == 0`.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(20);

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

/// Human-readable description for Boot protocol error codes (`1..=8`).
pub const fn boot_error_detail(code: u8) -> &'static str {
    match code {
        0 => "success",
        1 => "flash erase failed",
        2 => "flash program failed",
        3 => "image length mismatch",
        4 => "CRC-32 mismatch",
        5 => "invalid image or signature",
        6 => "config write failed",
        7 => "invalid config content",
        8 => "aborted",
        _ => "unknown boot error",
    }
}

/// Decode Boot `0x01 GET_INFO` response (`len >= 40`, `protocol_version == 1`).
pub fn decode_boot_info(data: &[u8]) -> Result<BootInfo> {
    if data.len() < BOOT_INFO_LEN {
        return Err(XcanError::Protocol(format!(
            "Boot GET_INFO payload too short: got {} bytes, expected at least {BOOT_INFO_LEN}",
            data.len()
        )));
    }

    let protocol_version = read_le_u16(data, 0);
    if protocol_version != PROTOCOL_VERSION {
        return Err(XcanError::Protocol(format!(
            "unsupported Boot protocol version {protocol_version} (expected {PROTOCOL_VERSION})"
        )));
    }

    let flags = data[5];
    let mut device_id = [0u8; 12];
    device_id.copy_from_slice(&data[28..40]);

    Ok(BootInfo {
        protocol_version,
        boot_version: (data[2], data[3], data[4]),
        dev_key: (flags & (1 << 0)) != 0,
        app_valid: (flags & (1 << 1)) != 0,
        config_valid: (flags & (1 << 2)) != 0,
        block_size: read_le_u16(data, 6),
        app_capacity: read_le_u32(data, 8),
        app_version: (
            data[12],
            data[13],
            read_le_u16(data, 14),
            read_le_u32(data, 16),
        ),
        boot_reason: data[20],
        device_id,
    })
}

/// Decode Boot `0x02 GET_STATUS` response (`len >= 16`).
pub fn decode_boot_status(data: &[u8]) -> Result<BootStatus> {
    if data.len() < BOOT_STATUS_LEN {
        return Err(XcanError::Protocol(format!(
            "Boot GET_STATUS payload too short: got {} bytes, expected at least {BOOT_STATUS_LEN}",
            data.len()
        )));
    }

    let state = BootUpdateState::from_raw(data[0]).ok_or_else(|| {
        XcanError::Protocol(format!(
            "unknown boot update state {} in GET_STATUS",
            data[0]
        ))
    })?;

    let busy = match data[1] {
        0 => false,
        1 => true,
        other => {
            return Err(XcanError::Protocol(format!(
                "invalid busy flag {other} in Boot GET_STATUS"
            )));
        }
    };

    Ok(BootStatus {
        state,
        busy,
        error: data[2],
        received: read_le_u32(data, 4),
        size: read_le_u32(data, 8),
        next_block: read_le_u32(data, 12),
    })
}

/// Encode 8-byte `0x10 FW_BEGIN` payload (`size`, `crc32` in little-endian).
pub fn encode_fw_begin(size: u32, crc32: u32) -> [u8; FW_BEGIN_LEN] {
    let mut out = [0u8; FW_BEGIN_LEN];
    out[0..4].copy_from_slice(&size.to_le_bytes());
    out[4..8].copy_from_slice(&crc32.to_le_bytes());
    out
}

fn decode_padded_ascii(field: &[u8], name: &str) -> Result<String> {
    let mut seen_nul = false;
    let mut len = 0usize;

    for (idx, &byte) in field.iter().enumerate() {
        if byte == 0 {
            seen_nul = true;
        } else if seen_nul {
            return Err(XcanError::Protocol(format!(
                "Boot config field '{name}' contains non-zero byte 0x{byte:02X} after NUL at offset {idx}"
            )));
        } else if !(0x20..=0x7E).contains(&byte) {
            return Err(XcanError::Protocol(format!(
                "Boot config field '{name}' contains non-printable byte 0x{byte:02X} at offset {idx}"
            )));
        } else {
            len = idx + 1;
        }
    }

    let text = std::str::from_utf8(&field[..len]).map_err(|err| {
        XcanError::Protocol(format!("Boot config field '{name}' UTF-8 error: {err}"))
    })?;
    Ok(text.to_string())
}

fn encode_padded_ascii(text: &str, dst: &mut [u8], name: &str) -> Result<()> {
    let bytes = text.as_bytes();
    if bytes.len() > dst.len() {
        return Err(XcanError::InvalidArgument(format!(
            "Boot config field '{name}' exceeds maximum length of {} bytes (got {})",
            dst.len(),
            bytes.len()
        )));
    }
    for (idx, &byte) in bytes.iter().enumerate() {
        if !(0x20..=0x7E).contains(&byte) {
            return Err(XcanError::InvalidArgument(format!(
                "Boot config field '{name}' contains non-printable ASCII byte 0x{byte:02X} at offset {idx}"
            )));
        }
    }
    dst.fill(0);
    dst[..bytes.len()].copy_from_slice(bytes);
    Ok(())
}

/// Decode 48-byte Boot configuration (`CFG_READ`).
///
/// Validates reserved bytes are zero, characters are printable ASCII (`0x20..=0x7E`),
/// and no non-zero byte appears after a NUL padding byte.
pub fn decode_boot_config(data: &[u8]) -> Result<BootConfig> {
    if data.len() != BOOT_CONFIG_LEN {
        return Err(XcanError::Protocol(format!(
            "Boot config payload must be exactly {BOOT_CONFIG_LEN} bytes, got {}",
            data.len()
        )));
    }

    if data[1..4] != [0, 0, 0] {
        return Err(XcanError::Protocol(format!(
            "Boot config reserved bytes must be zero, got {:02X?}",
            &data[1..4]
        )));
    }

    let serial = decode_padded_ascii(&data[4..24], "serial")?;
    let label = decode_padded_ascii(&data[24..48], "label")?;

    Ok(BootConfig {
        hw_revision: data[0],
        serial,
        label,
    })
}

/// Validate and encode a 48-byte Boot configuration (`CFG_WRITE`).
pub fn encode_boot_config(cfg: &BootConfig) -> Result<[u8; BOOT_CONFIG_LEN]> {
    let mut out = [0u8; BOOT_CONFIG_LEN];
    out[0] = cfg.hw_revision;
    encode_padded_ascii(&cfg.serial, &mut out[4..24], "serial")?;
    encode_padded_ascii(&cfg.label, &mut out[24..48], "label")?;
    Ok(out)
}

/// Check the `MCUboot` layout and SHA-256 digest and return the transport CRC-32.
/// Boot verifies the signature against its own public key.
pub fn validate_signed_image(data: &[u8]) -> Result<u32> {
    if data.len() <= HEADER_SIZE || data.len() > APP_CAPACITY {
        return Err(XcanError::InvalidArgument(format!(
            "signed image size {} bytes must be in ({HEADER_SIZE}..={APP_CAPACITY})",
            data.len()
        )));
    }

    let magic = read_le_u32(data, 0);
    if magic != IMAGE_MAGIC {
        return Err(XcanError::InvalidArgument(format!(
            "invalid signed image magic 0x{magic:08X} (expected 0x{IMAGE_MAGIC:08X})"
        )));
    }

    let header_size = read_le_u16(data, 8);
    if usize::from(header_size) != HEADER_SIZE {
        return Err(XcanError::InvalidArgument(format!(
            "invalid signed image header_size 0x{header_size:X} (expected 0x{HEADER_SIZE:X})"
        )));
    }

    let protected_size = read_le_u16(data, 10);
    let image_size = read_le_u32(data, 12);
    if image_size == 0 {
        return Err(XcanError::InvalidArgument(
            "signed image declares zero payload size".to_string(),
        ));
    }

    if read_le_u32(data, 16) != 0 {
        return Err(XcanError::InvalidArgument(
            "X-CAN Boot requires image flags to be zero".into(),
        ));
    }

    let payload_end = u64::from(header_size) + u64::from(image_size);
    let protected_end = payload_end + u64::from(protected_size);
    if protected_end + TLV_HEADER_LEN as u64 > data.len() as u64 {
        return Err(XcanError::InvalidArgument(
            "signed image is truncated before its TLV records".into(),
        ));
    }
    let (payload_end, protected_end) = (payload_end as usize, protected_end as usize);
    let protected = &data[payload_end..protected_end];
    let unprotected = &data[protected_end..];
    validate_image_tlvs(protected, unprotected, &data[..protected_end])?;
    Ok(crc32fast::hash(data))
}

fn validate_image_tlvs(protected: &[u8], unprotected: &[u8], signed: &[u8]) -> Result<()> {
    let mut digest = None;
    let mut key_seen = false;
    let mut signature_found = false;
    for (section, magic) in [
        (protected, TLV_PROTECTED_INFO_MAGIC),
        (unprotected, TLV_INFO_MAGIC),
    ] {
        let is_protected = magic == TLV_PROTECTED_INFO_MAGIC;
        if is_protected && section.is_empty() {
            continue;
        }
        let name = if is_protected {
            "protected"
        } else {
            "unprotected"
        };
        if section.len() < TLV_HEADER_LEN || read_le_u16(section, 0) != magic {
            return Err(XcanError::InvalidArgument(format!(
                "invalid {name} image TLV info header"
            )));
        }
        let total = usize::from(read_le_u16(section, 2));
        if !(TLV_HEADER_LEN..=section.len()).contains(&total)
            || (is_protected && total != section.len())
        {
            return Err(XcanError::InvalidArgument(format!(
                "invalid {name} image TLV total"
            )));
        }
        // MCUboot stops at the declared TLV end. Only erased flash bytes may follow it in a file.
        if section[total..].iter().any(|&byte| byte != 0xff) {
            return Err(XcanError::InvalidArgument(
                "non-0xFF padding after the image TLVs".into(),
            ));
        }
        let mut records = &section[TLV_HEADER_LEN..total];
        while !records.is_empty() {
            if records.len() < TLV_HEADER_LEN {
                return Err(XcanError::InvalidArgument(format!(
                    "truncated {name} image TLV record header"
                )));
            }
            let kind = read_le_u16(records, 0);
            let end = TLV_HEADER_LEN + usize::from(read_le_u16(records, 2));
            if end > records.len() {
                return Err(XcanError::InvalidArgument(format!(
                    "image TLV {kind:#06x} extends beyond the {name} section"
                )));
            }
            let (record, rest) = records.split_at(end);
            records = rest;
            let value = &record[TLV_HEADER_LEN..];
            match kind {
                TLV_SHA256 => {
                    let expected = digest.get_or_insert_with(|| Sha256::digest(signed));
                    if value != &expected[..] {
                        return Err(XcanError::InvalidArgument("image SHA-256 TLV does not match the header, payload and protected TLVs".into()));
                    }
                }
                TLV_KEYHASH if (1..=32).contains(&value.len()) => key_seen = true,
                TLV_KEYHASH => {
                    return Err(XcanError::InvalidArgument(
                        "invalid image key hash TLV length".into(),
                    ));
                }
                TLV_ECDSA_SIG => {
                    signature_found |= key_seen && (1..=MAX_ECDSA_TLV_LEN).contains(&value.len());
                    key_seen = false;
                }
                // Other unprotected TLV types allowed by the configured MCUboot verifier.
                0x02 | 0x11 | 0x12 | 0x20 | 0x21 | 0x23 | 0x24 | 0x30..=0x33 => {}
                _ if is_protected => {}
                _ => {
                    return Err(XcanError::InvalidArgument(format!(
                        "image TLV {kind:#06x} must be protected"
                    )));
                }
            }
        }
    }
    if digest.is_none() {
        return Err(XcanError::InvalidArgument(
            "image is missing its SHA-256 TLV".into(),
        ));
    }
    if !signature_found {
        return Err(XcanError::InvalidArgument(
            "image is missing an ECDSA signature TLV with a key hash".into(),
        ));
    }
    Ok(())
}

/// Client for Boot Interface 0 firmware update and configuration requests.
pub struct BootClient<'a, T: ControlTransport + ?Sized> {
    transport: &'a T,
    poll_interval: Duration,
}

impl<'a, T: ControlTransport + ?Sized> BootClient<'a, T> {
    /// Wrap a control transport for Boot Interface 0 requests.
    pub const fn new(transport: &'a T) -> Self {
        Self {
            transport,
            poll_interval: DEFAULT_POLL_INTERVAL,
        }
    }

    /// Override the polling interval used by [`Self::wait_idle`].
    #[must_use]
    pub const fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    /// Borrow the underlying transport.
    pub const fn transport(&self) -> &'a T {
        self.transport
    }

    fn require_boot_mode(&self) -> Result<()> {
        let actual = self.transport.mode();
        if actual != DeviceMode::Boot {
            return Err(XcanError::WrongMode {
                expected: DeviceMode::Boot.as_str(),
                actual: actual.as_str(),
            });
        }
        Ok(())
    }

    /// Query `0x01 GET_INFO` (requires Boot mode).
    pub fn get_info(&self) -> Result<BootInfo> {
        self.require_boot_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_BOOT,
            REQ_GET_INFO,
            0,
            BOOT_INFO_LEN,
            IN_TIMEOUT,
        )?;
        decode_boot_info(&buf)
    }

    /// Query `0x02 GET_STATUS` (requires Boot mode).
    pub fn get_status(&self) -> Result<BootStatus> {
        self.get_status_with_timeout(IN_TIMEOUT)
    }

    fn get_status_with_timeout(&self, timeout: Duration) -> Result<BootStatus> {
        self.require_boot_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_BOOT,
            REQ_GET_STATUS,
            0,
            BOOT_STATUS_LEN,
            timeout,
        )?;
        decode_boot_status(&buf)
    }

    /// Poll `GET_STATUS` until `busy == 0` within `timeout`.
    ///
    /// Read-only `GET_STATUS` timeouts are retried until the overall deadline expires.
    /// When `check_error` is `true`, a non-zero `status.error` is converted into
    /// [`XcanError::BootError`].
    pub fn wait_idle(&self, timeout: Duration, check_error: bool) -> Result<BootStatus> {
        self.require_boot_mode()?;
        let deadline = Instant::now() + timeout;

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let req_timeout = remaining.min(IN_TIMEOUT).max(Duration::from_millis(1));

            match self.get_status_with_timeout(req_timeout) {
                Ok(status) => {
                    if !status.busy {
                        if check_error && status.error != 0 {
                            return Err(XcanError::BootError {
                                code: status.error,
                                detail: boot_error_detail(status.error),
                            });
                        }
                        return Ok(status);
                    }
                }
                Err(XcanError::Timeout { .. }) => {
                    // GET_STATUS is read-only; retry within the total wait_idle deadline.
                }
                Err(err) => return Err(err),
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(XcanError::Timeout {
                    operation: "waiting for Boot idle".to_string(),
                });
            }

            let sleep_for = self.poll_interval.min(remaining);
            if !sleep_for.is_zero() {
                std::thread::sleep(sleep_for);
            }
        }
    }

    /// Read and decode the 48-byte product configuration (`0x20 CFG_READ`).
    pub fn read_config(&self) -> Result<BootConfig> {
        self.require_boot_mode()?;
        let buf = self.transport.control_in(
            usb_ids::INTERFACE_BOOT,
            REQ_CFG_READ,
            0,
            BOOT_CONFIG_LEN,
            IN_TIMEOUT,
        )?;
        decode_boot_config(&buf)
    }

    /// Write product configuration (`0x21 CFG_WRITE`), wait for idle, and verify
    /// exact byte-for-byte readback via `0x20 CFG_READ`.
    pub fn write_config_verified(&self, cfg: &BootConfig) -> Result<()> {
        self.require_boot_mode()?;
        let expected = encode_boot_config(cfg)?;

        // Wait for any stale initial busy (e.g. FW_ABORT on connect) without failing on old error.
        let _ = self.wait_idle(IDLE_TIMEOUT, false)?;

        self.transport.control_out(
            usb_ids::INTERFACE_BOOT,
            REQ_CFG_WRITE,
            0,
            &expected,
            OUT_TIMEOUT,
        )?;
        let _ = self.wait_idle(IDLE_TIMEOUT, true)?;

        let actual = self.transport.control_in(
            usb_ids::INTERFACE_BOOT,
            REQ_CFG_READ,
            0,
            BOOT_CONFIG_LEN,
            IN_TIMEOUT,
        )?;
        if actual.as_slice() != expected.as_slice() {
            return Err(XcanError::Protocol(
                "Boot config readback does not match written payload".to_string(),
            ));
        }
        let _ = decode_boot_config(&actual)?;
        Ok(())
    }

    /// Upload and verify a signed firmware image following the `xcan_fw.py` protocol sequence:
    /// `initial_idle` -> `GET_INFO` check -> `FW_BEGIN` -> chunked `FW_DATA` with single
    /// timeout recovery -> `FW_FINISH`.
    pub fn upload_image(
        &self,
        data: &[u8],
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        let crc32 = validate_signed_image(data)?;
        self.upload_validated_image(data, crc32, on_progress)
    }

    pub(crate) fn upload_validated_image(
        &self,
        data: &[u8],
        crc32: u32,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<()> {
        self.require_boot_mode()?;
        let total = data.len();
        let total_u32 = u32::try_from(total).map_err(|_| {
            XcanError::InvalidArgument("signed image length overflows u32".to_string())
        })?;

        let _ = self.wait_idle(IDLE_TIMEOUT, false)?;

        let info = self.get_info()?;
        if usize::from(info.block_size) != BLOCK_SIZE || info.app_capacity as usize != APP_CAPACITY
        {
            return Err(XcanError::Protocol(format!(
                "Boot geometry mismatch: got block_size={}, app_capacity={}, expected {BLOCK_SIZE}/{APP_CAPACITY}",
                info.block_size, info.app_capacity
            )));
        }

        let begin_payload = encode_fw_begin(total_u32, crc32);
        self.transport.control_out(
            usb_ids::INTERFACE_BOOT,
            REQ_FW_BEGIN,
            0,
            &begin_payload,
            OUT_TIMEOUT,
        )?;
        let begin_status = self.wait_idle(ERASE_TIMEOUT, true)?;
        if (
            begin_status.state,
            begin_status.received,
            begin_status.size,
            begin_status.next_block,
        ) != (BootUpdateState::Receiving, 0, total_u32, 0)
        {
            return Err(XcanError::Protocol(format!(
                "FW_BEGIN left Boot in unexpected status: {begin_status:?}"
            )));
        }

        for (number, block) in data.chunks(BLOCK_SIZE).enumerate() {
            let offset = number * BLOCK_SIZE;
            self.send_block(block, number, offset, total_u32)?;
            on_progress(offset + block.len(), total);
        }

        self.transport
            .control_out(usb_ids::INTERFACE_BOOT, REQ_FW_FINISH, 0, &[], OUT_TIMEOUT)?;
        let finish_status = self.wait_idle(FINISH_TIMEOUT, true)?;
        if finish_status.state != BootUpdateState::Done {
            return Err(XcanError::Protocol(format!(
                "FW_FINISH did not transition Boot to Done (got {:?})",
                finish_status.state
            )));
        }

        Ok(())
    }

    fn send_block(&self, block: &[u8], number: usize, offset: usize, total: u32) -> Result<()> {
        let block_num_u16 = u16::try_from(number)
            .map_err(|_| XcanError::Protocol(format!("block number {number} exceeds u16 range")))?;
        let block_num_u32 = u32::from(block_num_u16);
        let offset_u32 = u32::try_from(offset)
            .map_err(|_| XcanError::Protocol(format!("block offset {offset} exceeds u32 range")))?;
        let expected_next = block_num_u32 + 1;
        let expected_received = offset_u32
            + u32::try_from(block.len())
                .map_err(|_| XcanError::Protocol("block length exceeds u32".to_string()))?;

        let deadline = Instant::now() + ERASE_TIMEOUT;

        for attempt in 0..2 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let send_timeout = remaining.min(OUT_TIMEOUT).max(Duration::from_millis(1));

            match self.transport.control_out(
                usb_ids::INTERFACE_BOOT,
                REQ_FW_DATA,
                block_num_u16,
                block,
                send_timeout,
            ) {
                Ok(()) => {
                    let wait_rem = deadline.saturating_duration_since(Instant::now());
                    let status = self.wait_idle(wait_rem, true)?;
                    if (
                        status.state,
                        status.next_block,
                        status.received,
                        status.size,
                    ) == (
                        BootUpdateState::Receiving,
                        expected_next,
                        expected_received,
                        total,
                    ) {
                        return Ok(());
                    }
                    return Err(XcanError::Protocol(format!(
                        "FW_DATA block {number}: unexpected Boot progress (state={:?}, next_block={}, received={}, size={})",
                        status.state, status.next_block, status.received, status.size
                    )));
                }
                Err(XcanError::Timeout { .. }) => {
                    let wait_rem = deadline.saturating_duration_since(Instant::now());
                    let status = self.wait_idle(wait_rem, true)?;
                    if status.state == BootUpdateState::Receiving && status.size == total {
                        if status.next_block == expected_next
                            && status.received == expected_received
                        {
                            // Device accepted the block before the USB status stage timed out.
                            return Ok(());
                        }
                        if status.next_block == block_num_u32
                            && status.received == offset_u32
                            && attempt == 0
                        {
                            // Device did not receive this block yet; retry once.
                            continue;
                        }
                    }
                    return Err(XcanError::Timeout {
                        operation: format!(
                            "FW_DATA block {number} timed out and cannot resume (device expects block {})",
                            status.next_block
                        ),
                    });
                }
                Err(err) => return Err(err),
            }
        }

        Err(XcanError::Timeout {
            operation: format!("FW_DATA block {number} failed after retry"),
        })
    }

    /// Abort an in-progress firmware update (`0x13 FW_ABORT`) and wait until idle.
    pub fn abort(&self) -> Result<BootStatus> {
        self.require_boot_mode()?;
        self.transport
            .control_out(usb_ids::INTERFACE_BOOT, REQ_FW_ABORT, 0, &[], OUT_TIMEOUT)?;
        let status = self.wait_idle(IDLE_TIMEOUT, false)?;
        if status.state != BootUpdateState::Idle {
            return Err(XcanError::Protocol(format!(
                "FW_ABORT did not return Boot to Idle (got {:?})",
                status.state
            )));
        }
        Ok(status)
    }

    /// Reboot the device (`0x30 REBOOT`): `stay_in_boot = false` boots App (`wValue = 0`),
    /// `stay_in_boot = true` stays in Boot (`wValue = 1`).
    pub fn reboot(&self, stay_in_boot: bool) -> Result<()> {
        self.require_boot_mode()?;
        let value = u16::from(stay_in_boot);
        match self.transport.control_out(
            usb_ids::INTERFACE_BOOT,
            REQ_REBOOT,
            value,
            &[],
            OUT_TIMEOUT,
        ) {
            Ok(()) => {}
            Err(XcanError::Disconnected { .. }) => return Ok(()),
            Err(err) => return Err(err),
        }

        // Once accepted, status may fail as Boot leaves the bus. The caller checks the new mode.
        match self.wait_idle(IDLE_TIMEOUT, true) {
            Ok(_)
            | Err(
                XcanError::Stall { .. }
                | XcanError::Io(_)
                | XcanError::Disconnected { .. }
                | XcanError::Timeout { .. },
            ) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_detail_covers_all_codes() {
        for code in 1..=8 {
            assert_ne!(boot_error_detail(code), "unknown boot error");
        }
        assert_eq!(boot_error_detail(0), "success");
        assert_eq!(boot_error_detail(99), "unknown boot error");
    }

    #[test]
    fn config_roundtrip_full_and_empty() {
        let empty = BootConfig {
            hw_revision: 0,
            serial: String::new(),
            label: String::new(),
        };
        let encoded_empty = encode_boot_config(&empty).unwrap();
        assert_eq!(encoded_empty, [0u8; BOOT_CONFIG_LEN]);
        assert_eq!(decode_boot_config(&encoded_empty).unwrap(), empty);

        let full = BootConfig {
            hw_revision: 255,
            serial: "X".repeat(CFG_SERIAL_MAX_LEN),
            label: "~".repeat(CFG_LABEL_MAX_LEN),
        };
        let encoded_full = encode_boot_config(&full).unwrap();
        assert_eq!(decode_boot_config(&encoded_full).unwrap(), full);
    }

    #[test]
    fn config_rejects_bad_reserved_and_nul_gaps() {
        let mut bad_reserved = [0u8; BOOT_CONFIG_LEN];
        bad_reserved[1] = 1;
        assert!(matches!(
            decode_boot_config(&bad_reserved),
            Err(XcanError::Protocol(_))
        ));

        let mut bad_gap = [0u8; BOOT_CONFIG_LEN];
        bad_gap[4] = b'A';
        bad_gap[5] = 0;
        bad_gap[6] = b'B';
        assert!(matches!(
            decode_boot_config(&bad_gap),
            Err(XcanError::Protocol(_))
        ));

        let mut bad_ascii = [0u8; BOOT_CONFIG_LEN];
        bad_ascii[24] = 0x7F;
        assert!(matches!(
            decode_boot_config(&bad_ascii),
            Err(XcanError::Protocol(_))
        ));
    }
}
