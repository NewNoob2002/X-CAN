//! Background CAN capture, controller telemetry and confirmed transmission for CLI and UI clients.
//!
//! [`Session::open`] returns before opening the adapter. Drive [`Session::poll`] from the UI
//! refresh loop, and poll tickets for operation results. Call [`Session::request_close`] and
//! poll [`Session::try_close`] from the UI, or use [`Session::close`] on a shutdown thread.
//!
//! ```no_run
//! use xcan_core::session::{Session, SessionConfig};
//!
//! let session = Session::open(SessionConfig::default())?;
//! // On each UI tick:
//! if let Some(batch) = session.poll(true) {
//!     println!("{:?}: {} RX", batch.state, batch.totals.rx);
//! }
//! // On a shutdown thread:
//! session.close()?;
//! # Ok::<(), xcan_core::XcanError>(())
//! ```

mod recorder;
mod source;
mod worker;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::capture::{CaptureFormat, CapturedFrame, validate_tx_frame};
use crate::stream::{FrameFilter, FrameRing, IdStats, StreamStats};
use crate::{BusStatus, CanFrame, Result, XcanError};

pub use source::{Source, UsbChannel, list_sources};

const COMMAND_CAPACITY: usize = 64;
const EVENT_CAPACITY: usize = 64;

/// Session input and queue sizes. Totals and per-ID statistics include all observed frames.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// `None` selects the only device. For an X-CAN exposed both ways, this prefers USB.
    pub source: Option<Source>,
    pub usb: UsbChannel,
    /// Frames matching this filter are delivered and recorded.
    pub filter: FrameFilter,
    pub frame_capacity: usize,
    pub id_capacity: usize,
    pub recording_capacity: usize,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            source: None,
            usb: UsbChannel::default(),
            filter: FrameFilter::default(),
            frame_capacity: 8_192,
            id_capacity: 4_096,
            recording_capacity: 8_192,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Opening,
    Running,
    BusOff,
    /// The channel is down, but restart can still be requested.
    Stopped,
    Disconnected,
    Failed,
    Closed,
}

impl SessionState {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Disconnected | Self::Failed | Self::Closed)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub rx: u64,
    /// Observed transmit confirmations, including any that arrive after a request times out.
    pub tx: u64,
    pub error_frames: u64,
    pub io_errors: u64,
    pub tx_failures: u64,
    /// Scheduled periodic slots skipped because the session could not submit on time.
    pub tx_missed_periods: u64,
    /// Device overflow indications. An indication can represent multiple lost frames.
    pub device_overflows: u64,
    /// Frames known to have been lost in backend receive queues.
    pub backend_drops: u64,
    pub frame_drops: u64,
    pub recording_drops: u64,
    pub event_drops: u64,
    pub untracked_ids_frames: u64,
    pub jcan_tx_dropped: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Open,
    Receive,
    ReadStatus,
    Send,
    Stop,
}

#[derive(Debug)]
pub struct SessionEvent {
    pub operation: Operation,
    pub error: XcanError,
}

/// Frames and events since the last poll, with counters and controller state from the same cut.
#[derive(Debug)]
pub struct SessionBatch {
    pub source: Option<Source>,
    pub state: SessionState,
    pub bus: BusStatus,
    pub totals: Totals,
    pub frames: Vec<CapturedFrame>,
    pub events: Vec<SessionEvent>,
    pub ids: Option<HashMap<(u32, bool), IdStats>>,
}

/// A single result. A result is consumed by the first successful poll or wait.
pub struct Ticket<T>(Option<Receiver<Result<T>>>);

type Reply<T> = SyncSender<Result<T>>;

fn ticket<T>() -> (Reply<T>, Ticket<T>) {
    let (reply, receiver) = mpsc::sync_channel(1);
    (reply, Ticket(Some(receiver)))
}

impl<T> Ticket<T> {
    pub fn poll(&mut self) -> Option<Result<T>> {
        let result = match self.0.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(XcanError::SessionCancelled),
        };
        self.0 = None;
        Some(result)
    }

    /// Wait off the UI thread.
    pub fn wait(mut self) -> Result<T> {
        self.0
            .take()
            .and_then(|receiver| receiver.recv().ok())
            .unwrap_or(Err(XcanError::SessionCancelled))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobId(u64);

pub struct PeriodicJob {
    pub id: JobId,
    /// Resolves when the requested count is confirmed, the job fails, or it is cancelled.
    pub finished: Ticket<()>,
    confirmed: Arc<AtomicU64>,
}

impl PeriodicJob {
    pub fn confirmed(&self) -> u64 {
        self.confirmed.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone)]
pub struct RecordingConfig {
    pub path: PathBuf,
    pub format: CaptureFormat,
    pub overwrite: bool,
}

pub struct Recording {
    /// Resolves once the file and any format header are ready.
    pub started: Ticket<()>,
    /// Number of frames flushed on stop. Disk errors are returned here and, if opening fails,
    /// also via `started`. Wait after closing when exiting a process with an active recording.
    pub finished: Ticket<u64>,
}

/// The UI-facing handle. Only the worker owns the bus.
pub struct Session {
    commands: SyncSender<worker::Command>,
    closing: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    worker: Option<JoinHandle<Result<()>>>,
    next_job: u64,
}

impl Session {
    /// Start opening the configured source on a worker thread. Open failures appear in `poll`.
    pub fn open(config: SessionConfig) -> Result<Self> {
        let source = config.source.clone();
        let usb = config.usb;
        Self::spawn(config, move || {
            let source = source::select_source(source)?;
            let bus = usb.open(&source)?;
            Ok((Some(source), bus))
        })
    }

    fn spawn(
        config: SessionConfig,
        open: impl FnOnce() -> Result<(Option<Source>, Box<dyn crate::CanBus>)> + Send + 'static,
    ) -> Result<Self> {
        let (commands, receiver) = mpsc::sync_channel(COMMAND_CAPACITY);
        let closing = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::new(&config)));
        let worker =
            worker::Worker::new(config, receiver, Arc::clone(&closing), Arc::clone(&shared));
        let worker = thread::Builder::new()
            .name("xcan-session".into())
            .spawn(move || worker.run(open))?;
        Ok(Self {
            commands,
            closing,
            shared,
            worker: Some(worker),
            next_job: 0,
        })
    }

    /// Drain a batch without blocking. `None` means the worker currently holds the snapshot.
    /// Request the ID table when the view needs it; the table is copied only on request.
    pub fn poll(&self, include_ids: bool) -> Option<SessionBatch> {
        let mut shared = self.shared.try_lock().ok()?;
        Some(shared.take_batch(include_ids))
    }

    /// Submit one frame. The ticket succeeds only for a confirmed transmit echo.
    pub fn send(&self, frame: CanFrame) -> Result<Ticket<()>> {
        validate_tx_frame(&frame)?;
        self.submit(|reply| worker::Command::Send(frame, reply))
    }

    /// Schedule a job immediately, then at most once per period. Missed deadlines are skipped.
    /// `None` repeats until stopped and can resume after a reported JCAN loss drains.
    /// A finite job stops on an ambiguous loss so it cannot exceed its requested count.
    pub fn start_periodic(
        &mut self,
        frame: CanFrame,
        period: Duration,
        count: Option<u64>,
    ) -> Result<PeriodicJob> {
        validate_tx_frame(&frame)?;
        worker::validate_period(period)?;
        if count == Some(0) {
            return Err(XcanError::InvalidArgument(
                "periodic count must be positive".into(),
            ));
        }
        let id = JobId(self.next_job);
        self.next_job = self.next_job.checked_add(1).ok_or(XcanError::SessionBusy)?;
        let confirmed = Arc::new(AtomicU64::new(0));
        let finished = self.submit(|reply| worker::Command::StartJob {
            id,
            frame,
            period,
            count,
            confirmed: Arc::clone(&confirmed),
            reply,
        })?;
        Ok(PeriodicJob {
            id,
            finished,
            confirmed,
        })
    }

    /// Replace the frame and period for future attempts, keeping the remaining count.
    pub fn update_periodic(
        &self,
        id: JobId,
        frame: CanFrame,
        period: Duration,
    ) -> Result<Ticket<()>> {
        validate_tx_frame(&frame)?;
        worker::validate_period(period)?;
        self.submit(|reply| worker::Command::UpdateJob(id, frame, period, reply))
    }

    /// Cancel future attempts. An already submitted frame may still appear on the bus.
    pub fn stop_periodic(&self, id: JobId) -> Result<Ticket<()>> {
        self.submit(|reply| worker::Command::StopJob(id, reply))
    }

    /// Restart the channel, discarding pending transmissions. `SocketCAN` restart needs the
    /// system's network administration permission and affects the interface system-wide.
    pub fn restart(&self) -> Result<Ticket<()>> {
        self.submit(worker::Command::Restart)
    }

    pub fn start_recording(&self, config: RecordingConfig) -> Result<Recording> {
        let (finished_reply, finished) = ticket();
        let started = self
            .submit(|started| worker::Command::StartRecording(config, started, finished_reply))?;
        Ok(Recording { started, finished })
    }

    /// Stop feeding the recorder. `Recording::finished` resolves after queued frames flush.
    pub fn stop_recording(&self) -> Result<Ticket<()>> {
        self.submit(worker::Command::StopRecording)
    }

    /// Request stop without waiting for the backend or recorder.
    pub fn request_close(&self) {
        self.closing.store(true, Ordering::Release);
    }

    /// Join the CAN worker. Backend calls use finite I/O timeouts; a blocked disk writer is
    /// independent. An active recording drains after close and reports via `Recording::finished`.
    pub fn close(mut self) -> Result<()> {
        self.join()
    }

    /// Finish closing once the CAN worker has exited. Call after requesting close.
    /// The recorder still signals flush completion through its own ticket.
    pub fn try_close(&mut self) -> Option<Result<()>> {
        self.worker
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
            .then(|| self.join())
    }

    /// Ask the worker to close without joining it. For callers abandoning a bounded wait.
    pub fn close_detached(mut self) {
        self.request_close();
        self.worker.take();
    }

    fn join(&mut self) -> Result<()> {
        self.request_close();
        self.worker.take().map_or(Ok(()), |worker| {
            worker
                .join()
                .unwrap_or_else(|_| Err(XcanError::Protocol("CAN session worker panicked".into())))
        })
    }

    fn submit<T>(&self, command: impl FnOnce(Reply<T>) -> worker::Command) -> Result<Ticket<T>> {
        if self.closing.load(Ordering::Acquire) {
            return Err(XcanError::CanStopped);
        }
        let (reply, ticket) = ticket();
        self.commands
            .try_send(command(reply))
            .map_err(|error| match error {
                TrySendError::Full(_) => XcanError::SessionBusy,
                TrySendError::Disconnected(_) => XcanError::CanStopped,
            })?;
        Ok(ticket)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

struct Shared {
    source: Option<Source>,
    state: SessionState,
    bus: BusStatus,
    stats: StreamStats,
    totals: Totals,
    frames: FrameRing<CapturedFrame>,
    events: FrameRing<SessionEvent>,
}

impl Shared {
    fn new(config: &SessionConfig) -> Self {
        Self {
            source: None,
            state: SessionState::Opening,
            bus: BusStatus::default(),
            stats: StreamStats::with_id_capacity(config.id_capacity),
            totals: Totals::default(),
            frames: FrameRing::new(config.frame_capacity),
            events: FrameRing::new(EVENT_CAPACITY),
        }
    }

    fn take_batch(&mut self, include_ids: bool) -> SessionBatch {
        SessionBatch {
            source: self.source.clone(),
            state: self.state,
            bus: self.bus,
            totals: Totals {
                rx: self.stats.rx_count(),
                tx: self.stats.tx_count(),
                error_frames: self.stats.err_count(),
                frame_drops: self.frames.dropped(),
                event_drops: self.events.dropped(),
                untracked_ids_frames: self.stats.untracked_frames(),
                ..self.totals
            },
            frames: self.frames.drain().collect(),
            events: self.events.drain().collect(),
            ids: include_ids.then(|| self.stats.entries().clone()),
        }
    }
}
