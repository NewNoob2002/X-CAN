//! Non-blocking adapter between the desktop model and the core session worker.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use xcan_core::session::{
    PeriodicJob, Recording, RecordingConfig, Session, SessionConfig, Ticket, list_sources,
};
use xcan_core::{Result as CoreResult, XcanError};

use crate::model::{
    ActiveView, DisplayView, GuiState, InputError, LiveState, RecordingStatus, RestartStatus,
    ScanStatus, SessionState, Source,
};
use crate::tx::{JobSlot, JobStatus, PeriodicDraft, SingleTxStatus};

pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

type UiResult<T = ()> = Result<T, InputError>;

#[derive(Default)]
pub struct SessionBridge {
    scan: Option<Receiver<CoreResult<Vec<Source>>>>,
    session: Option<Session>,
    single: Option<Ticket<()>>,
    periodic: BTreeMap<JobSlot, RunningJob>,
    restart: Option<Ticket<()>>,
    recording: Option<PendingRecording>,
    close_started: Option<Instant>,
}

struct RunningJob {
    job: PeriodicJob,
    edit: Option<JobEdit>,
}

enum JobEdit {
    Update(Ticket<()>, PeriodicDraft),
    Stop(Ticket<()>, bool),
}

struct PendingRecording {
    config: Option<RecordingConfig>,
    handle: Recording,
    stop: Option<Ticket<()>>,
    start_failed: bool,
}

impl SessionBridge {
    pub const fn has_session(&self) -> bool {
        self.session.is_some() || self.close_started.is_some()
    }

    pub fn scan_sources(&mut self, state: &mut GuiState) -> UiResult {
        self.scan_with(state, list_sources)
    }

    fn scan_with(
        &mut self,
        state: &mut GuiState,
        scan: impl FnOnce() -> CoreResult<Vec<Source>> + Send + 'static,
    ) -> UiResult {
        if self.scan.is_some() {
            return Err(InputError::Busy);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("xcan-gui-scan".into())
            .spawn(move || {
                let _ = sender.send(scan());
            })
            .map_err(XcanError::from)?;
        self.scan = Some(receiver);
        state.setup.scan = ScanStatus::Scanning;
        Ok(())
    }

    pub fn open(&mut self, state: &mut GuiState) -> UiResult {
        let config = state.setup.session_config()?;
        self.open_config(state, config)
    }

    fn open_config(&mut self, state: &mut GuiState, config: SessionConfig) -> UiResult {
        if self.has_session() {
            return Err(InputError::Busy);
        }
        let source = config.source.clone().ok_or(InputError::NoSource)?;
        let usb = config.usb;
        self.session = Some(Session::open(config)?);
        let mut live = LiveState::opening(source, usb);
        live.display.view = if state.active_view == ActiveView::PerId {
            DisplayView::PerId
        } else {
            DisplayView::Live
        };
        state.live = Some(live);
        state.shutdown_timed_out = false;
        Ok(())
    }

    pub fn send(&mut self, live: &mut LiveState) -> UiResult {
        if self.single.is_some() {
            return Err(InputError::Busy);
        }
        let frame = live.tx.single_draft.validate()?;
        live.check_transmit(&frame)?;
        self.single = Some(self.session()?.send(frame)?);
        live.tx.single = SingleTxStatus::Pending;
        Ok(())
    }

    /// Start only the job identified in the displayed confirmation.
    pub fn confirm_start(&mut self, live: &mut LiveState, slot: JobSlot) -> UiResult {
        if live.tx.start_confirmation() != Some(slot) {
            return Err(InputError::StartConfirmation);
        }
        let entry = live.tx.job_mut(slot).ok_or(InputError::JobMissing)?;
        let draft = entry.draft.clone();
        let frame = draft.validate()?;
        live.check_transmit(&frame)?;
        let session = self.session.as_mut().ok_or(InputError::NoSession)?;
        let job = session.start_periodic(frame, draft.period(), draft.count)?;
        self.periodic.insert(slot, RunningJob { job, edit: None });
        if let Some(entry) = live.tx.job_mut(slot) {
            entry.confirmed = 0;
            entry.status = JobStatus::Running;
        }
        live.tx.cancel_start();
        Ok(())
    }

    /// Running jobs can change frame and period while retaining their remaining count.
    pub fn edit_job(
        &mut self,
        live: &mut LiveState,
        slot: JobSlot,
        draft: PeriodicDraft,
    ) -> UiResult {
        let frame = draft.validate()?;
        let entry = live.tx.job(slot).ok_or(InputError::JobMissing)?;
        if let Some(running) = self.periodic.get_mut(&slot) {
            if running.edit.is_some() {
                return Err(InputError::Busy);
            }
            if entry.draft.count != draft.count {
                return Err(InputError::CountWhileRunning);
            }
            live.check_transmit(&frame)?;
            let session = self.session.as_ref().ok_or(InputError::NoSession)?;
            let ticket = session.update_periodic(running.job.id, frame, draft.period())?;
            running.edit = Some(JobEdit::Update(ticket, draft));
            if let Some(entry) = live.tx.job_mut(slot) {
                entry.status = JobStatus::Updating;
            }
        } else if let Some(entry) = live.tx.job_mut(slot) {
            entry.draft = draft;
        }
        live.tx.invalidate_confirmation(slot);
        Ok(())
    }

    /// Stop an active job. When `delete` is set, remove it once the stop is acknowledged.
    pub fn stop_job(&mut self, live: &mut LiveState, slot: JobSlot, delete: bool) -> UiResult {
        let entry = live.tx.job_mut(slot).ok_or(InputError::JobMissing)?;
        if let Some(running) = self.periodic.get_mut(&slot) {
            if running.edit.is_some() {
                return Err(InputError::Busy);
            }
            let session = self.session.as_ref().ok_or(InputError::NoSession)?;
            let ticket = session.stop_periodic(running.job.id)?;
            running.edit = Some(JobEdit::Stop(ticket, delete));
            entry.status = JobStatus::Stopping;
        } else if delete {
            live.tx.remove_job(slot);
        }
        Ok(())
    }

    /// Explicit Bus-Off/stopped recovery. Restart always cancels core transmissions.
    pub fn restart(&mut self, live: &mut LiveState) -> UiResult {
        if self.restart.is_some() || live.closing {
            return Err(InputError::Busy);
        }
        if !matches!(live.state, SessionState::BusOff | SessionState::Stopped) {
            return Err(InputError::RestartUnavailable);
        }
        self.restart = Some(self.session()?.restart()?);
        self.clear_running(live);
        live.restart = RestartStatus::Pending;
        Ok(())
    }

    pub fn start_recording(&mut self, live: &mut LiveState) -> UiResult {
        self.submit_recording(live, false)
    }

    pub fn confirm_overwrite(&mut self, live: &mut LiveState) -> UiResult {
        self.submit_recording(live, true)
    }

    fn submit_recording(&mut self, live: &mut LiveState, overwrite: bool) -> UiResult {
        let config = live.recording.config(overwrite)?;
        if self.recording.is_some() {
            return Err(InputError::Busy);
        }
        if live.closing
            || !matches!(
                live.state,
                SessionState::Running | SessionState::BusOff | SessionState::Stopped
            )
        {
            return Err(InputError::NotRunning);
        }
        let handle = self.session()?.start_recording(config.clone())?;
        self.recording = Some(PendingRecording {
            config: Some(config),
            handle,
            stop: None,
            start_failed: false,
        });
        live.recording.flushed_frames = None;
        live.recording.status = RecordingStatus::Starting;
        Ok(())
    }

    pub fn stop_recording(&mut self, live: &mut LiveState) -> UiResult {
        if !matches!(live.recording.status, RecordingStatus::Active) {
            return Err(InputError::Busy);
        }
        let ticket = self.session()?.stop_recording()?;
        let pending = self.recording.as_mut().ok_or(InputError::Busy)?;
        pending.stop = Some(ticket);
        live.recording.status = RecordingStatus::Flushing;
        Ok(())
    }

    pub fn request_close(&mut self, state: &mut GuiState) {
        if self.close_started.is_none()
            && let Some(session) = &self.session
        {
            self.close_started = Some(Instant::now());
            session.request_close();
            if let Some(live) = &mut state.live {
                live.closing = true;
                live.tx.cancel_start();
                live.recording.cancel_overwrite();
                if self.recording.is_some()
                    && matches!(
                        live.recording.status,
                        RecordingStatus::Starting | RecordingStatus::Active
                    )
                {
                    live.recording.status = RecordingStatus::Flushing;
                }
            }
        }
    }

    /// Drain available work and return whether the UI should redraw. Call from a UI timer.
    pub fn poll(&mut self, state: &mut GuiState) -> bool {
        self.poll_at(state, Instant::now())
    }

    fn poll_at(&mut self, state: &mut GuiState, now: Instant) -> bool {
        let mut changed = self.poll_scan(state);
        let Some(live) = &mut state.live else {
            return changed;
        };
        if let Some(batch) = self
            .session
            .as_ref()
            .and_then(|session| session.poll(live.display.view == DisplayView::PerId))
        {
            changed |= live.apply_batch(batch);
        }
        if let Some(result) = poll_ticket(&mut self.single) {
            live.tx.single = match result {
                Ok(()) => SingleTxStatus::Confirmed,
                Err(error) => SingleTxStatus::Error(error),
            };
            changed = true;
        }
        if let Some(result) = poll_ticket(&mut self.restart) {
            live.restart = match result {
                Ok(()) => RestartStatus::Restarted,
                Err(error) => RestartStatus::Error(error),
            };
            changed = true;
        }
        changed |= self.poll_jobs(live);
        changed |= self.poll_recording(live);

        if let Some(started) = self.close_started {
            if let Some(result) = self.session.as_mut().and_then(Session::try_close) {
                if let Some(session) = self.session.take()
                    && let Some(batch) = session.poll(live.display.view == DisplayView::PerId)
                {
                    live.apply_batch(batch);
                }
                if let Err(error) = result {
                    state.last_error = Some(error.into());
                }
                changed = true;
            }
            let timed_out = now.saturating_duration_since(started) >= SHUTDOWN_TIMEOUT
                && (self.session.is_some() || self.recording.is_some());
            if timed_out {
                self.detach_session();
                if self.recording.take().is_some() {
                    live.recording.status = RecordingStatus::Error(XcanError::SessionCancelled);
                }
                state.shutdown_timed_out = true;
            }
            if self.session.is_none() && self.recording.is_none() {
                self.close_started = None;
                self.clear_running(live);
                self.single = None;
                self.restart = None;
                if matches!(live.tx.single, SingleTxStatus::Pending) {
                    live.tx.single = SingleTxStatus::Error(XcanError::SessionCancelled);
                }
                if matches!(live.restart, RestartStatus::Pending) {
                    live.restart = RestartStatus::Error(XcanError::SessionCancelled);
                }
                live.state = SessionState::Closed;
                live.closing = false;
                changed = true;
            }
        }
        changed
    }

    fn session(&self) -> UiResult<&Session> {
        self.session.as_ref().ok_or(InputError::NoSession)
    }

    fn poll_scan(&mut self, state: &mut GuiState) -> bool {
        let Some(receiver) = &self.scan else {
            return false;
        };
        match receiver.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(Ok(sources)) => state.setup.set_sources(sources),
            Ok(Err(error)) => state.setup.scan = ScanStatus::Error(error),
            Err(TryRecvError::Disconnected) => {
                state.setup.scan = ScanStatus::Error(XcanError::SessionCancelled);
            }
        }
        self.scan = None;
        true
    }

    fn poll_jobs(&mut self, live: &mut LiveState) -> bool {
        let mut changed = false;
        self.periodic.retain(|&slot, running| {
            let Some(entry) = live.tx.job_mut(slot) else {
                return false;
            };
            let confirmed = running.job.confirmed();
            changed |= entry.confirmed != confirmed;
            entry.confirmed = confirmed;
            match &mut running.edit {
                Some(JobEdit::Update(ticket, draft)) => {
                    let Some(result) = ticket.poll() else {
                        return true;
                    };
                    entry.status = match result {
                        Ok(()) => {
                            entry.draft = std::mem::take(draft);
                            JobStatus::Running
                        }
                        Err(error) => JobStatus::Error(error),
                    };
                    running.edit = None;
                    changed = true;
                }
                Some(JobEdit::Stop(ticket, delete)) => {
                    let Some(result) = ticket.poll() else {
                        return true;
                    };
                    changed = true;
                    if result.is_ok() || (*delete && matches!(result, Err(XcanError::JobNotFound)))
                    {
                        if *delete {
                            live.tx.remove_job(slot);
                        } else {
                            entry.status = JobStatus::Stopped;
                        }
                        return false;
                    }
                    if let Err(error) = result {
                        entry.status = JobStatus::Error(error);
                    }
                    running.edit = None;
                }
                None => {}
            }
            if let Some(result) = running.job.finished.poll() {
                entry.confirmed = running.job.confirmed();
                entry.status = match result {
                    Ok(()) => JobStatus::Completed,
                    Err(XcanError::SessionCancelled) => JobStatus::Stopped,
                    Err(error) => JobStatus::Error(error),
                };
                changed = true;
                false
            } else {
                true
            }
        });
        changed
    }

    fn poll_recording(&mut self, live: &mut LiveState) -> bool {
        let Some(pending) = &mut self.recording else {
            return false;
        };
        let mut changed = false;
        if let Some(result) = pending.handle.started.poll()
            && let Some(config) = pending.config.take()
        {
            pending.start_failed = result.is_err();
            live.recording.apply_started(config, result);
            if live.closing && !pending.start_failed {
                live.recording.status = RecordingStatus::Flushing;
            }
            changed = true;
        }
        if let Some(Err(error)) = poll_ticket(&mut pending.stop) {
            live.recording.status = RecordingStatus::Error(error);
            changed = true;
        }
        if let Some(result) = pending.handle.finished.poll() {
            if !pending.start_failed {
                live.recording.apply_finished(result);
            }
            self.recording = None;
            changed = true;
        }
        changed
    }

    fn clear_running(&mut self, live: &mut LiveState) {
        for (slot, running) in std::mem::take(&mut self.periodic) {
            if let Some(entry) = live.tx.job_mut(slot) {
                entry.confirmed = running.job.confirmed();
            }
        }
        live.tx.clear_running();
    }

    fn detach_session(&mut self) {
        if let Some(session) = self.session.take() {
            session.close_detached();
        }
    }
}

impl Drop for SessionBridge {
    fn drop(&mut self) {
        self.detach_session();
    }
}

fn poll_ticket<T>(ticket: &mut Option<Ticket<T>>) -> Option<CoreResult<T>> {
    let result = ticket.as_mut()?.poll()?;
    *ticket = None;
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;
    use crate::model::UsbChannel;
    use crate::tx::TxDraft;

    fn until(bridge: &mut SessionBridge, state: &mut GuiState, done: impl Fn(&GuiState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !done(state) {
            bridge.poll(state);
            assert!(
                Instant::now() < deadline,
                "operation did not settle: {state:?}"
            );
            thread::yield_now();
        }
    }

    #[test]
    fn scan_poll_never_waits_for_the_worker_and_recovers_after_failure() {
        let mut bridge = SessionBridge::default();
        let mut state = GuiState::new(Lang::En, Some("target".into()));
        let (release, blocked) = mpsc::channel();
        bridge
            .scan_with(&mut state, move || {
                blocked.recv().unwrap();
                Ok(vec![
                    Source::Xcan("other".into()),
                    Source::Jcan("TARGET".into()),
                ])
            })
            .unwrap();
        assert!(matches!(state.setup.scan, ScanStatus::Scanning));
        assert!(!bridge.poll(&mut state));
        assert!(matches!(
            bridge.scan_with(&mut state, || Ok(Vec::new())),
            Err(InputError::Busy)
        ));
        release.send(()).unwrap();
        until(&mut bridge, &mut state, |state| {
            matches!(state.setup.scan, ScanStatus::Ready)
        });
        assert_eq!(state.setup.selected, Some(Source::Jcan("TARGET".into())));
        bridge
            .scan_with(&mut state, || Err(XcanError::SessionBusy))
            .unwrap();
        until(&mut bridge, &mut state, |state| {
            matches!(state.setup.scan, ScanStatus::Error(_))
        });
        assert_eq!(state.setup.sources.len(), 2);
    }

    #[test]
    fn observes_real_worker_open_failure_and_reaps_it_without_hardware() {
        let mut bridge = SessionBridge::default();
        let mut state = GuiState::new(Lang::En, None);
        // Core rejects zero bitrate while calculating timing, before opening USB.
        let config = SessionConfig {
            source: Some(Source::Xcan("never-opened".into())),
            usb: UsbChannel {
                nominal_bitrate: 0,
                ..UsbChannel::default()
            },
            ..SessionConfig::default()
        };
        bridge.open_config(&mut state, config.clone()).unwrap();
        assert!(matches!(
            bridge.open_config(&mut state, config),
            Err(InputError::Busy)
        ));
        until(&mut bridge, &mut state, |state| {
            state.live.as_ref().unwrap().state == SessionState::Failed
        });
        assert!(state.live.as_ref().unwrap().last_event.is_some());
        bridge.request_close(&mut state);
        let started = bridge.close_started;
        bridge.request_close(&mut state);
        assert_eq!(bridge.close_started, started);
        until(&mut bridge, &mut state, |state| {
            state.live.as_ref().unwrap().state == SessionState::Closed
        });
        assert!(!bridge.has_session());
        assert!(!state.shutdown_timed_out);
    }

    #[test]
    fn restart_cleanup_drops_active_states_and_confirmation_but_keeps_drafts_and_counts() {
        let mut bridge = SessionBridge::default();
        let mut live = LiveState::opening(Source::Xcan("serial".into()), UsbChannel::default());
        let draft = PeriodicDraft {
            frame: TxDraft {
                id: "123".into(),
                ..TxDraft::default()
            },
            ..PeriodicDraft::default()
        };
        let running = live.tx.add_job(draft.clone()).unwrap();
        let awaiting_confirmation = live.tx.add_job(draft.clone()).unwrap();
        let completed = live.tx.add_job(draft.clone()).unwrap();
        live.tx.request_start(awaiting_confirmation).unwrap();
        let entry = live.tx.job_mut(running).unwrap();
        entry.status = JobStatus::Updating;
        entry.confirmed = 42;
        live.tx.job_mut(completed).unwrap().status = JobStatus::Completed;
        live.state = SessionState::Running;
        assert!(matches!(
            bridge.restart(&mut live),
            Err(InputError::RestartUnavailable)
        ));
        live.state = SessionState::BusOff;
        assert!(matches!(
            bridge.restart(&mut live),
            Err(InputError::NoSession)
        ));
        assert!(matches!(
            live.tx.job(running).unwrap().status,
            JobStatus::Updating
        ));
        bridge.clear_running(&mut live);
        let entry = live.tx.job(running).unwrap();
        assert!(matches!(entry.status, JobStatus::Stopped));
        assert_eq!(entry.confirmed, 42);
        assert_eq!(entry.draft, draft);
        assert_eq!(live.tx.start_confirmation(), None);
        assert!(matches!(
            live.tx.job(completed).unwrap().status,
            JobStatus::Completed
        ));
    }
}
