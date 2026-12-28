use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use super::recorder::Recorder;
use super::{
    COMMAND_CAPACITY, JobId, Operation, RecordingConfig, Reply, SessionConfig, SessionEvent,
    SessionState, Shared, Source,
};
use crate::capture::{CapturedFrame, matches_tx_echo};
use crate::{BusStatus, CanBus, CanFrame, CanState, FrameDirection, Result, XcanError};

const POLL: Duration = Duration::from_millis(2);
const STATUS_INTERVAL: Duration = Duration::from_millis(100);
const ECHO_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_JOBS: usize = 32;

pub(super) enum Command {
    Send(CanFrame, Reply<()>),
    StartJob {
        id: JobId,
        frame: CanFrame,
        period: Duration,
        count: Option<u64>,
        confirmed: Arc<AtomicU64>,
        reply: Reply<()>,
    },
    UpdateJob(JobId, CanFrame, Duration, Reply<()>),
    StopJob(JobId, Reply<()>),
    StartRecording(RecordingConfig, Reply<()>, Reply<u64>),
    StopRecording(Reply<()>),
    Restart(Reply<()>),
}

struct Job {
    id: JobId,
    frame: CanFrame,
    period: Duration,
    next: Instant,
    remaining: Option<u64>,
    confirmed: Arc<AtomicU64>,
    reply: Reply<()>,
}

impl Job {
    fn skip_missed(&mut self, now: Instant) {
        if self.next < now {
            self.next = now + self.period;
        }
    }
}

enum Completion {
    Single(Reply<()>),
    Periodic(JobId),
}

struct Pending {
    frame: CanFrame,
    deadline: Instant,
    // A timed-out submission still owns the next matching echo. Keep that slot until
    // its echo arrives or the channel is restarted, so it cannot confirm another send.
    completion: Option<Completion>,
}

pub(super) struct Worker {
    config: SessionConfig,
    commands: Receiver<Command>,
    closing: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    recorder: Option<Recorder>,
    singles: VecDeque<(CanFrame, Reply<()>)>,
    jobs: Vec<Job>,
    prefer_job: bool,
    pending: Option<Pending>,
    restart_required: bool,
    state: SessionState,
    status: BusStatus,
    host_epoch: SystemTime,
    monotonic_epoch: Instant,
}

impl Worker {
    pub(super) fn new(
        config: SessionConfig,
        commands: Receiver<Command>,
        closing: Arc<AtomicBool>,
        shared: Arc<Mutex<Shared>>,
    ) -> Self {
        Self {
            config,
            commands,
            closing,
            shared,
            recorder: None,
            singles: VecDeque::new(),
            jobs: Vec::new(),
            prefer_job: false,
            pending: None,
            restart_required: false,
            state: SessionState::Opening,
            status: BusStatus::default(),
            host_epoch: SystemTime::now(),
            monotonic_epoch: Instant::now(),
        }
    }

    pub(super) fn run(
        mut self,
        open: impl FnOnce() -> Result<(Option<Source>, Box<dyn CanBus>)>,
    ) -> Result<()> {
        if self.is_closing() {
            self.set_state(SessionState::Closed);
            return Ok(());
        }
        let (source, mut bus) = match open() {
            Ok(opened) => opened,
            Err(error) => {
                self.link_failure(Operation::Open, error);
                return Ok(());
            }
        };
        let interface = source
            .as_ref()
            .map_or("can0", Source::log_interface)
            .to_owned();
        self.shared.lock().unwrap().source = source;
        self.set_state(SessionState::Running);
        let mut next_status = Instant::now();
        while !self.is_closing() && !self.state.is_terminal() {
            // Neither a full command queue nor a full receive queue can starve the other.
            if let Ok(command) = self.commands.try_recv() {
                self.command(command, &mut *bus, &interface);
            }
            if self.is_closing() || self.state.is_terminal() {
                break;
            }
            let now = Instant::now();
            if now >= next_status {
                self.read_status(&mut *bus);
                next_status = Instant::now() + STATUS_INTERVAL;
            }
            if self.is_closing() || self.state.is_terminal() {
                break;
            }
            if self.state == SessionState::Stopped {
                thread::sleep(POLL);
                continue;
            }
            self.receive(&mut *bus);
            if self.is_closing() || self.state.is_terminal() {
                break;
            }
            self.dispatch(&mut *bus, Instant::now());
        }
        if self.state == SessionState::Disconnected {
            self.cancel_transmissions(|| XcanError::Disconnected {
                operation: "waiting for CAN transmission".into(),
            });
        } else {
            self.cancel_transmissions(|| XcanError::SessionCancelled);
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.stop();
        }
        let result = bus.stop();
        if self.state.is_terminal() {
            return Ok(());
        }
        match result {
            Ok(()) => {
                self.set_state(SessionState::Closed);
                Ok(())
            }
            Err(error) => {
                let message = error.to_string();
                self.link_failure(Operation::Stop, error);
                Err(XcanError::SessionStop(message))
            }
        }
    }

    fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    fn set_state(&mut self, state: SessionState) {
        self.state = state;
        let mut shared = self.shared.lock().unwrap();
        shared.state = state;
        shared.bus = self.status;
    }

    fn event(&self, operation: Operation, error: XcanError) {
        let mut shared = self.shared.lock().unwrap();
        shared.totals.io_errors += 1;
        shared.events.push(SessionEvent { operation, error });
    }

    fn link_failure(&mut self, operation: Operation, error: XcanError) {
        let state = if matches!(error, XcanError::Disconnected { .. }) {
            SessionState::Disconnected
        } else {
            SessionState::Failed
        };
        self.state = state;
        self.status = BusStatus::default();
        let mut shared = self.shared.lock().unwrap();
        shared.state = state;
        shared.bus = self.status;
        shared.totals.io_errors += 1;
        shared.events.push(SessionEvent { operation, error });
    }

    fn read_status(&mut self, bus: &mut dyn CanBus) {
        match bus.status() {
            Ok(status) => {
                self.status.state = status.state.or(self.status.state);
                self.status.tx_errors = status.tx_errors.or(self.status.tx_errors);
                self.status.rx_errors = status.rx_errors.or(self.status.rx_errors);
                self.status.load = status.load;
                self.status.device_rx_drops = status.device_rx_drops;
                self.apply_status();
                self.shared.lock().unwrap().totals.backend_drops = bus.receive_drops();
            }
            Err(error @ XcanError::Disconnected { .. }) => {
                self.link_failure(Operation::ReadStatus, error);
            }
            Err(error) => self.event(Operation::ReadStatus, error),
        }
    }

    fn apply_status(&mut self) {
        match self.status.state {
            Some(CanState::BusOff) if self.state != SessionState::BusOff => {
                self.cancel_transmissions(|| XcanError::BusOff);
                self.set_state(SessionState::BusOff);
            }
            Some(CanState::Stopped) if self.state != SessionState::Stopped => {
                self.cancel_transmissions(|| XcanError::CanStopped);
                self.set_state(SessionState::Stopped);
            }
            Some(CanState::ErrorActive | CanState::ErrorWarning | CanState::ErrorPassive)
                if self.state == SessionState::BusOff =>
            {
                self.set_state(SessionState::Running);
            }
            _ => self.shared.lock().unwrap().bus = self.status,
        }
    }

    fn can_submit(&self) -> Result<()> {
        match self.state {
            SessionState::BusOff => Err(XcanError::BusOff),
            SessionState::Running
                if self.restart_required
                    || self.pending.as_ref().is_some_and(|p| {
                        p.completion.is_none() && Instant::now() >= p.deadline
                    }) =>
            {
                Err(XcanError::TxUndrained)
            }
            SessionState::Running => Ok(()),
            _ => Err(XcanError::CanStopped),
        }
    }

    fn command(&mut self, command: Command, bus: &mut dyn CanBus, interface: &str) {
        match command {
            Command::Send(frame, reply) => match self.can_submit() {
                Ok(()) if self.singles.len() < COMMAND_CAPACITY => {
                    self.singles.push_back((frame, reply));
                }
                allowed => {
                    let _ = reply.send(allowed.and(Err(XcanError::SessionBusy)));
                }
            },
            Command::StartJob {
                id,
                frame,
                period,
                count,
                confirmed,
                reply,
            } => match self.can_submit() {
                Ok(()) if self.jobs.len() < MAX_JOBS => self.jobs.push(Job {
                    id,
                    frame,
                    period,
                    next: Instant::now(),
                    remaining: count,
                    confirmed,
                    reply,
                }),
                allowed => {
                    let _ = reply.send(allowed.and(Err(XcanError::SessionBusy)));
                }
            },
            Command::UpdateJob(id, frame, period, reply) => {
                let result = self
                    .jobs
                    .iter_mut()
                    .find(|job| job.id == id)
                    .ok_or(XcanError::JobNotFound)
                    .map(|job| {
                        job.frame = frame;
                        job.period = period;
                        job.next = Instant::now() + period;
                    });
                let _ = reply.send(result);
            }
            Command::StopJob(id, reply) => {
                let found = self
                    .remove_job(id)
                    .ok_or(XcanError::JobNotFound)
                    .map(|job| {
                        let _ = job.reply.send(Err(XcanError::SessionCancelled));
                    });
                let _ = reply.send(found);
            }
            Command::Restart(reply) => {
                self.cancel_transmissions(|| XcanError::SessionCancelled);
                self.restart_required = true;
                let result = bus.restart();
                if result.is_ok() {
                    self.pending = None;
                    self.restart_required = false;
                    self.status = BusStatus::default();
                    self.set_state(SessionState::Running);
                    self.read_status(bus);
                }
                let _ = reply.send(result);
            }
            Command::StartRecording(config, started, finished) => {
                if self.recorder.as_ref().is_none_or(Recorder::is_finished) {
                    self.recorder = Recorder::start(
                        config,
                        interface.into(),
                        self.config.recording_capacity,
                        &started,
                        &finished,
                    );
                } else {
                    let _ = started.send(Err(XcanError::RecordingActive));
                    let _ = finished.send(Err(XcanError::RecordingActive));
                }
            }
            Command::StopRecording(reply) => {
                if let Some(recorder) = &mut self.recorder {
                    recorder.stop();
                }
                let _ = reply.send(Ok(()));
            }
        }
    }

    fn receive(&mut self, bus: &mut dyn CanBus) {
        match bus.recv(POLL) {
            Ok(Some(frame)) => self.observe(frame, bus.receive_drops(), Instant::now()),
            Ok(None) => {}
            Err(error @ XcanError::Disconnected { .. }) => {
                self.link_failure(Operation::Receive, error);
            }
            Err(XcanError::CanStopped) => {
                self.status.state = Some(CanState::Stopped);
                self.apply_status();
            }
            Err(error) if matches!(&error, XcanError::Io(io) if io.kind() == io::ErrorKind::NotConnected) =>
            {
                self.status.state = Some(CanState::Stopped);
                self.apply_status();
                self.event(Operation::Receive, error);
            }
            Err(error @ (XcanError::TxRejected | XcanError::JcanTxDropped(_))) => {
                if let XcanError::JcanTxDropped(count) = error {
                    self.shared.lock().unwrap().totals.jcan_tx_dropped += count as u64;
                    if let Some(pending) = self.pending.take().and_then(|p| p.completion) {
                        self.complete(
                            pending,
                            Err(XcanError::JcanTxDropped(count)),
                            Instant::now(),
                        );
                    }
                    self.event(Operation::Receive, XcanError::JcanTxDropped(count));
                } else if let Some(pending) = self.pending.take().and_then(|p| p.completion) {
                    self.complete(pending, Err(error), Instant::now());
                }
            }
            Err(error @ (XcanError::Io(_) | XcanError::Permission { .. })) => {
                self.link_failure(Operation::Receive, error);
            }
            Err(error) => {
                self.event(Operation::Receive, error);
                thread::sleep(POLL);
            }
        }
    }

    fn observe(&mut self, frame: CanFrame, backend_drops: u64, now: Instant) {
        if frame.direction == FrameDirection::Error || frame.error {
            self.status = error_status(self.status, &frame);
            self.apply_status();
        } else if frame.direction == FrameDirection::TxEcho
            && self
                .pending
                .as_ref()
                .is_some_and(|p| matches_tx_echo(&p.frame, &frame))
            && let Some(completion) = self.pending.take().and_then(|p| p.completion)
        {
            self.complete(completion, Ok(()), now);
        }
        let included = self.config.filter.matches(&frame);
        let captured = CapturedFrame {
            frame,
            host_time: self.host_epoch + (now - self.monotonic_epoch),
        };
        let record_dropped = included
            && self
                .recorder
                .as_mut()
                .is_some_and(|recorder| recorder.offer(&captured));
        let mut shared = self.shared.lock().unwrap();
        shared.stats.record_at(&captured.frame, now);
        shared.totals.device_overflows += u64::from(captured.frame.overflow);
        shared.totals.backend_drops = backend_drops;
        shared.totals.recording_drops += u64::from(record_dropped);
        if included {
            shared.frames.push(captured);
        }
    }

    fn dispatch(&mut self, bus: &mut dyn CanBus, now: Instant) {
        if let Some(pending) = &mut self.pending {
            if now >= pending.deadline
                && let Some(completion) = pending.completion.take()
            {
                self.complete(completion, Err(XcanError::TxUnconfirmed), now);
                self.cancel_transmissions(|| XcanError::TxUndrained);
            }
            return;
        }
        if self.can_submit().is_err() {
            return;
        }
        let due = self
            .jobs
            .iter_mut()
            .filter(|job| job.next <= now)
            .min_by_key(|job| job.next);
        let (frame, completion) =
            if let (Some(job), true) = (due, self.singles.is_empty() || self.prefer_job) {
                job.next = now + job.period;
                self.prefer_job = false;
                (job.frame.clone(), Completion::Periodic(job.id))
            } else {
                let Some((frame, reply)) = self.singles.pop_front() else {
                    return;
                };
                self.prefer_job = true;
                (frame, Completion::Single(reply))
            };
        let result = bus
            .require_tx_confirmation()
            .and_then(|()| bus.send(&frame));
        let dropped = bus.receive_drops();
        self.shared.lock().unwrap().totals.backend_drops = dropped;
        match result {
            Ok(()) => {
                self.pending = Some(Pending {
                    frame,
                    deadline: Instant::now() + ECHO_TIMEOUT,
                    completion: Some(completion),
                });
            }
            Err(error) => {
                let disconnected = matches!(error, XcanError::Disconnected { .. });
                let bus_off = matches!(error, XcanError::BusOff)
                    || matches!(&error, XcanError::Io(io) if io.kind() == io::ErrorKind::NetworkDown);
                let uncertain = matches!(
                    error,
                    XcanError::Timeout { .. } | XcanError::Protocol(_) | XcanError::Io(_)
                );
                self.complete(
                    completion,
                    Err(if bus_off { XcanError::BusOff } else { error }),
                    Instant::now(),
                );
                if disconnected {
                    self.link_failure(
                        Operation::Send,
                        XcanError::Disconnected {
                            operation: "sending CAN frame".into(),
                        },
                    );
                } else if bus_off {
                    self.status.state = Some(CanState::BusOff);
                    self.apply_status();
                } else if uncertain {
                    self.restart_required = true;
                    self.cancel_transmissions(|| XcanError::TxUndrained);
                }
            }
        }
    }

    fn complete(&mut self, completion: Completion, result: Result<()>, now: Instant) {
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, XcanError::SessionCancelled))
        {
            self.shared.lock().unwrap().totals.tx_failures += 1;
        }
        match completion {
            Completion::Single(reply) => {
                let _ = reply.send(result);
            }
            Completion::Periodic(id) => {
                if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                    let mut done = result.is_err();
                    if result.is_ok() {
                        job.confirmed.fetch_add(1, Ordering::Relaxed);
                        if let Some(remaining) = &mut job.remaining {
                            *remaining -= 1;
                            done = *remaining == 0;
                        }
                        job.skip_missed(now);
                    }
                    if done && let Some(job) = self.remove_job(id) {
                        let _ = job.reply.send(result);
                    }
                }
            }
        }
    }

    fn cancel_transmissions(&mut self, error: impl Fn() -> XcanError) {
        if let Some(completion) = self.pending.as_mut().and_then(|p| p.completion.take()) {
            self.complete(completion, Err(error()), Instant::now());
        }
        for (_, reply) in self.singles.drain(..) {
            let _ = reply.send(Err(error()));
        }
        for job in self.jobs.drain(..) {
            let _ = job.reply.send(Err(error()));
        }
    }

    fn remove_job(&mut self, id: JobId) -> Option<Job> {
        self.jobs
            .iter()
            .position(|job| job.id == id)
            .map(|pos| self.jobs.remove(pos))
    }
}

pub(super) fn validate_period(period: Duration) -> Result<()> {
    if period.is_zero() || period.as_secs() > u64::from(u32::MAX) {
        Err(XcanError::InvalidArgument(
            "CAN period must be positive and fit in 32-bit seconds".into(),
        ))
    } else {
        Ok(())
    }
}

fn error_status(mut status: BusStatus, frame: &CanFrame) -> BusStatus {
    if frame.id & 0x200 != 0
        && let Some(counters) = frame.data.get(6..8)
    {
        status.tx_errors = Some(u32::from(counters[0]));
        status.rx_errors = Some(u32::from(counters[1]));
    }
    let control = if frame.id & 0x04 != 0 {
        frame.data.get(1).copied().unwrap_or_default()
    } else {
        0
    };
    let state = if frame.id & 0x40 != 0 {
        Some(CanState::BusOff)
    } else if control & 0x30 != 0 {
        Some(CanState::ErrorPassive)
    } else if control & 0x0c != 0 {
        Some(CanState::ErrorWarning)
    } else if frame.id & 0x100 != 0 || control & 0x40 != 0 {
        Some(CanState::ErrorActive)
    } else {
        None
    };
    status.state = state.or(status.state);
    status
}

#[cfg(test)]
mod tests;
