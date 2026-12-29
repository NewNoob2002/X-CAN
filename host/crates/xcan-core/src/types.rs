//! Domain data types matching `docs/protocol/control.md`, `docs/protocol/boot.md`,
//! and `module/gs_usb/gs_usb.h`.

/// Active firmware mode of an enumerated X-CAN USB device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceMode {
    App,
    Boot,
}

impl DeviceMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "App",
            Self::Boot => "Boot",
        }
    }
}

/// Summary of a discovered X-CAN USB device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub serial: String,
    pub mode: DeviceMode,
    pub bus_id: String,
    pub device_address: u8,
}

/// Controller state reported by `GET_STATUS`, `GET_CAN_DIAG`, and `gs_usb GET_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CanState {
    ErrorActive = 0,
    ErrorWarning = 1,
    ErrorPassive = 2,
    BusOff = 3,
    Stopped = 4,
}

impl CanState {
    pub const fn from_raw(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::ErrorActive),
            1 => Some(Self::ErrorWarning),
            2 => Some(Self::ErrorPassive),
            3 => Some(Self::BusOff),
            4 => Some(Self::Stopped),
            _ => None,
        }
    }
}

/// Controller telemetry. A missing value means the backend has no measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BusStatus {
    pub state: Option<CanState>,
    pub tx_errors: Option<u32>,
    pub rx_errors: Option<u32>,
    /// Device-reported receive losses since channel start, if available.
    pub device_rx_drops: Option<u32>,
    pub load: Option<BusLoad>,
}

/// Bus load in hundredths of a percent (10,000 means 100%).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusLoad {
    DeviceReported(u16),
    /// The device's theoretical frame bit count, excluding dynamic stuffing.
    LowerBound(u16),
}

/// Capability bits from App `GET_INFO.capabilities`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppCapabilities(pub u32);

impl AppCapabilities {
    pub const ENTER_BOOT: u32 = 1 << 0;
    pub const INJECT: u32 = 1 << 1;
    pub const CAN_DIAG: u32 = 1 << 2;

    pub const fn supports_enter_boot(self) -> bool {
        (self.0 & Self::ENTER_BOOT) != 0
    }

    pub const fn supports_inject(self) -> bool {
        (self.0 & Self::INJECT) != 0
    }

    pub const fn supports_can_diag(self) -> bool {
        (self.0 & Self::CAN_DIAG) != 0
    }
}

/// Decoded App `0x01 GET_INFO` response (24 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfo {
    pub protocol_version: u16,
    pub fw_major: u8,
    pub fw_minor: u8,
    pub fw_patch: u8,
    pub hw_revision: u8,
    pub capabilities: AppCapabilities,
    pub device_id: [u8; 12],
}

/// Decoded App `0x02 GET_STATUS` response (20 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStatus {
    pub uptime_ms: u32,
    pub termination_on: bool,
    pub clock_fault: bool,
    pub can_state: CanState,
    pub can_rx_dropped: u32,
    pub usb_rx_rejected: u32,
    pub log_dropped: u32,
}

/// Decoded App `0x03 GET_CAN_DIAG` response (64 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanDiag {
    pub can_state: CanState,
    pub bus_load_permille: u16,
    pub tx_errors: u32,
    pub rx_errors: u32,
    pub rx_dropped: u32,
    pub tx_failed: u32,
    pub bus_off_count: u32,
    pub err_stuff: u32,
    pub err_form: u32,
    pub err_ack: u32,
    pub err_bit_recessive: u32,
    pub err_bit_dominant: u32,
    pub err_crc: u32,
    pub rx_frames: u32,
    pub tx_frames: u32,
    pub rx_fps: u32,
    pub tx_fps: u32,
}

/// Fault injection state from `0x23 INJECT_STATUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InjectState {
    Locked = 0,
    Unlocked = 1,
    Running = 2,
}

impl InjectState {
    pub const fn from_raw(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Locked),
            1 => Some(Self::Unlocked),
            2 => Some(Self::Running),
            _ => None,
        }
    }
}

/// Most recent lock reason from `0x23 INJECT_STATUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InjectLockReason {
    PowerOn = 0,
    Host = 1,
    Timeout = 2,
    LinkOrCanDown = 3,
    DriverRejected = 4,
}

impl InjectLockReason {
    pub const fn from_raw(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::PowerOn),
            1 => Some(Self::Host),
            2 => Some(Self::Timeout),
            3 => Some(Self::LinkOrCanDown),
            4 => Some(Self::DriverRejected),
            _ => None,
        }
    }
}

/// Injection mode for `0x21 INJECT_START`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InjectMode {
    Immediate = 0,
    FrameSync = 1,
}

/// Parameters for `0x21 INJECT_START`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InjectStartRequest {
    pub mode: InjectMode,
    pub count: u16,
    pub width_ns: u32,
    pub delay_ns: u32,
}

/// Decoded `0x23 INJECT_STATUS` response (32 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InjectStatus {
    pub state: InjectState,
    pub lock_reason: InjectLockReason,
    pub remaining: u16,
    pub unlock_remaining_ms: u32,
    pub injected: u32,
    pub missed: u32,
    pub last_ns: u32,
    pub min_ns: u32,
    pub max_ns: u32,
}

/// Decoded Boot `0x01 GET_INFO` response (40 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootInfo {
    pub protocol_version: u16,
    pub boot_version: (u8, u8, u8),
    pub dev_key: bool,
    pub app_valid: bool,
    pub config_valid: bool,
    pub block_size: u16,
    pub app_capacity: u32,
    pub app_version: (u8, u8, u16, u32),
    pub boot_reason: u8,
    pub device_id: [u8; 12],
}

/// Boot firmware update state from `0x02 GET_STATUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BootUpdateState {
    Idle = 0,
    Receiving = 1,
    Done = 2,
    Failed = 3,
}

impl BootUpdateState {
    pub const fn from_raw(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Idle),
            1 => Some(Self::Receiving),
            2 => Some(Self::Done),
            3 => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Decoded Boot `0x02 GET_STATUS` response (16 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootStatus {
    pub state: BootUpdateState,
    pub busy: bool,
    pub error: u8,
    pub received: u32,
    pub size: u32,
    pub next_block: u32,
}

/// Decoded Boot `0x20 CFG_READ` / `0x21 CFG_WRITE` configuration (48 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootConfig {
    pub hw_revision: u8,
    pub serial: String,
    pub label: String,
}

/// CAN / CAN-FD bit-timing registers (matching `gs_usb` and STM32 FDCAN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanBitTiming {
    pub prop_seg: u32,
    pub phase_seg1: u32,
    pub phase_seg2: u32,
    pub sjw: u32,
    pub brp: u32,
}

/// Channel mode flags for starting a `gs_usb` CAN channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CanModeFlags {
    pub listen_only: bool,
    pub loopback: bool,
    pub one_shot: bool,
    pub hw_timestamp: bool,
    pub fd: bool,
    pub berr_reporting: bool,
}

/// Full configuration used to open/start a CAN channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanChannelConfig {
    pub nominal: CanBitTiming,
    pub data: Option<CanBitTiming>,
    pub modes: CanModeFlags,
}

/// Direction of a CAN frame observed in the host stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDirection {
    Rx,
    TxEcho,
    Error,
}

/// Unified classic CAN and CAN-FD frame representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanFrame {
    /// Raw arbitration ID (11-bit standard or 29-bit extended; flags stored separately).
    pub id: u32,
    pub extended: bool,
    pub rtr: bool,
    pub error: bool,
    pub fd: bool,
    pub brs: bool,
    pub esi: bool,
    pub overflow: bool,
    pub direction: FrameDirection,
    /// Hardware microsecond timestamp when available.
    pub timestamp_us: Option<u32>,
    /// Payload bytes (0..=8 for classic CAN, 0..=64 for CAN-FD).
    pub data: Vec<u8>,
}
