//! Pure, terminal-free and device-free state model for the interactive TUI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use xcan_core::capture::{CaptureFormat, CapturedFrame};
use xcan_core::session::{
    JobId, RecordingConfig, SessionConfig, SessionState, Source, Totals, UsbChannel,
};
use xcan_core::stream::{FrameFilter, FrameRing, IdStats};
use xcan_core::{BusStatus, CanFrame};

use crate::ui::i18n::Lang;
use crate::ui::text::TextInput;

/// Bounded ring capacity for the UI live frame list.
pub const LIVE_FRAME_CAPACITY: usize = 4_096;
/// Maximum bounded wait when shutting down a live session.
pub const QUIT_TIMEOUT: Duration = Duration::from_secs(3);
/// Fixed UI redraw interval (~30 FPS).
pub const REDRAW_INTERVAL: Duration = Duration::from_millis(33);
/// Minimum supported terminal dimensions before showing a resize hint.
pub const MIN_TERMINAL_WIDTH: u16 = 50;
pub const MIN_TERMINAL_HEIGHT: u16 = 14;

pub const NOMINAL_BITRATE_PRESETS: &[u32] = &[
    20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000,
];
pub const XCAN_DATA_BITRATE_PRESETS: &[Option<u32>] = &[
    None,
    Some(1_000_000),
    Some(2_000_000),
    Some(4_000_000),
    Some(8_000_000),
];
pub const JCAN_DATA_BITRATE_PRESETS: &[Option<u32>] = &[
    None,
    Some(1_000_000),
    Some(2_000_000),
    Some(4_000_000),
    Some(5_000_000),
    Some(8_000_000),
];
pub const SAMPLE_POINT_PRESETS: &[u16] = &[667, 700, 750, 800, 850, 875, 900];
pub const DATA_SAMPLE_POINT_PRESETS: &[Option<u16>] = &[
    None,
    Some(667),
    Some(700),
    Some(750),
    Some(800),
    Some(850),
    Some(875),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Setup,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupFocus {
    Sources,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    LiveFrames,
    PerId,
    Transmit,
}

impl ActiveTab {
    pub const fn next(self) -> Self {
        match self {
            Self::LiveFrames => Self::PerId,
            Self::PerId => Self::Transmit,
            Self::Transmit => Self::LiveFrames,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::LiveFrames => Self::Transmit,
            Self::PerId => Self::LiveFrames,
            Self::Transmit => Self::PerId,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterIdType {
    Any,
    Standard,
    Extended,
}

impl FilterIdType {
    pub const fn next(self) -> Self {
        match self {
            Self::Any => Self::Standard,
            Self::Standard => Self::Extended,
            Self::Extended => Self::Any,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Any => Self::Extended,
            Self::Standard => Self::Any,
            Self::Extended => Self::Standard,
        }
    }

    pub const fn extended_flag(self) -> Option<bool> {
        match self {
            Self::Any => None,
            Self::Standard => Some(false),
            Self::Extended => Some(true),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxFrameKind {
    ClassicData,
    Remote,
    Fd,
    FdBrs,
}

impl TxFrameKind {
    pub const fn next(self) -> Self {
        match self {
            Self::ClassicData => Self::Remote,
            Self::Remote => Self::Fd,
            Self::Fd => Self::FdBrs,
            Self::FdBrs => Self::ClassicData,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::ClassicData => Self::FdBrs,
            Self::Remote => Self::ClassicData,
            Self::Fd => Self::Remote,
            Self::FdBrs => Self::Fd,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ClassicData => "CAN Data",
            Self::Remote => "CAN RTR",
            Self::Fd => "CAN FD",
            Self::FdBrs => "CAN FD + BRS",
        }
    }

    pub const fn is_fd(self) -> bool {
        matches!(self, Self::Fd | Self::FdBrs)
    }

    pub const fn is_brs(self) -> bool {
        matches!(self, Self::FdBrs)
    }

    pub const fn is_rtr(self) -> bool {
        matches!(self, Self::Remote)
    }
}

/// Frame retained in the UI live ring buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiFrame {
    pub seq: u64,
    pub captured: CapturedFrame,
}

/// Per-ID display entry. `(id, extended)` is the unique key so standard `0x123`
/// and extended `0x00000123` are tracked separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdRow {
    pub id: u32,
    pub extended: bool,
    pub count: u64,
    pub period: Option<Duration>,
    pub last_frame: CanFrame,
    pub last_data: Option<Vec<u8>>,
    /// Bit `i` set when byte `i` changed on the latest data update.
    pub changed_bytes: u64,
    /// Raw `IdStats::count` observed when computing `changed_bytes`.
    pub(crate) raw_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStatus {
    Idle,
    Running,
    Done,
    Stopped,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodicEntry {
    pub slot: u64,
    pub frame: CanFrame,
    pub period_ms: u64,
    pub count: Option<u64>,
    pub job_id: Option<JobId>,
    pub status: JobStatus,
    pub confirmed: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SingleTxStatus {
    Idle,
    Sending { frame: String },
    Confirmed { frame: String },
    Error { frame: String, error: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingStatus {
    Idle,
    Starting,
    Recording,
    Flushing,
    Stopped { written: u64 },
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingInfo {
    pub status: RecordingStatus,
    pub stop_error: Option<String>,
    pub path: Option<PathBuf>,
    pub format: CaptureFormat,
}

impl Default for RecordingInfo {
    fn default() -> Self {
        Self {
            status: RecordingStatus::Idle,
            stop_error: None,
            path: None,
            format: CaptureFormat::Csv,
        }
    }
}

impl RecordingInfo {
    pub const fn is_active(&self) -> bool {
        matches!(
            self.status,
            RecordingStatus::Starting | RecordingStatus::Recording
        )
    }

    pub const fn is_pending_flush(&self) -> bool {
        matches!(
            self.status,
            RecordingStatus::Starting | RecordingStatus::Recording | RecordingStatus::Flushing
        )
    }
}

/// Active display filter (never applied to session recording).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveFilter {
    pub filter: FrameFilter,
    pub id_text: String,
    pub mask_text: String,
    pub id_type: Option<bool>,
}

impl ActiveFilter {
    pub fn is_active(&self) -> bool {
        self.filter != FrameFilter::default()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some((id, mask)) = self.filter.id_mask {
            parts.push(format!("0x{id:X}/0x{mask:X}"));
        }
        match self.filter.extended {
            Some(false) => parts.push("STD".into()),
            Some(true) => parts.push("EXT".into()),
            None => {}
        }
        parts.join(" ")
    }
}

/// Source picker and channel settings state.
#[derive(Debug, Clone)]
pub struct SetupState {
    pub sources: Vec<Source>,
    pub selected_source: usize,
    pub preferred_serial: Option<String>,
    pub scanning: bool,
    pub scan_error: Option<String>,
    pub focus: SetupFocus,
    pub setting_row: usize,
    pub usb: UsbChannel,
    pub error: Option<String>,
}

impl SetupState {
    pub fn new(preferred_serial: Option<String>) -> Self {
        Self {
            sources: Vec::new(),
            selected_source: 0,
            preferred_serial,
            scanning: false,
            scan_error: None,
            focus: SetupFocus::Sources,
            setting_row: 0,
            usb: UsbChannel::default(), // listen_only == false (Normal mode default!)
            error: None,
        }
    }

    pub fn current_source(&self) -> Option<&Source> {
        self.sources.get(self.selected_source)
    }

    pub fn is_socketcan(&self) -> bool {
        matches!(self.current_source(), Some(Source::SocketCan(_)))
    }

    pub fn is_jcan(&self) -> bool {
        matches!(self.current_source(), Some(Source::Jcan(_)))
    }

    pub fn settings_count(&self) -> usize {
        if self.is_socketcan() { 0 } else { 5 }
    }
}

/// Modal filter form state.
#[derive(Debug, Clone)]
pub struct FilterForm {
    pub id_input: TextInput,
    pub mask_input: TextInput,
    pub id_type: FilterIdType,
    pub focus: usize,
    pub error: Option<String>,
}

/// Modal single-send or periodic-job form state.
#[derive(Debug, Clone)]
pub struct TxForm {
    pub editing_slot: Option<u64>,
    pub is_periodic: bool,
    pub id_input: TextInput,
    pub extended: bool,
    pub kind: TxFrameKind,
    pub data_input: TextInput,
    pub period_input: TextInput,
    pub count_input: TextInput,
    pub focus: usize,
    pub error: Option<String>,
}

impl TxForm {
    pub fn new_single() -> Self {
        Self {
            editing_slot: None,
            is_periodic: false,
            id_input: TextInput::new("123"),
            extended: false,
            kind: TxFrameKind::ClassicData,
            data_input: TextInput::new("11 22 33 44"),
            period_input: TextInput::new("100"),
            count_input: TextInput::new(""),
            focus: 0,
            error: None,
        }
    }

    pub fn new_periodic() -> Self {
        Self {
            is_periodic: true,
            ..Self::new_single()
        }
    }

    pub fn from_periodic(entry: &PeriodicEntry) -> Self {
        let id_str = if entry.frame.extended {
            format!("{:08X}", entry.frame.id)
        } else {
            format!("{:03X}", entry.frame.id)
        };
        let kind = if entry.frame.fd && entry.frame.brs {
            TxFrameKind::FdBrs
        } else if entry.frame.fd {
            TxFrameKind::Fd
        } else if entry.frame.rtr {
            TxFrameKind::Remote
        } else {
            TxFrameKind::ClassicData
        };
        let data_str = if entry.frame.rtr {
            entry.frame.data.len().to_string()
        } else {
            entry
                .frame
                .data
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        Self {
            editing_slot: Some(entry.slot),
            is_periodic: true,
            id_input: TextInput::new(id_str),
            extended: entry.frame.extended,
            kind,
            data_input: TextInput::new(data_str),
            period_input: TextInput::new(entry.period_ms.to_string()),
            count_input: TextInput::new(entry.count.map_or_else(String::new, |c| c.to_string())),
            focus: 0,
            error: None,
        }
    }

    pub const fn field_count(&self) -> usize {
        if self.is_periodic { 6 } else { 4 }
    }
}

/// Modal recording configuration form.
#[derive(Debug, Clone)]
pub struct RecordForm {
    pub format: CaptureFormat,
    pub path_input: TextInput,
    pub focus: usize,
    pub error: Option<String>,
}

impl RecordForm {
    pub fn new(last_format: CaptureFormat, last_path: Option<&PathBuf>) -> Self {
        let default_path = last_path.map_or_else(
            || default_recording_path(last_format),
            |p| p.to_string_lossy().into_owned(),
        );
        Self {
            format: last_format,
            path_input: TextInput::new(default_path),
            focus: 1,
            error: None,
        }
    }
}

pub fn default_recording_path(format: CaptureFormat) -> String {
    match format {
        CaptureFormat::Csv => "capture.csv".into(),
        CaptureFormat::Jsonl => "capture.jsonl".into(),
        CaptureFormat::Candump => "capture.log".into(),
    }
}

#[derive(Debug, Clone)]
pub enum Modal {
    None,
    Filter(FilterForm),
    Tx(TxForm),
    Record(RecordForm),
    OverwriteConfirm {
        path: PathBuf,
        format: CaptureFormat,
    },
    RestartConfirm,
    StartJobConfirm {
        slot: u64,
    },
    Help,
    Quitting {
        started_at: Instant,
        bus_closed: bool,
        rec_pending: bool,
        return_to_setup: bool,
    },
}

/// Side-effect commands emitted by [`App`] for the runtime shell to execute asynchronously.
#[derive(Debug, Clone)]
pub enum Action {
    ScanSources,
    OpenSession(SessionConfig),
    CloseSession,
    SendFrame(CanFrame),
    StartPeriodic {
        slot: u64,
        frame: CanFrame,
        period: Duration,
        count: Option<u64>,
    },
    UpdatePeriodic {
        slot: u64,
        job_id: JobId,
        frame: CanFrame,
        period: Duration,
    },
    StopPeriodic {
        slot: u64,
        job_id: JobId,
        delete: bool,
    },
    RestartBus,
    StartRecording(RecordingConfig),
    StopRecording,
}

/// Active session state inside the UI.
#[derive(Debug)]
pub struct LiveSessionView {
    pub source: Source,
    pub usb: UsbChannel,
    pub state: SessionState,
    pub bus: BusStatus,
    pub totals: Totals,
    pub last_event_error: Option<String>,
    pub restarting: bool,
    pub restart_error: Option<String>,
    pub seq_counter: u64,
    pub live_frames: FrameRing<UiFrame>,
    pub filtered_frames: FrameRing<UiFrame>,
    pub paused: bool,
    pub paused_frames: Option<Vec<UiFrame>>,
    pub paused_frame_indices: Vec<usize>,
    pub paused_ids: Option<Vec<IdRow>>,
    pub paused_id_source: Vec<IdRow>,
    pub follow_newest: bool,
    pub live_selected: usize,
    pub id_map: HashMap<(u32, bool), IdRow>,
    pub id_clear_baselines: HashMap<(u32, bool), u64>,
    pub id_rows_cache: Vec<IdRow>,
    pub id_selected: usize,
    pub filter: ActiveFilter,
    pub periodic_jobs: Vec<PeriodicEntry>,
    pub next_job_slot: u64,
    pub tx_selected: usize,
    pub single_tx: SingleTxStatus,
    pub recording: RecordingInfo,
}

impl LiveSessionView {
    pub fn new(source: Source, usb: UsbChannel) -> Self {
        Self {
            source,
            usb,
            state: SessionState::Opening,
            bus: BusStatus::default(),
            totals: Totals::default(),
            last_event_error: None,
            restarting: false,
            restart_error: None,
            seq_counter: 0,
            live_frames: FrameRing::new(LIVE_FRAME_CAPACITY),
            filtered_frames: FrameRing::new(LIVE_FRAME_CAPACITY),
            paused: false,
            paused_frames: None,
            paused_frame_indices: Vec::new(),
            paused_ids: None,
            paused_id_source: Vec::new(),
            follow_newest: true,
            live_selected: 0,
            id_map: HashMap::new(),
            id_clear_baselines: HashMap::new(),
            id_rows_cache: Vec::new(),
            id_selected: 0,
            filter: ActiveFilter::default(),
            periodic_jobs: Vec::new(),
            next_job_slot: 1,
            tx_selected: 0,
            single_tx: SingleTxStatus::Idle,
            recording: RecordingInfo::default(),
        }
    }

    pub const fn is_socketcan(&self) -> bool {
        matches!(self.source, Source::SocketCan(_))
    }

    pub const fn is_listen_only(&self) -> bool {
        !self.is_socketcan() && self.usb.listen_only
    }

    pub const fn is_fd_enabled(&self) -> bool {
        self.is_socketcan() || self.usb.data_bitrate.is_some()
    }

    /// Number of currently visible live frames (respecting pause and display filter).
    pub fn visible_live_len(&self) -> usize {
        if let Some(snapshot) = &self.paused_frames {
            if self.filter.is_active() {
                self.paused_frame_indices.len()
            } else {
                snapshot.len()
            }
        } else if self.filter.is_active() {
            self.filtered_frames.len()
        } else {
            self.live_frames.len()
        }
    }

    /// Fetch visible live frame at `index`.
    pub fn visible_live_get(&self, index: usize) -> Option<&UiFrame> {
        if let Some(snapshot) = &self.paused_frames {
            let index = if self.filter.is_active() {
                *self.paused_frame_indices.get(index)?
            } else {
                index
            };
            snapshot.get(index)
        } else if self.filter.is_active() {
            self.filtered_frames.iter().nth(index)
        } else {
            self.live_frames.iter().nth(index)
        }
    }

    pub fn rebuild_pause_filter(&mut self) {
        if let Some(snapshot) = &self.paused_frames {
            self.paused_frame_indices.clear();
            if self.filter.is_active() {
                self.paused_frame_indices
                    .extend(snapshot.iter().enumerate().filter_map(|(idx, row)| {
                        self.filter
                            .filter
                            .matches(&row.captured.frame)
                            .then_some(idx)
                    }));
            }
            let rows = self.paused_ids.get_or_insert_default();
            rows.clear();
            rows.extend(
                self.paused_id_source
                    .iter()
                    .filter(|row| self.filter.filter.matches(&row.last_frame))
                    .cloned(),
            );
            self.id_selected = self.id_selected.min(rows.len().saturating_sub(1));
        }
    }

    /// Visible Per-ID rows (respecting pause and display filter).
    pub fn visible_id_rows(&self) -> &[IdRow] {
        if let Some(snapshot) = &self.paused_ids {
            snapshot
        } else {
            &self.id_rows_cache
        }
    }

    /// Rebuild `id_rows_cache` sorted by `(id, extended)` and filtered by display filter.
    pub fn rebuild_id_cache(&mut self) {
        let mut rows: Vec<IdRow> = self
            .id_map
            .values()
            .filter(|row| row.count > 0 && self.filter.filter.matches(&row.last_frame))
            .cloned()
            .collect();
        rows.sort_by_key(|row| (row.id, row.extended));
        self.id_rows_cache = rows;
        let len = self.id_rows_cache.len();
        if len == 0 {
            self.id_selected = 0;
        } else if self.id_selected >= len {
            self.id_selected = len - 1;
        }
    }

    /// Merge raw `IdStats` from a `SessionBatch` into the UI per-ID tracker.
    pub fn merge_ids(&mut self, ids: &HashMap<(u32, bool), IdStats>) {
        let mut changed = false;
        for (&(id, extended), stats) in ids {
            let baseline = self
                .id_clear_baselines
                .get(&(id, extended))
                .copied()
                .unwrap_or(0);
            let display_count = stats.count.saturating_sub(baseline);
            if display_count == 0 {
                continue;
            }
            if let Some(existing) = self.id_map.get_mut(&(id, extended)) {
                if stats.count > existing.raw_count {
                    let ui_diff =
                        diff_payload(existing.last_data.as_deref(), stats.last_data.as_deref());
                    existing.changed_bytes = if stats.count == existing.raw_count + 1 {
                        stats.changed_bytes
                    } else {
                        ui_diff | stats.changed_bytes
                    };
                    existing.count = display_count;
                    existing.raw_count = stats.count;
                    existing.period = stats.period;
                    existing.last_frame = stats.last_frame.clone();
                    existing.last_data.clone_from(&stats.last_data);
                    changed = true;
                }
            } else {
                self.id_map.insert(
                    (id, extended),
                    IdRow {
                        id,
                        extended,
                        count: display_count,
                        period: stats.period,
                        last_frame: stats.last_frame.clone(),
                        last_data: stats.last_data.clone(),
                        changed_bytes: stats.changed_bytes,
                        raw_count: stats.count,
                    },
                );
                changed = true;
            }
        }
        if changed {
            self.rebuild_id_cache();
        }
    }
}

fn diff_payload(prev: Option<&[u8]>, current: Option<&[u8]>) -> u64 {
    let (Some(prev), Some(curr)) = (prev, current) else {
        return 0;
    };
    let mut mask = 0u64;
    for (idx, &byte) in curr.iter().take(64).enumerate() {
        if prev.get(idx).copied() != Some(byte) {
            mask |= 1u64 << idx;
        }
    }
    mask
}

/// Top-level application state.
pub struct App {
    pub lang: Lang,
    pub screen: Screen,
    pub active_tab: ActiveTab,
    pub setup: SetupState,
    pub session: Option<LiveSessionView>,
    pub modal: Modal,
    pub should_exit: bool,
    pub quit_timed_out: bool,
    pub last_status_notice: Option<String>,
    /// Viewport height hint from last render (used for PageUp/PageDown).
    pub last_table_height: usize,
}

impl App {
    pub fn new(lang: Lang, preferred_serial: Option<String>) -> Self {
        Self {
            lang,
            screen: Screen::Setup,
            active_tab: ActiveTab::LiveFrames,
            setup: SetupState::new(preferred_serial),
            session: None,
            modal: Modal::None,
            should_exit: false,
            quit_timed_out: false,
            last_status_notice: None,
            last_table_height: 15,
        }
    }

    /// Whether the next `Session::poll` should request the per-ID table copy.
    pub fn needs_ids(&self) -> bool {
        self.screen == Screen::Session
            && self.active_tab != ActiveTab::Transmit
            && self.session.as_ref().is_some_and(|s| !s.paused)
    }

    pub const fn is_quitting(&self) -> bool {
        matches!(self.modal, Modal::Quitting { .. })
    }
}
