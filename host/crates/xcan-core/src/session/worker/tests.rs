use std::sync::mpsc::{self, TryRecvError};

use super::*;
use crate::capture::parse_frame;
use crate::session::{Ticket, ticket};

#[derive(Default)]
struct Bus(Vec<CanFrame>);

impl CanBus for Bus {
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        self.0.push(frame.clone());
        Ok(())
    }
    fn recv(&mut self, _: Duration) -> Result<Option<CanFrame>> {
        unreachable!()
    }
    fn stop(&mut self) -> Result<()> {
        unreachable!()
    }
}

fn worker() -> Worker {
    let config = SessionConfig::default();
    let shared = Arc::new(Mutex::new(Shared::new(&config)));
    let (_, commands) = mpsc::channel();
    let mut worker = Worker::new(config, commands, Arc::new(AtomicBool::new(false)), shared);
    worker.set_state(SessionState::Running);
    worker
}

fn schedule(
    worker: &mut Worker,
    bus: &mut Bus,
    id: JobId,
    frame: &str,
    period: Duration,
) -> Ticket<()> {
    let (reply, finished) = ticket();
    worker.command(
        Command::StartJob {
            id,
            frame: parse_frame(frame).unwrap(),
            period,
            count: Some(2),
            confirmed: Arc::new(AtomicU64::new(0)),
            reply,
        },
        bus,
        "can0",
    );
    finished
}

fn echo(worker: &mut Worker, bus: &Bus, now: Instant) {
    let mut frame = bus.0.last().unwrap().clone();
    frame.direction = FrameDirection::TxEcho;
    worker.observe(frame, 0, now);
}

#[test]
fn concurrent_periodic_jobs_skip_missed_intervals_and_can_be_changed_or_stopped() {
    let mut worker = worker();
    let mut bus = Bus::default();
    let period = Duration::from_millis(5);
    let mut first = schedule(&mut worker, &mut bus, JobId(0), "123#00", period);
    let mut second = schedule(&mut worker, &mut bus, JobId(1), "124#00", period);
    let start = Instant::now();
    worker.dispatch(&mut bus, start);
    assert_eq!(bus.0[0].id, 0x123);
    let late = start + period * 10;
    worker.dispatch(&mut bus, late);
    assert_eq!(bus.0.len(), 1);
    echo(&mut worker, &bus, late);
    worker.dispatch(&mut bus, late);
    assert_eq!(bus.0[1].id, 0x124);
    echo(&mut worker, &bus, late);
    worker.dispatch(&mut bus, late);
    assert_eq!(bus.0.len(), 2, "elapsed periods did not pile up");

    let (reply, mut changed) = ticket();
    worker.command(
        Command::UpdateJob(JobId(0), parse_frame("345#FF").unwrap(), period * 2, reply),
        &mut bus,
        "can0",
    );
    changed.poll().unwrap().unwrap();
    let (reply, mut stopped) = ticket();
    worker.command(Command::StopJob(JobId(1), reply), &mut bus, "can0");
    stopped.poll().unwrap().unwrap();
    assert!(matches!(
        second.poll(),
        Some(Err(XcanError::SessionCancelled))
    ));
    let updated = worker.jobs[0].next;
    worker.dispatch(
        &mut bus,
        updated.checked_sub(Duration::from_micros(1)).unwrap(),
    );
    assert_eq!(bus.0.len(), 2);
    worker.dispatch(&mut bus, updated);
    assert_eq!(bus.0[2].id, 0x345);
    echo(&mut worker, &bus, updated);
    first.poll().unwrap().unwrap();
    assert_eq!(worker.shared.lock().unwrap().stats.tx_count(), 3);
}

#[test]
fn stale_echo_after_timeout_cannot_confirm_a_new_request() {
    let mut worker = worker();
    let mut bus = Bus::default();
    let frame = parse_frame("123#1122").unwrap();
    let (reply, first) = mpsc::sync_channel(1);
    worker.command(Command::Send(frame.clone(), reply), &mut bus, "can0");
    worker.dispatch(&mut bus, Instant::now());
    let deadline = worker.pending.as_ref().unwrap().deadline;
    let (reply, second) = mpsc::sync_channel(1);
    worker.command(Command::Send(frame.clone(), reply), &mut bus, "can0");
    worker.dispatch(&mut bus, deadline);
    assert!(matches!(
        first.try_recv(),
        Ok(Err(XcanError::TxUnconfirmed))
    ));
    assert!(matches!(second.try_recv(), Ok(Err(XcanError::TxUndrained))));
    assert_eq!(bus.0.len(), 1);
    echo(&mut worker, &bus, deadline);
    let (reply, third) = mpsc::sync_channel(1);
    worker.command(Command::Send(frame, reply), &mut bus, "can0");
    worker.dispatch(&mut bus, deadline);
    assert!(matches!(third.try_recv(), Err(TryRecvError::Empty)));
    echo(&mut worker, &bus, deadline);
    third.try_recv().unwrap().unwrap();
}
