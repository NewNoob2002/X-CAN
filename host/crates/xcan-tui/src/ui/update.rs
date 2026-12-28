//! Pure update logic, key handling, and input validation for the interactive TUI.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use xcan_core::capture::{CaptureFormat, format_frame};
use xcan_core::protocol::{gs_usb, jcan};
use xcan_core::session::{
    JobId, RecordingConfig, SessionBatch, SessionConfig, SessionState, Source, UsbChannel,
};
use xcan_core::stream::{FrameFilter, FrameRing};
use xcan_core::{CanFrame, CanModeFlags, FrameDirection, XcanError};

use crate::ui::i18n::Lang;
use crate::ui::model::{
    Action, ActiveFilter, ActiveTab, App, DATA_SAMPLE_POINT_PRESETS, FilterForm, FilterIdType,
    JCAN_DATA_BITRATE_PRESETS, JobStatus, LIVE_FRAME_CAPACITY, LiveSessionView, Modal,
    NOMINAL_BITRATE_PRESETS, PeriodicEntry, QUIT_TIMEOUT, RecordForm, RecordingStatus,
    SAMPLE_POINT_PRESETS, Screen, SetupFocus, SingleTxStatus, TxForm, UiFrame,
    XCAN_DATA_BITRATE_PRESETS, default_recording_path,
};
use crate::ui::text::TextInput;

impl App {
    /// Handle a crossterm key event. Ignores non-Press events (fixes Windows double-input).
    pub fn handle_key(&mut self, key: KeyEvent, now: Instant) -> Vec<Action> {
        if key.kind != KeyEventKind::Press {
            return Vec::new();
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return self.request_quit(now, true);
        }
        if !matches!(self.modal, Modal::None) {
            return self.handle_modal_key(key);
        }
        match self.screen {
            Screen::Setup => self.handle_setup_key(key),
            Screen::Session => self.handle_session_key(key, now),
        }
    }

    /// Initiate graceful quit (or force exit if already quitting and `from_ctrl_c`).
    pub fn request_quit(&mut self, now: Instant, from_ctrl_c: bool) -> Vec<Action> {
        if let Modal::Quitting {
            return_to_setup, ..
        } = &mut self.modal
        {
            if *return_to_setup {
                *return_to_setup = false;
            } else if from_ctrl_c {
                self.last_status_notice = Some("session shutdown interrupted".into());
                self.should_exit = true;
            }
            return Vec::new();
        }
        if self.screen == Screen::Setup || self.session.is_none() {
            self.should_exit = true;
            return Vec::new();
        }
        self.begin_close(now, false)
    }

    fn begin_close(&mut self, now: Instant, return_to_setup: bool) -> Vec<Action> {
        let rec_pending = self
            .session
            .as_ref()
            .is_some_and(|s| s.recording.is_pending_flush());
        if let Some(session) = &mut self.session
            && session.recording.is_active()
        {
            session.recording.status = RecordingStatus::Flushing;
        }
        self.modal = Modal::Quitting {
            started_at: now,
            bus_closed: false,
            rec_pending,
            return_to_setup,
        };
        vec![Action::CloseSession]
    }

    /// Apply a freshly polled `SessionBatch` to the active session view.
    pub fn apply_batch(&mut self, batch: SessionBatch) {
        let Some(view) = &mut self.session else {
            return;
        };
        if let Some(source) = batch.source {
            view.source = source;
        }
        view.state = batch.state;
        view.bus = batch.bus;
        view.totals = batch.totals;
        if let Some(event) = batch.events.last() {
            view.last_event_error = Some(event.error.to_string());
        }

        let filter_active = view.filter.is_active();
        let prev_live_dropped = view.live_frames.dropped();
        let prev_filtered_dropped = view.filtered_frames.dropped();

        for captured in batch.frames {
            view.seq_counter = view.seq_counter.saturating_add(1);
            let ui_frame = UiFrame {
                seq: view.seq_counter,
                captured,
            };
            if filter_active && view.filter.filter.matches(&ui_frame.captured.frame) {
                view.filtered_frames.push(ui_frame.clone());
            }
            view.live_frames.push(ui_frame);
        }

        if !view.paused {
            let visible_len = view.visible_live_len();
            let evicted = if filter_active {
                view.filtered_frames
                    .dropped()
                    .saturating_sub(prev_filtered_dropped) as usize
            } else {
                view.live_frames.dropped().saturating_sub(prev_live_dropped) as usize
            };
            if visible_len == 0 {
                view.live_selected = 0;
            } else if view.follow_newest {
                view.live_selected = visible_len - 1;
            } else {
                view.live_selected = view
                    .live_selected
                    .saturating_sub(evicted)
                    .min(visible_len - 1);
            }
        }

        if let Some(ids) = &batch.ids {
            view.merge_ids(ids);
        }
    }

    /// Handle completion of an async `list_sources()` call.
    pub fn on_sources_scanned(&mut self, result: xcan_core::Result<Vec<Source>>) {
        self.setup.scanning = false;
        match result {
            Ok(sources) => {
                self.setup.scan_error = None;
                let prev = self.setup.current_source().cloned();
                self.setup.sources = sources;
                if let Some(preferred) = &self.setup.preferred_serial
                    && let Some(idx) = self.setup.sources.iter().position(|s| {
                        matches!(s, Source::Xcan(serial) if serial.eq_ignore_ascii_case(preferred))
                    })
                {
                    self.setup.selected_source = idx;
                } else if let Some(prev) = prev
                    && let Some(idx) = self.setup.sources.iter().position(|s| s == &prev)
                {
                    self.setup.selected_source = idx;
                } else if self.setup.selected_source >= self.setup.sources.len() {
                    self.setup.selected_source = 0;
                }
                self.clamp_setup_for_source();
            }
            Err(error) => {
                self.setup.scan_error = Some(error.to_string());
            }
        }
    }

    pub fn on_single_send_result(&mut self, result: xcan_core::Result<()>) {
        let Some(view) = &mut self.session else {
            return;
        };
        let frame_label = match &view.single_tx {
            SingleTxStatus::Sending { frame }
            | SingleTxStatus::Confirmed { frame }
            | SingleTxStatus::Error { frame, .. } => frame.clone(),
            SingleTxStatus::Idle => String::new(),
        };
        view.single_tx = match result {
            Ok(()) => SingleTxStatus::Confirmed { frame: frame_label },
            Err(error) => SingleTxStatus::Error {
                frame: frame_label,
                error: error.to_string(),
            },
        };
    }

    pub fn on_periodic_started(&mut self, slot: u64, result: xcan_core::Result<JobId>) {
        let Some(view) = &mut self.session else {
            return;
        };
        if let Some(entry) = view.periodic_jobs.iter_mut().find(|j| j.slot == slot) {
            match result {
                Ok(job_id) => {
                    entry.job_id = Some(job_id);
                    entry.status = JobStatus::Running;
                    entry.confirmed = 0;
                    entry.last_error = None;
                }
                Err(error) => {
                    entry.job_id = None;
                    entry.status = JobStatus::Error(error.to_string());
                    entry.last_error = Some(error.to_string());
                }
            }
        }
    }

    pub fn on_periodic_progress(&mut self, slot: u64, confirmed: u64) {
        if let Some(view) = &mut self.session
            && let Some(entry) = view.periodic_jobs.iter_mut().find(|j| j.slot == slot)
        {
            entry.confirmed = confirmed;
        }
    }

    pub fn on_periodic_finished(&mut self, slot: u64, result: xcan_core::Result<()>) {
        let Some(view) = &mut self.session else {
            return;
        };
        if let Some(entry) = view.periodic_jobs.iter_mut().find(|j| j.slot == slot) {
            entry.job_id = None;
            match result {
                Ok(()) => {
                    entry.status = JobStatus::Done;
                    entry.last_error = None;
                }
                Err(XcanError::SessionCancelled) => {
                    entry.status = JobStatus::Stopped;
                }
                Err(error) => {
                    entry.status = JobStatus::Error(error.to_string());
                    entry.last_error = Some(error.to_string());
                }
            }
        }
    }

    pub fn on_periodic_updated(
        &mut self,
        slot: u64,
        job_id: JobId,
        frame: CanFrame,
        period: Duration,
        result: xcan_core::Result<()>,
    ) {
        if let Some(view) = &mut self.session
            && let Some(entry) = view
                .periodic_jobs
                .iter_mut()
                .find(|j| j.slot == slot && j.job_id == Some(job_id))
        {
            match result {
                Ok(()) => {
                    entry.frame = frame;
                    entry.period_ms =
                        u64::try_from(period.as_millis()).expect("validated UI period fits u64");
                    entry.last_error = None;
                }
                Err(error) => entry.last_error = Some(error.to_string()),
            }
        }
    }

    pub fn on_periodic_stopped(
        &mut self,
        slot: u64,
        job_id: Option<JobId>,
        delete: bool,
        result: xcan_core::Result<()>,
    ) {
        let Some(view) = &mut self.session else {
            return;
        };
        if let Some(index) = view
            .periodic_jobs
            .iter()
            .position(|j| j.slot == slot && (j.job_id.is_none() || j.job_id == job_id))
        {
            match result {
                Ok(()) | Err(XcanError::JobNotFound) if delete => {
                    view.periodic_jobs.remove(index);
                    view.tx_selected = view
                        .tx_selected
                        .min(view.periodic_jobs.len().saturating_sub(1));
                }
                Ok(()) | Err(XcanError::JobNotFound) => {}
                Err(error) => view.periodic_jobs[index].last_error = Some(error.to_string()),
            }
        }
    }

    pub fn on_restart_result(&mut self, result: xcan_core::Result<()>) {
        let Some(view) = &mut self.session else {
            return;
        };
        view.restarting = false;
        match result {
            Ok(()) => {
                view.restart_error = None;
                view.last_event_error = None;
            }
            Err(error) => {
                view.restart_error = Some(error.to_string());
            }
        }
    }

    pub fn on_recording_started(&mut self, result: xcan_core::Result<()>) {
        if self.is_quitting() {
            return;
        }
        let Some(view) = &mut self.session else {
            return;
        };
        match result {
            Ok(()) => {
                if view.recording.status == RecordingStatus::Starting {
                    view.recording.status = RecordingStatus::Recording;
                }
            }
            Err(XcanError::Recording(io_err)) if io_err.kind() == io::ErrorKind::AlreadyExists => {
                view.recording.status = RecordingStatus::Idle;
                if let Some(path) = view.recording.path.clone() {
                    self.modal = Modal::OverwriteConfirm {
                        path,
                        format: view.recording.format,
                    };
                }
            }
            Err(error) => {
                view.recording.status = RecordingStatus::Error(error.to_string());
            }
        }
    }

    pub fn on_recording_stop_busy(&mut self, error: &XcanError) {
        if let Some(view) = &mut self.session {
            view.recording.status = RecordingStatus::Recording;
            view.recording.stop_error = Some(error.to_string());
        }
    }

    pub fn on_recording_finished(&mut self, result: xcan_core::Result<u64>) {
        if self.is_quitting()
            && let Err(error) = &result
        {
            self.last_status_notice = Some(error.to_string());
        }
        if let Some(view) = &mut self.session {
            view.recording.stop_error = None;
            view.recording.status = match result {
                Ok(written) => RecordingStatus::Stopped { written },
                Err(error) => RecordingStatus::Error(error.to_string()),
            };
        }
        if let Modal::Quitting { rec_pending, .. } = &mut self.modal {
            *rec_pending = false;
            self.finish_close();
        }
    }

    pub fn on_session_closed(&mut self, result: xcan_core::Result<()>) {
        if let Err(error) = result {
            self.last_status_notice = Some(error.to_string());
        }
        if let Modal::Quitting { bus_closed, .. } = &mut self.modal {
            *bus_closed = true;
            self.finish_close();
        }
    }

    fn finish_close(&mut self) {
        if let Modal::Quitting {
            bus_closed: true,
            rec_pending: false,
            return_to_setup,
            ..
        } = self.modal
        {
            if return_to_setup {
                self.session = None;
                self.screen = Screen::Setup;
                self.modal = Modal::None;
                self.setup.error = self.last_status_notice.take();
            } else {
                self.should_exit = true;
            }
        }
    }

    /// Periodic tick for checking bounded shutdown timeout.
    pub fn on_tick(&mut self, now: Instant) {
        if let Modal::Quitting { started_at, .. } = self.modal
            && now.duration_since(started_at) >= QUIT_TIMEOUT
        {
            self.quit_timed_out = true;
            self.should_exit = true;
        }
    }

    fn handle_setup_key(&mut self, key: KeyEvent) -> Vec<Action> {
        self.setup.error = None;
        match key.code {
            KeyCode::Char('q') => {
                self.should_exit = true;
                Vec::new()
            }
            KeyCode::Char('?') => {
                self.modal = Modal::Help;
                Vec::new()
            }
            KeyCode::Char('r') | KeyCode::F(5) => {
                if self.setup.scanning {
                    Vec::new()
                } else {
                    self.setup.scanning = true;
                    self.setup.scan_error = None;
                    vec![Action::ScanSources]
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.setup.focus = match self.setup.focus {
                    SetupFocus::Sources if !self.setup.is_socketcan() => SetupFocus::Settings,
                    _ => SetupFocus::Sources,
                };
                self.clamp_setup_for_source();
                Vec::new()
            }
            KeyCode::Up | KeyCode::Char('k') => {
                match self.setup.focus {
                    SetupFocus::Sources => {
                        if self.setup.selected_source > 0 {
                            self.setup.selected_source -= 1;
                            self.clamp_setup_for_source();
                        }
                    }
                    SetupFocus::Settings => {
                        if self.setup.setting_row > 0 {
                            self.setup.setting_row -= 1;
                        }
                    }
                }
                Vec::new()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                match self.setup.focus {
                    SetupFocus::Sources => {
                        if self.setup.selected_source + 1 < self.setup.sources.len() {
                            self.setup.selected_source += 1;
                            self.clamp_setup_for_source();
                        }
                    }
                    SetupFocus::Settings => {
                        let count = self.setup.settings_count();
                        if self.setup.setting_row + 1 < count {
                            self.setup.setting_row += 1;
                        }
                    }
                }
                Vec::new()
            }
            KeyCode::Left | KeyCode::Char('h') if self.setup.focus == SetupFocus::Settings => {
                self.adjust_setup_setting(false);
                Vec::new()
            }
            KeyCode::Right | KeyCode::Char('l' | ' ')
                if self.setup.focus == SetupFocus::Settings =>
            {
                self.adjust_setup_setting(true);
                Vec::new()
            }
            KeyCode::Enter => self.try_open_selected_source(),
            _ => Vec::new(),
        }
    }

    fn clamp_setup_for_source(&mut self) {
        if self.setup.is_socketcan() {
            self.setup.focus = SetupFocus::Sources;
            self.setup.setting_row = 0;
            return;
        }
        let max_rows = self.setup.settings_count();
        if max_rows > 0 && self.setup.setting_row >= max_rows {
            self.setup.setting_row = max_rows - 1;
        }
        // X-CAN does not support 5 Mbit/s data rate; snap to 4 Mbit/s if switching from JCAN.
        if !self.setup.is_jcan()
            && self
                .setup
                .usb
                .data_bitrate
                .is_some_and(|rate| !XCAN_DATA_BITRATE_PRESETS.contains(&Some(rate)))
        {
            self.setup.usb.data_bitrate = Some(4_000_000);
        }
    }

    fn adjust_setup_setting(&mut self, forward: bool) {
        match self.setup.setting_row {
            0 => {
                self.setup.usb.nominal_bitrate = step_preset(
                    NOMINAL_BITRATE_PRESETS,
                    self.setup.usb.nominal_bitrate,
                    forward,
                );
            }
            1 => {
                let presets = if self.setup.is_jcan() {
                    JCAN_DATA_BITRATE_PRESETS
                } else {
                    XCAN_DATA_BITRATE_PRESETS
                };
                self.setup.usb.data_bitrate =
                    step_preset(presets, self.setup.usb.data_bitrate, forward);
                if self.setup.usb.data_bitrate.is_none() {
                    self.setup.usb.data_sample_point = None;
                }
            }
            2 => {
                self.setup.usb.sample_point =
                    step_preset(SAMPLE_POINT_PRESETS, self.setup.usb.sample_point, forward);
            }
            3 => {
                if self.setup.usb.data_bitrate.is_some() {
                    self.setup.usb.data_sample_point = step_preset(
                        DATA_SAMPLE_POINT_PRESETS,
                        self.setup.usb.data_sample_point,
                        forward,
                    );
                }
            }
            4 => {
                self.setup.usb.listen_only = !self.setup.usb.listen_only;
            }
            _ => {}
        }
    }

    fn try_open_selected_source(&mut self) -> Vec<Action> {
        let Some(source) = self.setup.current_source().cloned() else {
            self.setup.error = Some(self.lang.text().no_sources_found.to_owned());
            return Vec::new();
        };
        if let Err(error) = validate_channel_config(&source, self.setup.usb) {
            self.setup.error = Some(error);
            return Vec::new();
        }
        let usb = self.setup.usb;
        let config = SessionConfig {
            source: Some(source.clone()),
            usb,
            filter: FrameFilter::default(), // Always unfiltered at session layer so recording gets all frames
            ..SessionConfig::default()
        };
        self.session = Some(LiveSessionView::new(source, usb));
        self.screen = Screen::Session;
        self.active_tab = ActiveTab::LiveFrames;
        vec![Action::OpenSession(config)]
    }

    fn handle_session_key(&mut self, key: KeyEvent, now: Instant) -> Vec<Action> {
        match key.code {
            KeyCode::Char('q') => return self.request_quit(now, false),
            KeyCode::Char('?') => {
                self.modal = Modal::Help;
                return Vec::new();
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
                return Vec::new();
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
                return Vec::new();
            }
            KeyCode::Char('1') => {
                self.active_tab = ActiveTab::LiveFrames;
                return Vec::new();
            }
            KeyCode::Char('2') => {
                self.active_tab = ActiveTab::PerId;
                return Vec::new();
            }
            KeyCode::Char('3') => {
                self.active_tab = ActiveTab::Transmit;
                return Vec::new();
            }
            KeyCode::Char('S') => return self.begin_close(now, true),
            KeyCode::Char('R') => {
                if let Some(view) = &self.session
                    && matches!(
                        view.state,
                        SessionState::Running | SessionState::BusOff | SessionState::Stopped
                    )
                    && !view.restarting
                {
                    self.modal = Modal::RestartConfirm;
                }
                return Vec::new();
            }
            KeyCode::Char('/') => {
                if let Some(view) = &self.session {
                    self.modal = Modal::Filter(FilterForm {
                        id_input: TextInput::new(view.filter.id_text.clone()),
                        mask_input: TextInput::new(view.filter.mask_text.clone()),
                        id_type: match view.filter.id_type {
                            None => FilterIdType::Any,
                            Some(false) => FilterIdType::Standard,
                            Some(true) => FilterIdType::Extended,
                        },
                        focus: 0,
                        error: None,
                    });
                }
                return Vec::new();
            }
            KeyCode::Char('w') => return self.handle_recording_hotkey(),
            KeyCode::Char('t') => {
                self.modal = Modal::Tx(TxForm::new_single());
                return Vec::new();
            }
            _ => {}
        }

        match self.active_tab {
            ActiveTab::LiveFrames => self.handle_live_tab_key(key),
            ActiveTab::PerId => self.handle_per_id_tab_key(key),
            ActiveTab::Transmit => self.handle_tx_tab_key(key),
        }
    }

    fn handle_recording_hotkey(&mut self) -> Vec<Action> {
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        if view.recording.is_active() {
            view.recording.stop_error = None;
            view.recording.status = RecordingStatus::Flushing;
            return vec![Action::StopRecording];
        }
        if matches!(view.recording.status, RecordingStatus::Flushing) {
            return Vec::new();
        }
        let form = RecordForm::new(view.recording.format, view.recording.path.as_ref());
        self.modal = Modal::Record(form);
        Vec::new()
    }

    fn handle_live_tab_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let page = self.last_table_height.max(5);
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        let len = view.visible_live_len();
        match key.code {
            KeyCode::Char(' ' | 'p') => toggle_pause(view),
            KeyCode::Char('c') => clear_views(view),
            KeyCode::Char('f' | 'G') | KeyCode::End => {
                if !view.paused {
                    view.follow_newest = true;
                }
                if len > 0 {
                    view.live_selected = len - 1;
                }
            }
            KeyCode::Char('g') | KeyCode::Home => {
                view.follow_newest = false;
                view.live_selected = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                view.follow_newest = false;
                view.live_selected = view.live_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    view.live_selected = (view.live_selected + 1).min(len - 1);
                    if !view.paused && view.live_selected + 1 == len {
                        view.follow_newest = true;
                    }
                }
            }
            KeyCode::PageUp => {
                view.follow_newest = false;
                view.live_selected = view.live_selected.saturating_sub(page);
            }
            KeyCode::PageDown if len > 0 => {
                view.live_selected = (view.live_selected + page).min(len - 1);
                if !view.paused && view.live_selected + 1 == len {
                    view.follow_newest = true;
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_per_id_tab_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let page = self.last_table_height.max(5);
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        let len = view.visible_id_rows().len();
        match key.code {
            KeyCode::Char(' ' | 'p') => toggle_pause(view),
            KeyCode::Char('c') => clear_views(view),
            KeyCode::Up | KeyCode::Char('k') => {
                view.id_selected = view.id_selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    view.id_selected = (view.id_selected + 1).min(len - 1);
                }
            }
            KeyCode::PageUp => {
                view.id_selected = view.id_selected.saturating_sub(page);
            }
            KeyCode::PageDown => {
                if len > 0 {
                    view.id_selected = (view.id_selected + page).min(len - 1);
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                view.id_selected = 0;
            }
            KeyCode::End | KeyCode::Char('G') if len > 0 => {
                view.id_selected = len - 1;
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_tx_tab_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        let len = view.periodic_jobs.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                view.tx_selected = view.tx_selected.saturating_sub(1);
                Vec::new()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    view.tx_selected = (view.tx_selected + 1).min(len - 1);
                }
                Vec::new()
            }
            KeyCode::Char('a') => {
                self.modal = Modal::Tx(TxForm::new_periodic());
                Vec::new()
            }
            KeyCode::Char('e') => {
                if let Some(entry) = view.periodic_jobs.get(view.tx_selected) {
                    self.modal = Modal::Tx(TxForm::from_periodic(entry));
                }
                Vec::new()
            }
            KeyCode::Enter => {
                // Always confirm before starting a periodic job so no single key sends frames.
                if let Some(entry) = view.periodic_jobs.get(view.tx_selected)
                    && !matches!(entry.status, JobStatus::Running)
                {
                    let slot = entry.slot;
                    self.modal = Modal::StartJobConfirm { slot };
                }
                Vec::new()
            }
            KeyCode::Char('x' | 'd') => {
                let delete = key.code == KeyCode::Char('d');
                if let Some(entry) = view.periodic_jobs.get(view.tx_selected) {
                    let slot = entry.slot;
                    if let Some(job_id) = entry.job_id {
                        return vec![Action::StopPeriodic {
                            slot,
                            job_id,
                            delete,
                        }];
                    }
                    if delete {
                        self.on_periodic_stopped(slot, None, true, Ok(()));
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) -> Vec<Action> {
        match &mut self.modal {
            Modal::None | Modal::Quitting { .. } => Vec::new(),
            Modal::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?' | 'q')
                ) {
                    self.modal = Modal::None;
                }
                Vec::new()
            }
            Modal::RestartConfirm => match key.code {
                KeyCode::Char('y' | 'Y') => {
                    self.modal = Modal::None;
                    if let Some(view) = &mut self.session {
                        view.restarting = true;
                        view.restart_error = None;
                    }
                    vec![Action::RestartBus]
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                    self.modal = Modal::None;
                    Vec::new()
                }
                _ => Vec::new(),
            },
            Modal::StartJobConfirm { slot } => {
                let slot = *slot;
                match key.code {
                    KeyCode::Char('y' | 'Y') => {
                        self.modal = Modal::None;
                        self.start_periodic_slot(slot)
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                        self.modal = Modal::None;
                        Vec::new()
                    }
                    _ => Vec::new(),
                }
            }
            Modal::OverwriteConfirm { path, format } => {
                let path = path.clone();
                let format = *format;
                match key.code {
                    KeyCode::Char('y' | 'Y') => {
                        self.modal = Modal::None;
                        self.emit_start_recording(path, format, true)
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                        self.modal = Modal::Record(RecordForm {
                            format,
                            path_input: TextInput::new(path.to_string_lossy().into_owned()),
                            focus: 1,
                            error: None,
                        });
                        Vec::new()
                    }
                    _ => Vec::new(),
                }
            }
            Modal::Filter(_) => self.handle_filter_modal_key(key),
            Modal::Tx(_) => self.handle_tx_modal_key(key),
            Modal::Record(_) => self.handle_record_modal_key(key),
        }
    }

    fn handle_filter_modal_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let Modal::Filter(form) = &mut self.modal else {
            return Vec::new();
        };
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            form.id_input.clear();
            form.mask_input.clear();
            form.id_type = FilterIdType::Any;
            form.error = None;
            return Vec::new();
        }
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
            }
            KeyCode::Tab | KeyCode::Down => {
                form.focus = (form.focus + 1) % 3;
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = (form.focus + 2) % 3;
            }
            KeyCode::Enter => {
                let lang = self.lang;
                match parse_filter_form(form, lang) {
                    Ok(active_filter) => {
                        self.modal = Modal::None;
                        if let Some(view) = &mut self.session {
                            apply_display_filter(view, active_filter);
                        }
                    }
                    Err(error) => {
                        form.error = Some(error);
                    }
                }
            }
            _ => {
                form.error = None;
                match form.focus {
                    0 => handle_text_input_key(&mut form.id_input, key),
                    1 => handle_text_input_key(&mut form.mask_input, key),
                    2 => match key.code {
                        KeyCode::Left => form.id_type = form.id_type.prev(),
                        KeyCode::Right | KeyCode::Char(' ') => form.id_type = form.id_type.next(),
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        Vec::new()
    }

    fn handle_tx_modal_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let lang = self.lang;
        let Modal::Tx(form) = &mut self.modal else {
            return Vec::new();
        };
        let count = form.field_count();
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
                return Vec::new();
            }
            KeyCode::Tab | KeyCode::Down => {
                form.focus = (form.focus + 1) % count;
                return Vec::new();
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.focus = (form.focus + count - 1) % count;
                return Vec::new();
            }
            KeyCode::Enter => {}
            _ => {
                form.error = None;
                match form.focus {
                    0 => handle_text_input_key(&mut form.id_input, key),
                    1 => {
                        if matches!(
                            key.code,
                            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
                        ) {
                            form.extended = !form.extended;
                        }
                    }
                    2 => match key.code {
                        KeyCode::Left => form.kind = form.kind.prev(),
                        KeyCode::Right | KeyCode::Char(' ') => form.kind = form.kind.next(),
                        _ => {}
                    },
                    3 => handle_text_input_key(&mut form.data_input, key),
                    4 if form.is_periodic => handle_text_input_key(&mut form.period_input, key),
                    5 if form.is_periodic => handle_text_input_key(&mut form.count_input, key),
                    _ => {}
                }
                return Vec::new();
            }
        }

        // Validate and submit on Enter.
        let parsed_frame = match parse_tx_form_frame(form, lang) {
            Ok(frame) => frame,
            Err(error) => {
                form.error = Some(error);
                return Vec::new();
            }
        };

        let is_periodic = form.is_periodic;
        let editing_slot = form.editing_slot;

        if is_periodic {
            let (period_ms, count_opt) = match parse_periodic_params(form, lang) {
                Ok(params) => params,
                Err(error) => {
                    form.error = Some(error);
                    return Vec::new();
                }
            };
            // Check FD/mode if starting or updating a running job; editing a stopped job is allowed.
            let running = editing_slot.and_then(|slot| {
                self.session.as_ref().and_then(|view| {
                    view.periodic_jobs
                        .iter()
                        .find(|job| job.slot == slot && job.job_id.is_some())
                })
            });
            if let Some(job) = running {
                if count_opt != job.count {
                    form.error = Some(lang.err_edit_running_count().to_owned());
                    return Vec::new();
                }
                if let Err(error) = check_can_transmit(self.session.as_ref(), &parsed_frame, lang) {
                    form.error = Some(error);
                    return Vec::new();
                }
            }
            self.modal = Modal::None;
            return self.commit_periodic_form(editing_slot, parsed_frame, period_ms, count_opt);
        }

        // Single send.
        if self
            .session
            .as_ref()
            .is_some_and(|view| matches!(view.single_tx, SingleTxStatus::Sending { .. }))
        {
            form.error = Some(lang.text().tx_sending.to_owned());
            return Vec::new();
        }
        if let Err(error) = check_can_transmit(self.session.as_ref(), &parsed_frame, lang) {
            form.error = Some(error);
            return Vec::new();
        }
        self.modal = Modal::None;
        if let Some(view) = &mut self.session {
            view.single_tx = SingleTxStatus::Sending {
                frame: format_frame(&parsed_frame),
            };
        }
        vec![Action::SendFrame(parsed_frame)]
    }

    fn commit_periodic_form(
        &mut self,
        editing_slot: Option<u64>,
        frame: CanFrame,
        period_ms: u64,
        count: Option<u64>,
    ) -> Vec<Action> {
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        if let Some(slot) = editing_slot {
            if let Some(entry) = view.periodic_jobs.iter_mut().find(|j| j.slot == slot) {
                if let Some(job_id) = entry.job_id {
                    return vec![Action::UpdatePeriodic {
                        slot,
                        job_id,
                        frame,
                        period: Duration::from_millis(period_ms),
                    }];
                }
                entry.frame = frame;
                entry.period_ms = period_ms;
                entry.count = count;
                entry.last_error = None;
            }
            return Vec::new();
        }
        let slot = view.next_job_slot;
        view.next_job_slot = view.next_job_slot.saturating_add(1);
        view.periodic_jobs.push(PeriodicEntry {
            slot,
            frame,
            period_ms,
            count,
            job_id: None,
            status: JobStatus::Idle,
            confirmed: 0,
            last_error: None,
        });
        view.tx_selected = view.periodic_jobs.len() - 1;
        // New periodic jobs start as Idle; user explicitly starts them with Enter + confirmation.
        Vec::new()
    }

    fn start_periodic_slot(&mut self, slot: u64) -> Vec<Action> {
        let lang = self.lang;
        let Some(view) = &mut self.session else {
            return Vec::new();
        };
        let Some(idx) = view.periodic_jobs.iter().position(|j| j.slot == slot) else {
            return Vec::new();
        };
        let frame = view.periodic_jobs[idx].frame.clone();
        if let Err(error) = check_can_transmit(Some(view), &frame, lang) {
            view.periodic_jobs[idx].status = JobStatus::Error(error.clone());
            view.periodic_jobs[idx].last_error = Some(error);
            return Vec::new();
        }
        let period = Duration::from_millis(view.periodic_jobs[idx].period_ms);
        let count = view.periodic_jobs[idx].count;
        view.periodic_jobs[idx].status = JobStatus::Running;
        view.periodic_jobs[idx].confirmed = 0;
        view.periodic_jobs[idx].last_error = None;
        vec![Action::StartPeriodic {
            slot,
            frame,
            period,
            count,
        }]
    }

    fn handle_record_modal_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let lang = self.lang;
        let Modal::Record(form) = &mut self.modal else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Esc => {
                self.modal = Modal::None;
                Vec::new()
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                form.focus = (form.focus + 1) % 2;
                Vec::new()
            }
            KeyCode::Enter => {
                let raw = form.path_input.as_str().trim();
                if raw.is_empty() {
                    form.error = Some(lang.err_empty_path().to_owned());
                    return Vec::new();
                }
                let path = Path::new(raw).to_path_buf();
                let format = form.format;
                self.modal = Modal::None;
                self.emit_start_recording(path, format, false)
            }
            _ => {
                form.error = None;
                match form.focus {
                    0 => match key.code {
                        KeyCode::Left => {
                            let old = form.format;
                            form.format = prev_format(form.format);
                            maybe_update_extension(&mut form.path_input, old, form.format);
                        }
                        KeyCode::Right | KeyCode::Char(' ') => {
                            let old = form.format;
                            form.format = next_format(form.format);
                            maybe_update_extension(&mut form.path_input, old, form.format);
                        }
                        _ => {}
                    },
                    1 => handle_text_input_key(&mut form.path_input, key),
                    _ => {}
                }
                Vec::new()
            }
        }
    }

    fn emit_start_recording(
        &mut self,
        path: std::path::PathBuf,
        format: CaptureFormat,
        overwrite: bool,
    ) -> Vec<Action> {
        if let Some(view) = &mut self.session {
            view.recording.path = Some(path.clone());
            view.recording.format = format;
            view.recording.stop_error = None;
            view.recording.status = RecordingStatus::Starting;
        }
        vec![Action::StartRecording(RecordingConfig {
            path,
            format,
            overwrite,
        })]
    }
}

fn toggle_pause(view: &mut LiveSessionView) {
    if view.paused {
        view.paused = false;
        view.paused_frames = None;
        view.paused_frame_indices.clear();
        view.paused_ids = None;
        view.paused_id_source.clear();
        view.follow_newest = true;
        let len = view.visible_live_len();
        view.live_selected = len.saturating_sub(1);
    } else {
        view.paused = true;
        view.follow_newest = false;
        view.paused_frames = Some(view.live_frames.iter().cloned().collect());
        view.paused_id_source = view.id_map.values().cloned().collect();
        view.paused_id_source
            .sort_by_key(|row| (row.id, row.extended));
        view.rebuild_pause_filter();
        let len = view.visible_live_len();
        if len == 0 {
            view.live_selected = 0;
        } else if view.live_selected >= len {
            view.live_selected = len - 1;
        }
    }
}

fn clear_views(view: &mut LiveSessionView) {
    view.live_frames.clear();
    view.filtered_frames.clear();
    if view.paused {
        view.paused_frames = Some(Vec::new());
        view.paused_frame_indices.clear();
        view.paused_ids = Some(Vec::new());
        view.paused_id_source.clear();
    }
    view.live_selected = 0;
    for (&key, row) in &view.id_map {
        view.id_clear_baselines.insert(key, row.raw_count);
    }
    view.id_map.clear();
    view.id_rows_cache.clear();
    view.id_selected = 0;
}

fn apply_display_filter(view: &mut LiveSessionView, active: ActiveFilter) {
    view.filter = active;
    view.filtered_frames = FrameRing::new(LIVE_FRAME_CAPACITY);
    if view.filter.is_active() {
        for frame in &view.live_frames {
            if view.filter.filter.matches(&frame.captured.frame) {
                view.filtered_frames.push(frame.clone());
            }
        }
    }
    view.rebuild_pause_filter();
    let len = view.visible_live_len();
    if len == 0 {
        view.live_selected = 0;
    } else if view.follow_newest && !view.paused {
        view.live_selected = len - 1;
    } else {
        view.live_selected = view.live_selected.min(len - 1);
    }
    view.rebuild_id_cache();
}

fn handle_text_input_key(input: &mut TextInput, key: KeyEvent) {
    match key.code {
        KeyCode::Char(ch)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            input.insert_char(ch);
        }
        KeyCode::Backspace => input.backspace(),
        KeyCode::Delete => input.delete(),
        KeyCode::Left => input.move_left(),
        KeyCode::Right => input.move_right(),
        KeyCode::Home => input.move_home(),
        KeyCode::End => input.move_end(),
        _ => {}
    }
}

fn step_preset<T: Copy + PartialEq>(presets: &[T], current: T, forward: bool) -> T {
    if presets.is_empty() {
        return current;
    }
    let pos = presets.iter().position(|&item| item == current);
    match pos {
        Some(idx) if forward => presets[(idx + 1) % presets.len()],
        Some(idx) => presets[(idx + presets.len() - 1) % presets.len()],
        None => presets[0],
    }
}

const fn next_format(format: CaptureFormat) -> CaptureFormat {
    match format {
        CaptureFormat::Csv => CaptureFormat::Jsonl,
        CaptureFormat::Jsonl => CaptureFormat::Candump,
        CaptureFormat::Candump => CaptureFormat::Csv,
    }
}

const fn prev_format(format: CaptureFormat) -> CaptureFormat {
    match format {
        CaptureFormat::Csv => CaptureFormat::Candump,
        CaptureFormat::Jsonl => CaptureFormat::Csv,
        CaptureFormat::Candump => CaptureFormat::Jsonl,
    }
}

fn maybe_update_extension(input: &mut TextInput, old: CaptureFormat, new: CaptureFormat) {
    let old_default = default_recording_path(old);
    if input.as_str() == old_default {
        input.set(default_recording_path(new));
    }
}

/// Validate channel timing settings before opening a USB source.
pub fn validate_channel_config(source: &Source, usb: UsbChannel) -> Result<(), String> {
    let xcan = match source {
        Source::SocketCan(_) => return Ok(()),
        Source::Xcan(_) => true,
        Source::Jcan(_) => false,
    };
    let modes = CanModeFlags {
        fd: usb.data_bitrate.is_some(),
        listen_only: usb.listen_only,
        hw_timestamp: xcan,
        berr_reporting: true,
        ..CanModeFlags::default()
    };
    let mut config = if xcan {
        gs_usb::xcan_channel_config(
            usb.nominal_bitrate,
            usb.data_bitrate,
            usb.sample_point,
            modes,
        )
        .map_err(|e| e.to_string())?
    } else {
        jcan::channel_config(
            usb.nominal_bitrate,
            usb.data_bitrate,
            usb.sample_point,
            modes,
        )
        .map_err(|e| e.to_string())?
    };
    if let Some(sample) = usb.data_sample_point {
        let bitrate = usb
            .data_bitrate
            .ok_or_else(|| "data sample point requires CAN FD".to_owned())?;
        let (clock, limits) = if xcan {
            (gs_usb::XCAN_FDCAN_CLOCK_HZ, &gs_usb::XCAN_DATA_LIMITS)
        } else {
            (jcan::CLOCK_HZ, &jcan::DATA_LIMITS)
        };
        config.data = Some(
            gs_usb::calculate_bit_timing(clock, bitrate, sample, limits)
                .map_err(|e| e.to_string())?,
        );
        if xcan {
            gs_usb::validate_fdcan_config(&config).map_err(|e| e.to_string())?;
        } else {
            jcan::validate_config(&config).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Parse and validate the display filter form.
pub fn parse_filter_form(form: &FilterForm, lang: Lang) -> Result<ActiveFilter, String> {
    let id_text = form.id_input.as_str().trim();
    let mask_text = form.mask_input.as_str().trim();
    let id_type = form.id_type.extended_flag();

    let id_mask = if id_text.is_empty() {
        if !mask_text.is_empty() {
            return Err(lang.err_invalid_filter_id().to_owned());
        }
        None
    } else {
        let max_id = if id_type == Some(false) {
            0x7ff
        } else {
            0x1fff_ffff
        };
        let id = parse_hex_u32(id_text, max_id)
            .ok_or_else(|| lang.err_invalid_filter_id().to_owned())?;
        let mask = if mask_text.is_empty() {
            if id_type == Some(false) {
                0x7ff
            } else {
                0x1fff_ffff
            }
        } else {
            parse_hex_u32(mask_text, 0x1fff_ffff)
                .ok_or_else(|| lang.err_invalid_filter_mask().to_owned())?
        };
        Some((id, mask))
    };

    Ok(ActiveFilter {
        filter: FrameFilter {
            id_mask,
            extended: id_type,
            ..FrameFilter::default()
        },
        id_text: id_text.to_owned(),
        mask_text: mask_text.to_owned(),
        id_type,
    })
}

/// Parse and validate a transmit frame from [`TxForm`].
pub fn parse_tx_form_frame(form: &TxForm, lang: Lang) -> Result<CanFrame, String> {
    let max_id = if form.extended { 0x1fff_ffff } else { 0x7ff };
    let id = parse_hex_u32(form.id_input.as_str().trim(), max_id)
        .ok_or_else(|| lang.err_invalid_id(form.extended).to_owned())?;
    let fd = form.kind.is_fd();
    let brs = form.kind.is_brs();
    let rtr = form.kind.is_rtr();

    let data = if rtr {
        let trimmed = form.data_input.as_str().trim();
        let dlc = if trimmed.is_empty() {
            0usize
        } else {
            trimmed
                .parse::<usize>()
                .ok()
                .filter(|&n| n <= 8)
                .ok_or_else(|| lang.err_invalid_rtr_dlc().to_owned())?
        };
        vec![0u8; dlc]
    } else {
        let bytes = parse_hex_bytes(form.data_input.as_str())
            .ok_or_else(|| lang.err_invalid_hex_payload(fd).to_owned())?;
        if gs_usb::len_to_dlc(bytes.len(), fd).is_err() {
            return Err(lang.err_invalid_hex_payload(fd).to_owned());
        }
        bytes
    };

    Ok(CanFrame {
        id,
        extended: form.extended,
        rtr,
        error: false,
        fd,
        brs,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: None,
        data,
    })
}

/// Parse and validate periodic job timing & count from [`TxForm`].
pub fn parse_periodic_params(form: &TxForm, lang: Lang) -> Result<(u64, Option<u64>), String> {
    let period_ms = form
        .period_input
        .as_str()
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|&ms| ms > 0 && u32::try_from(ms / 1000).is_ok())
        .ok_or_else(|| lang.err_invalid_period().to_owned())?;

    let count_str = form.count_input.as_str().trim();
    let count = if count_str.is_empty() {
        None
    } else {
        Some(
            count_str
                .parse::<u64>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| lang.err_invalid_count().to_owned())?,
        )
    };
    Ok((period_ms, count))
}

fn check_can_transmit(
    session: Option<&LiveSessionView>,
    frame: &CanFrame,
    lang: Lang,
) -> Result<(), String> {
    let Some(view) = session else {
        return Err(lang.err_channel_not_running().to_owned());
    };
    if view.is_listen_only() {
        return Err(lang.err_listen_only_tx().to_owned());
    }
    if view.state != SessionState::Running {
        return Err(lang.err_channel_not_running().to_owned());
    }
    if frame.fd && !view.is_fd_enabled() {
        return Err(lang.err_fd_not_enabled().to_owned());
    }
    Ok(())
}

fn parse_hex_u32(input: &str, max: u32) -> Option<u32> {
    if input.is_empty() {
        return None;
    }
    let digits = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
        .unwrap_or(input);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().filter(|&v| v <= max)
}

fn parse_hex_bytes(input: &str) -> Option<Vec<u8>> {
    let cleaned: String = input
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '.' && *ch != '_')
        .collect();
    if !cleaned.len().is_multiple_of(2) {
        return None;
    }
    let (pairs, _) = cleaned.as_bytes().as_chunks::<2>();
    let mut out = Vec::with_capacity(pairs.len());
    for &[hi, lo] in pairs {
        let hi = hex_val(hi)?;
        let lo = hex_val(lo)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
