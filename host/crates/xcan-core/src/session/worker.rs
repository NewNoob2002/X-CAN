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
use crate::backend::gs_usb_bus::send_timeout;
use crate::capture::{CapturedFrame, matches_tx_echo};
use crate::{BusStatus, CanBus, CanFrame, CanState, FrameDirection, Result, XcanError};

const POLL: Duration = Duration::from_millis(2);
const STATUS_INTERVAL: Duration = Duration::from_millis(100);
const ECHO_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_JOBS: usize = 32;
const MAX_IN_FLIGHT: usize = 32;

#[cfg(windows)]
struct PeriodicTimer {
    requested: bool,
}

#[cfg(windows)]
impl PeriodicTimer {
    const RESOLUTION_MS: u32 = 1;

    fn new() -> Self {
        // SAFETY: WinMM accepts a resolution in milliseconds and retains no Rust references.
        let requested =
            unsafe { windows_sys::Win32::Media::timeBeginPeriod(Self::RESOLUTION_MS) } == 0;
        Self { requested }
    }
}

#[cfg(windows)]
impl Drop for PeriodicTimer {
    fn drop(&mut self) {
        if self.requested {
            // SAFETY: This balances the successful request made by this guard.
            unsafe { windows_sys::Win32::Media::timeEndPeriod(Self::RESOLUTION_MS) };
        }
    }
}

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
    in_flight: u64,
    blocked_since: Option<Instant>,
    confirmed: Arc<AtomicU64>,
    reply: Reply<()>,
}

impl Job {
    fn can_submit(&self) -> bool {
        self.remaining
            .is_none_or(|remaining| self.in_flight < remaining)
    }

    fn skip_missed(&mut self, now: Instant) -> u64 {
        let elapsed = now.saturating_duration_since(self.next).as_nanos();
        let period = self.period.as_nanos();
        if elapsed < period || !self.can_submit() {
            return 0;
        }
        let remainder = elapsed % period;
        let remainder = Duration::new(
            (remainder / 1_000_000_000) as u64,
            (remainder % 1_000_000_000) as u32,
        );
        self.next = now.checked_sub(remainder).unwrap_or(self.next);
        u64::try_from(elapsed / period).unwrap_or(u64::MAX)
    }
}

enum Completion {
    Single(Reply<()>),
    Periodic(JobId),
}

struct Pending {
    frame: CanFrame,
    deadline: Instant,
    echo: Option<CanFrame>,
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
    singles: VecDeque<(CanFrame, Instant, Reply<()>)>,
    jobs: Vec<Job>,
    prefer_job: bool,
    pending: VecDeque<Pending>,
    counted_tx_echoes: bool,
    discard_counted_echoes: bool,
    restart_required: bool,
    backend_drops: u64,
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
            pending: VecDeque::with_capacity(MAX_IN_FLIGHT),
            counted_tx_echoes: false,
            discard_counted_echoes: false,
            restart_required: false,
            backend_drops: 0,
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
        self.counted_tx_echoes = bus.counted_tx_echoes();
        self.set_state(SessionState::Running);
        let mut next_status = Instant::now();
        let mut submitted = false;
        #[cfg(windows)]
        let mut periodic_timer = None;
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
            #[cfg(windows)]
            if self.jobs.is_empty() {
                periodic_timer = None;
            } else {
                // WinUSB waits can otherwise round the 2 ms poll to a ~15.6 ms tick.
                periodic_timer.get_or_insert_with(PeriodicTimer::new);
            }
            self.receive(&mut *bus, if submitted { Duration::ZERO } else { POLL });
            if self.is_closing() || self.state.is_terminal() {
                break;
            }
            submitted = self.dispatch(&mut *bus, Instant::now());
        }
        #[cfg(windows)]
        drop(periodic_timer);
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
                self.check_receive_loss(bus.receive_drops());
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
            _ => self.shared.lock().unwrap().bus = self.status,
        }
    }

    fn can_submit(&self) -> Result<()> {
        match self.state {
            SessionState::BusOff => Err(XcanError::BusOff),
            SessionState::Running
                if self.restart_required || self.pending.iter().any(|p| p.completion.is_none()) =>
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
                    self.singles
                        .push_back((frame, Instant::now() + ECHO_TIMEOUT, reply));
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
                    in_flight: 0,
                    blocked_since: None,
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
                        job.blocked_since = None;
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
                    self.pending.clear();
                    self.discard_counted_echoes = false;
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

    fn receive(&mut self, bus: &mut dyn CanBus, timeout: Duration) {
        let result = bus.recv(timeout);
        self.check_receive_loss(bus.receive_drops());
        match result {
            Ok(Some(frame)) => self.observe(frame, Instant::now()),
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
            Err(XcanError::JcanTxDropped(count)) => self.jcan_loss(count),
            Err(error @ (XcanError::TxRejected | XcanError::TxUndrained)) => {
                // The backend cannot identify confirmations until the channel is restarted.
                self.restart_required = true;
                if matches!(error, XcanError::TxRejected) {
                    self.cancel_transmissions(|| XcanError::TxRejected);
                } else {
                    self.cancel_transmissions(|| XcanError::TxUndrained);
                }
                self.event(Operation::Receive, error);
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

    fn check_receive_loss(&mut self, drops: u64) {
        if drops == self.backend_drops {
            return;
        }
        self.backend_drops = drops;
        self.shared.lock().unwrap().totals.backend_drops = drops;
        // A missing echo could shift attribution to an earlier identical frame.
        if !self.pending.is_empty() && !self.restart_required {
            self.restart_required = true;
            self.cancel_transmissions(|| XcanError::TxUndrained);
            self.event(Operation::Receive, XcanError::TxUndrained);
        }
    }

    fn observe(&mut self, frame: CanFrame, now: Instant) {
        if frame.direction == FrameDirection::Error || frame.error {
            self.status = error_status(self.status, &frame);
            self.apply_status();
        } else if frame.direction == FrameDirection::TxEcho {
            self.expire(now);
            if !self.restart_required {
                self.observe_echo(frame, now);
            }
            return;
        }
        self.capture(frame, now);
    }

    fn observe_echo(&mut self, echo: CanFrame, now: Instant) {
        if self.counted_tx_echoes {
            // JCAN synthesizes echoes from the front of its submission queue. A partial
            // count can be shifted by an earlier dropped frame, so publish only when
            // every submission in the bounded group is accounted for.
            let Some(next) = self.pending.iter_mut().find(|p| p.echo.is_none()) else {
                return;
            };
            if !matches_tx_echo(&next.frame, &echo) {
                return;
            }
            next.echo = Some(echo);
            if self.pending.iter().all(|p| p.echo.is_some()) {
                if std::mem::take(&mut self.discard_counted_echoes) {
                    self.pending.clear();
                    return;
                }
                while let Some(pending) = self.pending.pop_front() {
                    self.capture(pending.echo.unwrap(), now);
                    if let Some(completion) = pending.completion {
                        self.complete(completion, Ok(()));
                    }
                }
            }
        } else if let Some(index) = self
            .pending
            .iter()
            .position(|p| matches_tx_echo(&p.frame, &echo))
        {
            let pending = self.pending.remove(index).unwrap();
            self.capture(echo, now);
            if let Some(completion) = pending.completion {
                self.complete(completion, Ok(()));
            }
        }
    }

    fn jcan_loss(&mut self, count: usize) {
        self.shared.lock().unwrap().totals.jcan_tx_dropped += count as u64;
        self.fail_pending(|| XcanError::JcanTxDropped(count));
        // The backend truncates its unreported queue and keeps any still awaiting TX.
        // Consume their echoes before starting a new group, without publishing them.
        self.pending.retain(|p| p.echo.is_none());
        self.pending
            .truncate(self.pending.len().saturating_sub(count));
        self.discard_counted_echoes = !self.pending.is_empty();
        self.event(Operation::Receive, XcanError::JcanTxDropped(count));
    }

    fn capture(&mut self, frame: CanFrame, now: Instant) {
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
        shared.totals.recording_drops += u64::from(record_dropped);
        if included {
            shared.frames.push(captured);
        }
    }

    fn expire(&mut self, now: Instant) {
        let mut expired = false;
        for index in 0..self.pending.len() {
            let pending = &mut self.pending[index];
            if pending.deadline > now {
                break;
            }
            if let Some(completion) = pending.completion.take() {
                self.complete(completion, Err(XcanError::TxUnconfirmed));
                expired = true;
            }
        }
        if expired {
            for (_, _, reply) in self.singles.drain(..) {
                let _ = reply.send(Err(XcanError::TxUndrained));
            }
        }
        while self
            .singles
            .front()
            .is_some_and(|(_, deadline, _)| *deadline <= now)
        {
            let (_, _, reply) = self.singles.pop_front().unwrap();
            self.complete(Completion::Single(reply), Err(send_timeout()));
        }
    }

    fn dispatch(&mut self, bus: &mut dyn CanBus, now: Instant) -> bool {
        self.expire(now);
        let missed = self.jobs.iter_mut().fold(0u64, |total, job| {
            total.saturating_add(job.skip_missed(now))
        });
        if missed != 0 {
            let mut shared = self.shared.lock().unwrap();
            shared.totals.tx_missed_periods =
                shared.totals.tx_missed_periods.saturating_add(missed);
        }
        if self.pending.len() == MAX_IN_FLIGHT || self.can_submit().is_err() {
            return false;
        }
        let due = self
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| job.next <= now && job.can_submit())
            .min_by_key(|(_, job)| job.next)
            .map(|(index, _)| index)
            .filter(|_| self.singles.is_empty() || self.prefer_job);
        let frame = if let Some(index) = due {
            &self.jobs[index].frame
        } else if let Some((frame, _, _)) = self.singles.front() {
            frame
        } else {
            return false;
        };
        let result = bus
            .require_tx_confirmation()
            .and_then(|()| bus.try_send(frame));
        if matches!(result, Ok(false)) {
            if let Some(index) = due {
                let job = &mut self.jobs[index];
                if job.remaining.is_some()
                    && now.duration_since(*job.blocked_since.get_or_insert(now)) >= ECHO_TIMEOUT
                {
                    let id = job.id;
                    job.in_flight += 1;
                    self.complete(Completion::Periodic(id), Err(send_timeout()));
                }
            }
            self.check_receive_loss(bus.receive_drops());
            return false;
        }
        let (frame, completion) = if let Some(index) = due {
            let job = &mut self.jobs[index];
            job.next += job.period;
            job.in_flight += 1;
            job.blocked_since = None;
            self.prefer_job = false;
            (
                result.is_ok().then(|| job.frame.clone()),
                Completion::Periodic(job.id),
            )
        } else {
            let (frame, _, reply) = self.singles.pop_front().unwrap();
            self.prefer_job = true;
            (Some(frame), Completion::Single(reply))
        };
        let submitted = match result {
            Ok(submitted) => {
                self.pending.push_back(Pending {
                    frame: frame.unwrap(),
                    deadline: now.max(Instant::now()) + ECHO_TIMEOUT,
                    echo: None,
                    completion: Some(completion),
                });
                submitted
            }
            Err(error) => {
                self.send_failed(completion, error);
                false
            }
        };
        self.check_receive_loss(bus.receive_drops());
        submitted
    }

    fn send_failed(&mut self, completion: Completion, error: XcanError) {
        let disconnected = matches!(error, XcanError::Disconnected { .. });
        let bus_off = matches!(error, XcanError::BusOff)
            || matches!(&error, XcanError::Io(io) if io.kind() == io::ErrorKind::NetworkDown);
        let uncertain = matches!(
            error,
            XcanError::Timeout { .. }
                | XcanError::Protocol(_)
                | XcanError::Io(_)
                | XcanError::TxUndrained
        );
        self.complete(
            completion,
            Err(if bus_off { XcanError::BusOff } else { error }),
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
            self.discard_counted_echoes = self.counted_tx_echoes;
            self.cancel_transmissions(|| XcanError::TxUndrained);
        }
    }

    fn complete(&mut self, completion: Completion, result: Result<()>) {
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
                    job.in_flight -= 1;
                    // A count-only loss leaves the true number sent unknown. Retrying a
                    // finite job could put more than its requested number on the wire.
                    let mut done = result.as_ref().is_err_and(|error| {
                        job.remaining.is_some() || !matches!(error, XcanError::JcanTxDropped(_))
                    });
                    if result.is_ok() {
                        job.confirmed.fetch_add(1, Ordering::Relaxed);
                        if let Some(remaining) = &mut job.remaining {
                            *remaining -= 1;
                            done = *remaining == 0;
                        }
                    }
                    if done && let Some(job) = self.remove_job(id) {
                        let _ = job.reply.send(result);
                    }
                }
            }
        }
    }

    fn fail_pending(&mut self, error: impl Fn() -> XcanError) {
        for index in 0..self.pending.len() {
            if let Some(completion) = self.pending[index].completion.take() {
                self.complete(completion, Err(error()));
            }
        }
    }

    fn cancel_transmissions(&mut self, error: impl Fn() -> XcanError) {
        self.fail_pending(&error);
        for (_, _, reply) in self.singles.drain(..) {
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
