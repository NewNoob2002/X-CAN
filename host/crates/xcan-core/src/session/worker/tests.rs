use std::sync::mpsc::{self, TryRecvError};

use super::*;
use crate::capture::parse_frame;
use crate::session::{Ticket, ticket};

#[derive(Default)]
struct Bus {
    sent: Vec<CanFrame>,
    reported: usize,
    counted: bool,
    blocked: bool,
}

impl CanBus for Bus {
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        self.sent.push(frame.clone());
        Ok(())
    }
    fn try_send(&mut self, frame: &CanFrame) -> Result<bool> {
        if self.blocked {
            Ok(false)
        } else {
            self.send(frame).map(|()| true)
        }
    }
    fn counted_tx_echoes(&self) -> bool {
        self.counted
    }
    fn recv(&mut self, _: Duration) -> Result<Option<CanFrame>> {
        unreachable!()
    }
    fn stop(&mut self) -> Result<()> {
        unreachable!()
    }
}

impl Bus {
    fn report(&mut self, worker: &mut Worker, count: usize, now: Instant) {
        let end = self.reported + count;
        for frame in &self.sent[self.reported..end] {
            worker.observe(
                CanFrame {
                    direction: FrameDirection::TxEcho,
                    ..frame.clone()
                },
                now,
            );
        }
        self.reported = end;
    }

    fn report_all(&mut self, worker: &mut Worker, now: Instant) {
        self.report(worker, self.sent.len() - self.reported, now);
    }
}

fn worker(bus: &Bus) -> Worker {
    let config = SessionConfig::default();
    let shared = Arc::new(Mutex::new(Shared::new(&config)));
    let (_, commands) = mpsc::channel();
    let mut worker = Worker::new(config, commands, Arc::new(AtomicBool::new(false)), shared);
    worker.counted_tx_echoes = bus.counted_tx_echoes();
    worker.set_state(SessionState::Running);
    worker
}

fn schedule(
    worker: &mut Worker,
    bus: &mut Bus,
    id: JobId,
    frame: &str,
    count: u64,
) -> (Ticket<()>, Arc<AtomicU64>) {
    let (reply, finished) = ticket();
    let confirmed = Arc::new(AtomicU64::new(0));
    worker.command(
        Command::StartJob {
            id,
            frame: parse_frame(frame).unwrap(),
            period: Duration::from_millis(10),
            count: Some(count),
            confirmed: Arc::clone(&confirmed),
            reply,
        },
        bus,
        "can0",
    );
    (finished, confirmed)
}

fn single(worker: &mut Worker, bus: &mut Bus, frame: &str) -> Receiver<Result<()>> {
    let (reply, done) = mpsc::sync_channel(1);
    worker.command(
        Command::Send(parse_frame(frame).unwrap(), reply),
        bus,
        "can0",
    );
    done
}

#[test]
fn counted_echoes_every_100ms_sustain_10ms_period_and_exact_finite_count() {
    let mut bus = Bus {
        counted: true,
        ..Bus::default()
    };
    let mut worker = worker(&bus);
    let (mut finished, confirmed) = schedule(&mut worker, &mut bus, JobId(0), "123#00", 23);
    let start = worker.jobs[0].next;
    for millis in (0..=310).step_by(10) {
        let now = start + Duration::from_millis(millis);
        if millis > 0 && millis % 100 == 0 {
            let expected = usize::try_from(millis / 10).unwrap().min(23);
            assert_eq!(
                bus.sent.len(),
                expected,
                "submissions before batch at {millis} ms"
            );
            bus.report_all(&mut worker, now);
            assert_eq!(confirmed.load(Ordering::Relaxed), expected as u64);
        }
        worker.dispatch(&mut bus, now);
    }
    finished.poll().unwrap().unwrap();
    assert_eq!(bus.sent.len(), 23);
    assert_eq!(worker.shared.lock().unwrap().totals.tx_missed_periods, 0);
}

#[test]
fn identical_in_flight_echoes_resolve_oldest_and_unmatched_echo_resolves_nothing() {
    let mut bus = Bus::default();
    let mut worker = worker(&bus);
    let first = single(&mut worker, &mut bus, "123#00");
    let second = single(&mut worker, &mut bus, "123#00");
    let now = Instant::now();
    assert!(worker.dispatch(&mut bus, now));
    assert!(worker.dispatch(&mut bus, now));
    worker.observe(
        CanFrame {
            direction: FrameDirection::TxEcho,
            ..parse_frame("124#00").unwrap()
        },
        now,
    );
    assert!(matches!(first.try_recv(), Err(TryRecvError::Empty)));
    assert!(matches!(second.try_recv(), Err(TryRecvError::Empty)));
    bus.report(&mut worker, 1, now);
    first.try_recv().unwrap().unwrap();
    assert!(matches!(second.try_recv(), Err(TryRecvError::Empty)));
    bus.report(&mut worker, 1, now);
    second.try_recv().unwrap().unwrap();
    assert_eq!(worker.shared.lock().unwrap().stats.tx_count(), 2);
}

#[test]
fn jcan_loss_invalidates_partial_count_and_ends_finite_job_without_retries() {
    let mut bus = Bus {
        counted: true,
        ..Bus::default()
    };
    let mut worker = worker(&bus);
    let (mut finished, confirmed) = schedule(&mut worker, &mut bus, JobId(0), "123#00", 1);
    let first = single(&mut worker, &mut bus, "124#00");
    let second = single(&mut worker, &mut bus, "125#00");
    let start = Instant::now();
    for _ in 0..3 {
        assert!(worker.dispatch(&mut bus, start));
    }
    let next = start + Duration::from_millis(100);
    bus.report(&mut worker, 1, next);
    assert!(matches!(first.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(worker.shared.lock().unwrap().stats.tx_count(), 0);
    worker.jcan_loss(1);
    assert!(matches!(
        first.try_recv(),
        Ok(Err(XcanError::JcanTxDropped(1)))
    ));
    assert!(matches!(
        second.try_recv(),
        Ok(Err(XcanError::JcanTxDropped(1)))
    ));
    assert_eq!(confirmed.load(Ordering::Relaxed), 0);
    assert!(matches!(
        finished.poll(),
        Some(Err(XcanError::JcanTxDropped(1)))
    ));
    assert!(!worker.dispatch(&mut bus, next));
    bus.report(&mut worker, 1, next);
    bus.reported += 1; // The adapter truncates its unreported queue by the loss count.
    assert_eq!(worker.shared.lock().unwrap().stats.tx_count(), 0);
    assert!(!worker.dispatch(&mut bus, next));
    let new = single(&mut worker, &mut bus, "123#00");
    assert!(worker.dispatch(&mut bus, next));
    bus.report_all(&mut worker, next);
    new.try_recv().unwrap().unwrap();
    assert_eq!(confirmed.load(Ordering::Relaxed), 0);
    let shared = worker.shared.lock().unwrap();
    assert_eq!(shared.totals.tx_failures, 3);
    assert_eq!(shared.totals.jcan_tx_dropped, 1);
    assert_eq!(shared.stats.tx_count(), 1);
}

#[test]
fn bus_off_resolves_every_pending_ticket_and_late_echoes_do_not_resolve_again() {
    let mut bus = Bus::default();
    let mut worker = worker(&bus);
    let first = single(&mut worker, &mut bus, "123#00");
    let second = single(&mut worker, &mut bus, "124#00");
    let now = Instant::now();
    assert!(worker.dispatch(&mut bus, now));
    assert!(worker.dispatch(&mut bus, now));
    worker.observe(parse_frame("20000240#000000000000FF11").unwrap(), now);
    for done in [first, second] {
        assert!(matches!(done.try_recv(), Ok(Err(XcanError::BusOff))));
        assert!(matches!(done.try_recv(), Err(TryRecvError::Disconnected)));
    }
    bus.report_all(&mut worker, now);
    assert_eq!(worker.state, SessionState::BusOff);
    assert_eq!(worker.shared.lock().unwrap().totals.tx_failures, 2);
}

#[test]
fn receive_loss_quarantines_identical_echoes() {
    let mut bus = Bus::default();
    let mut worker = worker(&bus);
    let first = single(&mut worker, &mut bus, "123#00");
    let second = single(&mut worker, &mut bus, "123#00");
    let now = Instant::now();
    assert!(worker.dispatch(&mut bus, now));
    assert!(worker.dispatch(&mut bus, now));
    worker.check_receive_loss(1);
    bus.reported = 1;
    bus.report_all(&mut worker, now);
    for done in [first, second] {
        assert!(matches!(done.try_recv(), Ok(Err(XcanError::TxUndrained))));
        assert!(matches!(done.try_recv(), Err(TryRecvError::Disconnected)));
    }
    assert_eq!(worker.shared.lock().unwrap().stats.tx_count(), 0);
}

#[test]
fn permanent_backpressure_times_out_unsent_single_and_finite_job() {
    let mut bus = Bus {
        blocked: true,
        ..Bus::default()
    };
    let mut worker = worker(&bus);
    let single = single(&mut worker, &mut bus, "123#00");
    let (mut job, confirmed) = schedule(&mut worker, &mut bus, JobId(0), "124#00", 1);
    let start = Instant::now();
    assert!(!worker.dispatch(&mut bus, start));
    assert!(!worker.dispatch(&mut bus, start + ECHO_TIMEOUT));
    assert!(matches!(
        single.try_recv(),
        Ok(Err(XcanError::Timeout { .. }))
    ));
    assert!(!worker.dispatch(&mut bus, start + ECHO_TIMEOUT + ECHO_TIMEOUT));
    assert!(matches!(job.poll(), Some(Err(XcanError::Timeout { .. }))));
    assert_eq!(confirmed.load(Ordering::Relaxed), 0);
    assert_eq!(bus.sent, []);
}

#[test]
fn backpressure_skips_elapsed_slots_and_stop_keeps_old_echoes_separate() {
    let mut bus = Bus {
        blocked: true,
        ..Bus::default()
    };
    let mut worker = worker(&bus);
    let (mut old, old_confirmed) = schedule(&mut worker, &mut bus, JobId(0), "123#00", 3);
    let start = worker.jobs[0].next;
    let late = start + Duration::from_millis(50);
    assert!(!worker.dispatch(&mut bus, start));
    assert!(!worker.dispatch(&mut bus, late));
    assert_eq!(worker.shared.lock().unwrap().totals.tx_missed_periods, 5);
    bus.blocked = false;
    assert!(worker.dispatch(&mut bus, late));
    assert!(!worker.dispatch(&mut bus, late));

    let (reply, mut stopped) = ticket();
    worker.command(Command::StopJob(JobId(0), reply), &mut bus, "can0");
    stopped.poll().unwrap().unwrap();
    assert!(matches!(old.poll(), Some(Err(XcanError::SessionCancelled))));
    let (mut new, new_confirmed) = schedule(&mut worker, &mut bus, JobId(1), "124#00", 1);
    let (reply, mut changed) = ticket();
    worker.command(
        Command::UpdateJob(
            JobId(1),
            parse_frame("123#00").unwrap(),
            Duration::from_millis(10),
            reply,
        ),
        &mut bus,
        "can0",
    );
    changed.poll().unwrap().unwrap();
    let now = late.max(worker.jobs[0].next);
    assert!(worker.dispatch(&mut bus, now));
    bus.report(&mut worker, 1, now);
    assert_eq!(old_confirmed.load(Ordering::Relaxed), 0);
    assert_eq!(new_confirmed.load(Ordering::Relaxed), 0);
    assert!(new.poll().is_none());
    bus.report(&mut worker, 1, now);
    new.poll().unwrap().unwrap();
}

#[test]
fn staggered_timeouts_keep_later_matching_tickets_and_consume_stale_echoes() {
    let mut bus = Bus::default();
    let mut worker = worker(&bus);
    let first = single(&mut worker, &mut bus, "123#1122");
    let second = single(&mut worker, &mut bus, "123#1122");
    let start = Instant::now();
    assert!(worker.dispatch(&mut bus, start));
    assert!(worker.dispatch(&mut bus, start + Duration::from_millis(100)));
    let deadline = worker.pending.front().unwrap().deadline;
    assert!(!worker.dispatch(&mut bus, deadline));
    assert!(matches!(
        first.try_recv(),
        Ok(Err(XcanError::TxUnconfirmed))
    ));
    assert!(matches!(second.try_recv(), Err(TryRecvError::Empty)));
    bus.report(&mut worker, 1, deadline);
    assert!(matches!(second.try_recv(), Err(TryRecvError::Empty)));
    bus.report(&mut worker, 1, deadline);
    second.try_recv().unwrap().unwrap();
}
