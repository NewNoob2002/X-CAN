//! Desktop state and transitions without GPUI or device I/O.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

use xcan_core::capture::{CaptureFormat, CapturedFrame};
use xcan_core::session::{RecordingConfig, SessionBatch, SessionConfig, SessionEvent};
use xcan_core::stream::{FrameFilter, FrameRing, IdStats};
use xcan_core::{CanFrame, XcanError};

pub use xcan_core::BusStatus;
pub use xcan_core::session::{SessionState, Source, Totals, UsbChannel};

use crate::{i18n::Lang, tx::TxState};

pub const REFRESH_INTERVAL: Duration = Duration::from_millis(33);
pub const LIVE_FRAME_CAPACITY: usize = 16_384;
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
    Some(900),
];

#[derive(Debug)]
pub enum InputError {
    NoSource,
    SourceUnavailable,
    NominalBitrate,
    DataBitrate,
    SamplePoint,
    DataSamplePoint,
    Id,
    Mask,
    MaskWithoutId,
    Payload,
    RtrPayload,
    Dlc,
    Period,
    Count,
    JobMissing,
    CountWhileRunning,
    StartConfirmation,
    RecordingPath,
    OverwriteConfirmation,
    NoSession,
    NotRunning,
    ListenOnly,
    FdDisabled,
    RestartUnavailable,
    Busy,
    Core(XcanError),
}

impl From<XcanError> for InputError {
    fn from(error: XcanError) -> Self {
        Self::Core(error)
    }
}

#[derive(Debug, Default)]
pub enum ScanStatus {
    #[default]
    Idle,
    Scanning,
    Ready,
    Error(XcanError),
}

#[derive(Debug, Default)]
pub struct SetupState {
    pub sources: Vec<Source>,
    pub selected: Option<Source>,
    pub scan: ScanStatus,
    pub usb: UsbChannel,
    pub serial_hint: Option<String>,
}

impl SetupState {
    pub fn set_sources(&mut self, mut sources: Vec<Source>) {
        sources.sort_unstable();
        sources.dedup();
        if self
            .selected
            .as_ref()
            .is_none_or(|source| !sources.contains(source))
        {
            self.selected = match self.serial_hint.as_deref() {
                Some(hint) => {
                    let mut matches = sources.iter().filter(|source| match source {
                        Source::Xcan(serial) | Source::Jcan(serial) => {
                            serial.eq_ignore_ascii_case(hint)
                        }
                        Source::SocketCan(_) => false,
                    });
                    matches.next().filter(|_| matches.next().is_none()).cloned()
                }
                None if sources.len() == 1 => sources.first().cloned(),
                None => None,
            };
        }
        self.sources = sources;
        self.scan = ScanStatus::Ready;
    }

    pub fn session_config(&self) -> Result<SessionConfig, InputError> {
        let source = self.selected.as_ref().ok_or(InputError::NoSource)?;
        if !self.sources.contains(source) {
            return Err(InputError::SourceUnavailable);
        }
        let mut usb = self.usb;
        if !matches!(source, Source::SocketCan(_)) {
            if !NOMINAL_BITRATE_PRESETS.contains(&usb.nominal_bitrate) {
                return Err(InputError::NominalBitrate);
            }
            let presets = if matches!(source, Source::Jcan(_)) {
                JCAN_DATA_BITRATE_PRESETS
            } else {
                usb.jcan_termination = None;
                XCAN_DATA_BITRATE_PRESETS
            };
            if !presets.contains(&usb.data_bitrate) {
                return Err(InputError::DataBitrate);
            }
            if !SAMPLE_POINT_PRESETS.contains(&usb.sample_point) {
                return Err(InputError::SamplePoint);
            }
            if !DATA_SAMPLE_POINT_PRESETS.contains(&usb.data_sample_point)
                || (usb.data_bitrate.is_none() && usb.data_sample_point.is_some())
            {
                return Err(InputError::DataSamplePoint);
            }
        }
        usb.validate_for(source)?;
        Ok(SessionConfig {
            source: Some(source.clone()),
            usb,
            ..SessionConfig::default()
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FilterIdType {
    #[default]
    Any,
    Standard,
    Extended,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayFilter(FrameFilter);

impl DisplayFilter {
    pub fn parse(id: &str, mask: &str, id_type: FilterIdType) -> Result<Self, InputError> {
        let max = if id_type == FilterIdType::Standard {
            0x7ff
        } else {
            0x1fff_ffff
        };
        let id_mask = if id.trim().is_empty() {
            if !mask.trim().is_empty() {
                return Err(InputError::MaskWithoutId);
            }
            None
        } else {
            let id = parse_hex(id)
                .filter(|&id| id <= max)
                .ok_or(InputError::Id)?;
            let mask = if mask.trim().is_empty() {
                max
            } else {
                parse_hex(mask)
                    .filter(|&mask| mask <= max)
                    .ok_or(InputError::Mask)?
            };
            Some((id, mask))
        };
        let extended = match id_type {
            FilterIdType::Any => None,
            FilterIdType::Standard => Some(false),
            FilterIdType::Extended => Some(true),
        };
        Ok(Self(FrameFilter {
            id_mask,
            extended,
            ..FrameFilter::default()
        }))
    }

    pub fn matches(&self, frame: &CanFrame) -> bool {
        self.0.matches(frame)
    }
}

pub(crate) fn parse_hex(value: &str) -> Option<u32> {
    let value = value.trim();
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    hex.bytes()
        .all(|byte| byte.is_ascii_hexdigit())
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisplayView {
    #[default]
    Live,
    PerId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdRow {
    pub id: u32,
    pub extended: bool,
    pub count: u64,
    pub period: Option<Duration>,
    pub last_frame: CanFrame,
    pub changed_bytes: u64,
}

type IdKey = (u32, bool);

#[derive(Debug)]
struct DisplaySnapshot {
    frames: FrameRing<CapturedFrame>,
    ids: Vec<IdRow>,
}

#[derive(Debug)]
pub struct DisplayState {
    pub view: DisplayView,
    pub follow_tail: bool,
    pub filter: DisplayFilter,
    frames: FrameRing<CapturedFrame>,
    ids: Vec<IdRow>,
    id_baselines: HashMap<IdKey, u64>,
    paused: Option<DisplaySnapshot>,
}

impl Default for DisplayState {
    fn default() -> Self {
        Self {
            view: DisplayView::Live,
            follow_tail: true,
            filter: DisplayFilter::default(),
            frames: FrameRing::new(LIVE_FRAME_CAPACITY),
            ids: Vec::new(),
            id_baselines: HashMap::new(),
            paused: None,
        }
    }
}

impl DisplayState {
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused && self.paused.is_none() {
            self.paused = Some(DisplaySnapshot {
                frames: self.frames.clone(),
                ids: self.ids.clone(),
            });
        } else if !paused {
            self.paused = None;
        }
    }

    pub fn visible_frames(&self) -> impl DoubleEndedIterator<Item = &CapturedFrame> {
        self.paused
            .as_ref()
            .map_or(&self.frames, |paused| &paused.frames)
            .iter()
            .filter(|entry| self.filter.matches(&entry.frame))
    }

    pub fn visible_ids(&self) -> impl ExactSizeIterator<Item = &IdRow> {
        self.paused
            .as_ref()
            .map_or(&self.ids, |paused| &paused.ids)
            .iter()
    }

    pub fn filtered_ids(&self) -> impl Iterator<Item = &IdRow> {
        self.visible_ids()
            .filter(|row| self.filter.matches(&row.last_frame))
    }

    pub const fn evicted_frames(&self) -> u64 {
        self.frames.dropped()
    }

    /// Clear the active table at the current display cut. Totals are session-wide.
    pub fn clear(&mut self) {
        match self.view {
            DisplayView::Live => {
                self.frames.clear();
                if let Some(paused) = &mut self.paused {
                    paused.frames.clear();
                }
            }
            DisplayView::PerId => {
                for row in self.ids.drain(..) {
                    *self.id_baselines.entry((row.id, row.extended)).or_default() += row.count;
                }
                if let Some(paused) = &mut self.paused {
                    paused.ids.clear();
                }
            }
        }
    }

    fn replace_ids(&mut self, ids: HashMap<IdKey, IdStats>) {
        self.ids.clear();
        self.ids
            .extend(ids.into_iter().filter_map(|((id, extended), stats)| {
                let count = stats
                    .count
                    .saturating_sub(*self.id_baselines.get(&(id, extended)).unwrap_or(&0));
                (count > 0).then_some(IdRow {
                    id,
                    extended,
                    count,
                    period: stats.period,
                    last_frame: stats.last_frame,
                    changed_bytes: stats.changed_bytes,
                })
            }));
        self.ids.sort_unstable_by_key(|row| (row.id, row.extended));
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Default)]
pub enum RestartStatus {
    #[default]
    Idle,
    Pending,
    Restarted,
    Error(XcanError),
}

#[derive(Debug, Default)]
pub enum RecordingStatus {
    #[default]
    Idle,
    ConfirmOverwrite(RecordingConfig),
    Starting,
    Active,
    Flushing,
    Finished,
    Error(XcanError),
}

#[derive(Debug)]
pub struct RecordingState {
    pub path: PathBuf,
    pub format: CaptureFormat,
    pub status: RecordingStatus,
    pub flushed_frames: Option<u64>,
}

impl Default for RecordingState {
    fn default() -> Self {
        Self {
            path: "capture.csv".into(),
            format: CaptureFormat::Csv,
            status: RecordingStatus::Idle,
            flushed_frames: None,
        }
    }
}

impl RecordingState {
    pub(crate) fn config(&self, overwrite: bool) -> Result<RecordingConfig, InputError> {
        if self.path.as_os_str().is_empty() {
            return Err(InputError::RecordingPath);
        }
        if overwrite
            && !matches!(&self.status, RecordingStatus::ConfirmOverwrite(config)
            if config.path == self.path && config.format == self.format)
        {
            return Err(InputError::OverwriteConfirmation);
        }
        Ok(RecordingConfig {
            path: self.path.clone(),
            format: self.format,
            overwrite,
        })
    }

    pub fn cancel_overwrite(&mut self) {
        if matches!(self.status, RecordingStatus::ConfirmOverwrite(_)) {
            self.status = RecordingStatus::Idle;
        }
    }

    pub(crate) fn apply_started(&mut self, config: RecordingConfig, result: xcan_core::Result<()>) {
        self.status = match result {
            Ok(()) => RecordingStatus::Active,
            Err(XcanError::Recording(error))
                if !config.overwrite && error.kind() == ErrorKind::AlreadyExists =>
            {
                RecordingStatus::ConfirmOverwrite(config)
            }
            Err(error) => RecordingStatus::Error(error),
        };
    }

    pub(crate) fn apply_finished(&mut self, result: xcan_core::Result<u64>) {
        match result {
            Ok(count) => {
                self.flushed_frames = Some(count);
                self.status = RecordingStatus::Finished;
            }
            Err(error) => self.status = RecordingStatus::Error(error),
        }
    }
}

#[derive(Debug)]
pub struct LiveState {
    pub source: Source,
    pub usb: UsbChannel,
    pub state: SessionState,
    pub bus: BusStatus,
    pub totals: Totals,
    pub display: DisplayState,
    pub tx: TxState,
    pub recording: RecordingState,
    pub restart: RestartStatus,
    pub last_event: Option<SessionEvent>,
    pub closing: bool,
}

impl LiveState {
    pub fn opening(source: Source, usb: UsbChannel) -> Self {
        Self {
            source,
            usb,
            state: SessionState::Opening,
            bus: BusStatus::default(),
            totals: Totals::default(),
            display: DisplayState::default(),
            tx: TxState::default(),
            recording: RecordingState::default(),
            restart: RestartStatus::Idle,
            last_event: None,
            closing: false,
        }
    }

    pub const fn uses_socketcan(&self) -> bool {
        matches!(self.source, Source::SocketCan(_))
    }

    pub fn socketcan_tx_notice(&self, lang: Lang) -> Option<&'static str> {
        self.uses_socketcan()
            .then_some(lang.text().socketcan_tx_notice)
    }

    pub(crate) fn check_transmit(&self, frame: &CanFrame) -> Result<(), InputError> {
        if self.state != SessionState::Running
            || self.closing
            || matches!(self.restart, RestartStatus::Pending)
        {
            return Err(InputError::NotRunning);
        }
        if !self.uses_socketcan() {
            if self.usb.listen_only {
                return Err(InputError::ListenOnly);
            }
            if frame.fd && self.usb.data_bitrate.is_none() {
                return Err(InputError::FdDisabled);
            }
        }
        Ok(())
    }

    pub fn apply_batch(&mut self, mut batch: SessionBatch) -> bool {
        let changed = self.state != batch.state
            || self.bus != batch.bus
            || self.totals != batch.totals
            || !batch.frames.is_empty()
            || !batch.events.is_empty()
            || batch.ids.is_some();
        self.state = batch.state;
        self.bus = batch.bus;
        self.totals = batch.totals;
        if self.state != SessionState::Running {
            self.tx.cancel_start();
        }
        if let Some(event) = batch.events.pop() {
            self.last_event = Some(event);
        }
        if let Some(ids) = batch.ids {
            self.display.replace_ids(ids);
        }
        for frame in batch.frames {
            self.display.frames.push(frame);
        }
        changed
    }
}

#[derive(Debug)]
pub struct GuiState {
    pub lang: Lang,
    pub theme: ThemeMode,
    pub setup: SetupState,
    pub live: Option<LiveState>,
    pub last_error: Option<InputError>,
    pub shutdown_timed_out: bool,
}

impl GuiState {
    pub fn new(lang: Lang, serial_hint: Option<String>) -> Self {
        Self {
            lang,
            theme: ThemeMode::default(),
            setup: SetupState {
                serial_hint,
                ..SetupState::default()
            },
            live: None,
            last_error: None,
            shutdown_timed_out: false,
        }
    }
}
