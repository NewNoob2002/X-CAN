//! Interactive terminal UI for X-CAN (`ratatui` + `crossterm`).

pub(crate) mod i18n;
pub(crate) mod model;
pub(crate) mod render;
pub(crate) mod text;
pub(crate) mod update;

#[cfg(test)]
mod tests;

use std::io::{self, IsTerminal, Stdout};
use std::panic;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use xcan_core::session::{PeriodicJob, Session, Source, Ticket, list_sources};

use crate::CliResult;
use crate::ui::i18n::{Lang, LangArg};
use crate::ui::model::{Action, App, REDRAW_INTERVAL};

const INPUT_POLL_SLICE: Duration = Duration::from_millis(12);

/// Entry point when `xcan-tui` is invoked without a subcommand.
pub(crate) fn run(lang_arg: LangArg, serial: Option<&str>) -> CliResult {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("interactive TUI requires a terminal on stdin and stdout".into());
    }

    let lang = Lang::resolve(lang_arg);
    let interrupted = Arc::new(AtomicBool::new(false));
    let signal_flag = Arc::clone(&interrupted);
    ctrlc::set_handler(move || signal_flag.store(true, Ordering::Relaxed))?;

    install_panic_hook();
    let mut guard = TerminalGuard::enter()?;
    let mut app = App::new(lang, serial.map(ToOwned::to_owned));
    let mut runtime = Runtime::new();

    // Start initial asynchronous source scan off the UI thread.
    app.setup.scanning = true;
    runtime.execute(vec![Action::ScanSources], &mut app);

    let result = event_loop(&mut guard.terminal, &mut app, &mut runtime, &interrupted);
    drop(guard);

    if app.quit_timed_out {
        eprintln!("warning: session shutdown timed out; terminal restored");
    } else if let Some(notice) = app.last_status_notice {
        eprintln!("warning: {notice}");
    }

    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    runtime: &mut Runtime,
    interrupted: &AtomicBool,
) -> CliResult {
    let mut next_draw = Instant::now();
    let mut dirty = true;

    while !app.should_exit {
        let now = Instant::now();
        if interrupted.swap(false, Ordering::Relaxed) {
            let actions = app.request_quit(now, true);
            runtime.execute(actions, app);
            dirty = true;
        }

        if runtime.poll(app) {
            dirty = true;
        }
        app.on_tick(Instant::now());
        if app.should_exit {
            break;
        }

        let now = Instant::now();
        if dirty && now >= next_draw {
            let draw_now = now;
            let mut table_height = app.last_table_height;
            terminal.draw(|frame| {
                table_height = render::render(frame, app, draw_now);
            })?;
            app.last_table_height = table_height;
            dirty = false;
            next_draw = draw_now + REDRAW_INTERVAL;
        }

        let wait = next_draw
            .saturating_duration_since(Instant::now())
            .min(INPUT_POLL_SLICE);
        if event::poll(wait)? {
            // Drain ready input events without starving redraws.
            let mut drained = 0usize;
            loop {
                match event::read()? {
                    Event::Key(key) => {
                        let actions = app.handle_key(key, Instant::now(), &Path::exists);
                        runtime.execute(actions, app);
                        dirty = true;
                    }
                    Event::Resize(_, _) => {
                        dirty = true;
                    }
                    _ => {}
                }
                drained += 1;
                if app.should_exit || drained >= 32 || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }

    Ok(())
}

struct ActivePeriodic {
    slot: u64,
    job: PeriodicJob,
}

/// Non-blocking bridge between pure [`App`] state and `xcan-core` background threads.
struct Runtime {
    scan_rx: Option<Receiver<xcan_core::Result<Vec<Source>>>>,
    session: Option<Session>,
    close_rx: Option<Receiver<xcan_core::Result<()>>>,
    single_tx: Option<Ticket<()>>,
    periodic_jobs: Vec<ActivePeriodic>,
    periodic_updates: Vec<(u64, Ticket<()>)>,
    restart_ticket: Option<Ticket<()>>,
    recording_started: Option<Ticket<()>>,
    recording_finished: Option<Ticket<u64>>,
    last_session_poll: Instant,
}

impl Runtime {
    fn new() -> Self {
        Self {
            scan_rx: None,
            session: None,
            close_rx: None,
            single_tx: None,
            periodic_jobs: Vec::new(),
            periodic_updates: Vec::new(),
            restart_ticket: None,
            recording_started: None,
            recording_finished: None,
            last_session_poll: Instant::now()
                .checked_sub(REDRAW_INTERVAL)
                .unwrap_or_else(Instant::now),
        }
    }

    fn execute(&mut self, actions: Vec<Action>, app: &mut App) {
        for action in actions {
            self.execute_one(action, app);
        }
    }

    fn execute_one(&mut self, action: Action, app: &mut App) {
        match action {
            Action::ScanSources => self.spawn_scan(),
            Action::OpenSession(config) => self.open_session(config, app),
            Action::CloseSessionForSetup => self.detach_session_for_close(false),
            Action::BeginQuit => {
                if self.session.is_some() {
                    self.detach_session_for_close(true);
                } else {
                    app.on_session_closed(Ok(()));
                }
            }
            Action::SendFrame(frame) => match self.session.as_ref().map(|s| s.send(frame)) {
                Some(Ok(ticket)) => self.single_tx = Some(ticket),
                Some(Err(error)) => app.on_single_send_result(Err(error)),
                None => app.on_single_send_result(Err(xcan_core::XcanError::CanStopped)),
            },
            Action::StartPeriodic {
                slot,
                frame,
                period,
                count,
            } => match self
                .session
                .as_mut()
                .map(|s| s.start_periodic(frame, period, count))
            {
                Some(Ok(job)) => {
                    let id = job.id;
                    self.periodic_jobs.push(ActivePeriodic { slot, job });
                    app.on_periodic_started(slot, Ok(id));
                }
                Some(Err(error)) => app.on_periodic_started(slot, Err(error)),
                None => app.on_periodic_started(slot, Err(xcan_core::XcanError::CanStopped)),
            },
            Action::UpdatePeriodic {
                slot,
                job_id,
                frame,
                period,
            } => {
                if let Some(session) = &self.session {
                    match session.update_periodic(job_id, frame, period) {
                        Ok(ticket) => self.periodic_updates.push((slot, ticket)),
                        Err(error) => app.on_periodic_updated(slot, Err(error)),
                    }
                }
            }
            Action::StopPeriodic { job_id } => {
                if let Some(session) = &self.session {
                    let _ = session.stop_periodic(job_id);
                }
            }
            Action::RestartBus => match self.session.as_ref().map(Session::restart) {
                Some(Ok(ticket)) => self.restart_ticket = Some(ticket),
                Some(Err(error)) => app.on_restart_result(Err(error)),
                None => app.on_restart_result(Err(xcan_core::XcanError::CanStopped)),
            },
            Action::StartRecording(config) => {
                match self.session.as_ref().map(|s| s.start_recording(config)) {
                    Some(Ok(rec)) => {
                        self.recording_started = Some(rec.started);
                        self.recording_finished = Some(rec.finished);
                    }
                    Some(Err(error)) => app.on_recording_started(Err(error)),
                    None => app.on_recording_started(Err(xcan_core::XcanError::CanStopped)),
                }
            }
            Action::StopRecording => {
                if let Some(session) = &self.session {
                    let _ = session.stop_recording();
                }
            }
        }
    }

    fn open_session(&mut self, config: xcan_core::session::SessionConfig, app: &mut App) {
        self.detach_session_for_close(false);
        match Session::open(config) {
            Ok(session) => self.session = Some(session),
            Err(error) => {
                if let Some(view) = &mut app.session {
                    view.state = xcan_core::session::SessionState::Failed;
                    view.last_event_error = Some(error.to_string());
                }
            }
        }
    }

    fn spawn_scan(&mut self) {
        let (tx, rx) = mpsc::sync_channel(1);
        self.scan_rx = Some(rx);
        let _ = thread::Builder::new()
            .name("xcan-scan".into())
            .spawn(move || {
                let _ = tx.send(list_sources());
            });
    }

    fn detach_session_for_close(&mut self, track_close: bool) {
        self.single_tx = None;
        self.periodic_updates.clear();
        self.restart_ticket = None;
        self.recording_started = None;
        let active_jobs = std::mem::take(&mut self.periodic_jobs);

        if let Some(session) = self.session.take() {
            for entry in &active_jobs {
                let _ = session.stop_periodic(entry.job.id);
            }
            if self.recording_finished.is_some() {
                let _ = session.stop_recording();
            }
            session.request_close();
            if track_close {
                let (tx, rx) = mpsc::sync_channel(1);
                self.close_rx = Some(rx);
                let _ = thread::Builder::new()
                    .name("xcan-close".into())
                    .spawn(move || {
                        let _ = tx.send(session.close());
                    });
            } else {
                self.recording_finished = None;
                let _ = thread::Builder::new()
                    .name("xcan-close".into())
                    .spawn(move || {
                        let _ = session.close();
                    });
            }
        }
    }

    /// Poll all asynchronous sources, tickets, and session batches without blocking.
    fn poll(&mut self, app: &mut App) -> bool {
        let mut changed = self.poll_background_channels(app);
        changed |= self.poll_tickets(app);

        // Poll session snapshot at most at the UI redraw cadence to avoid lock contention at 8000 fps.
        let now = Instant::now();
        if let Some(session) = &self.session
            && now.duration_since(self.last_session_poll) >= REDRAW_INTERVAL
        {
            let need_ids = app.needs_ids();
            if let Some(batch) = session.poll(need_ids) {
                app.apply_batch(batch);
                self.last_session_poll = now;
                changed = true;
            }
        }

        // Keep quitting countdown visually alive while waiting.
        changed || app.is_quitting()
    }

    fn poll_background_channels(&mut self, app: &mut App) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.scan_rx = None;
                    app.on_sources_scanned(result);
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.scan_rx = None;
                    app.on_sources_scanned(Err(xcan_core::XcanError::Protocol(
                        "source scanner exited unexpectedly".into(),
                    )));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.close_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.close_rx = None;
                    app.on_session_closed(result);
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.close_rx = None;
                    app.on_session_closed(Ok(()));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        changed
    }

    fn poll_tickets(&mut self, app: &mut App) -> bool {
        let mut changed = false;
        if let Some(ticket) = &mut self.single_tx
            && let Some(result) = ticket.poll()
        {
            self.single_tx = None;
            app.on_single_send_result(result);
            changed = true;
        }

        let mut finished_indices = Vec::new();
        for (idx, active) in self.periodic_jobs.iter_mut().enumerate() {
            app.on_periodic_progress(active.slot, active.job.confirmed());
            if let Some(result) = active.job.finished.poll() {
                app.on_periodic_finished(active.slot, result);
                finished_indices.push(idx);
                changed = true;
            }
        }
        for idx in finished_indices.into_iter().rev() {
            self.periodic_jobs.remove(idx);
        }

        let mut done_updates = Vec::new();
        for (idx, (slot, ticket)) in self.periodic_updates.iter_mut().enumerate() {
            if let Some(result) = ticket.poll() {
                app.on_periodic_updated(*slot, result);
                done_updates.push(idx);
                changed = true;
            }
        }
        for idx in done_updates.into_iter().rev() {
            self.periodic_updates.remove(idx);
        }

        if let Some(ticket) = &mut self.restart_ticket
            && let Some(result) = ticket.poll()
        {
            self.restart_ticket = None;
            app.on_restart_result(result);
            changed = true;
        }
        if let Some(ticket) = &mut self.recording_started
            && let Some(result) = ticket.poll()
        {
            self.recording_started = None;
            if result.is_err() {
                self.recording_finished = None;
            }
            app.on_recording_started(result);
            changed = true;
        }
        if let Some(ticket) = &mut self.recording_finished
            && let Some(result) = ticket.poll()
        {
            self.recording_finished = None;
            app.on_recording_finished(result);
            changed = true;
        }
        changed
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            session.request_close();
            let _ = thread::Builder::new()
                .name("xcan-close-drop".into())
                .spawn(move || {
                    let _ = session.close();
                });
        }
    }
}

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(mut terminal) => {
                terminal.clear()?;
                Ok(Self { terminal })
            }
            Err(err) => {
                let _ = restore_terminal_raw();
                Err(err)
            }
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = restore_terminal_raw();
    }
}

fn restore_terminal_raw() -> io::Result<()> {
    disable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, LeaveAlternateScreen, Show)?;
    Ok(())
}

fn install_panic_hook() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal_raw();
        previous(info);
    }));
}
