use std::fs;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Sender, channel};
use std::time::{Instant, SystemTime};

use super::*;
use crate::capture::{format_frame, parse_frame};
use crate::stream::{CSV_HEADER, parse_csv_line, parse_jsonl_line};
use crate::{CanBus, CanState, FrameDirection};

const WAIT: Duration = Duration::from_secs(2);

fn result<T>(ticket: Ticket<T>) -> Result<T> {
    ticket
        .0
        .unwrap()
        .recv_timeout(WAIT)
        .expect("worker ticket did not resolve")
}

fn snapshot(session: &Session, ids: bool) -> SessionBatch {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(batch) = session.poll(ids) {
            return batch;
        }
        assert!(Instant::now() < until, "snapshot was unavailable");
        thread::yield_now();
    }
}

enum Input {
    Frame(CanFrame),
    Fence(Sender<()>),
    DropTx(usize),
    Unplug,
}

struct FakeBus {
    input: Receiver<Input>,
    sent: Sender<CanFrame>,
    gate: Option<Receiver<()>>,
    state: CanState,
    stop_count: Arc<AtomicUsize>,
}

impl CanBus for FakeBus {
    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        match self.input.recv_timeout(timeout) {
            Ok(Input::Frame(frame)) => {
                if frame.error && frame.id & 0x40 != 0 {
                    self.state = CanState::BusOff;
                }
                Ok(Some(frame))
            }
            Ok(Input::Fence(reply)) => {
                let _ = reply.send(());
                Ok(None)
            }
            Ok(Input::DropTx(count)) => Err(XcanError::JcanTxDropped(count)),
            Ok(Input::Unplug) => Err(XcanError::Disconnected {
                operation: "fake receive".into(),
            }),
            Err(_) => Ok(None),
        }
    }

    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        self.sent.send(frame.clone()).unwrap();
        if let Some(gate) = self.gate.take() {
            gate.recv_timeout(WAIT).expect("test did not unblock send");
        }
        Ok(())
    }

    fn status(&mut self) -> Result<BusStatus> {
        Ok(BusStatus {
            state: Some(self.state),
            ..BusStatus::default()
        })
    }

    fn restart(&mut self) -> Result<()> {
        self.state = CanState::ErrorActive;
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.stop_count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn receive_drops(&self) -> u64 {
        3
    }
}

struct Fake {
    session: Session,
    input: Sender<Input>,
    sent: Receiver<CanFrame>,
    stopped: Arc<AtomicUsize>,
}

impl Fake {
    fn start(config: SessionConfig, gate: Option<Receiver<()>>) -> Self {
        let (input, events) = channel();
        let (sent, observed) = channel();
        let stopped = Arc::new(AtomicUsize::new(0));
        let bus = FakeBus {
            input: events,
            sent,
            gate,
            state: CanState::ErrorActive,
            stop_count: Arc::clone(&stopped),
        };
        let session = Session::spawn(config, move || Ok((None, Box::new(bus)))).unwrap();
        Self {
            session,
            input,
            sent: observed,
            stopped,
        }
    }

    fn frame(&self, frame: CanFrame) {
        self.input.send(Input::Frame(frame)).unwrap();
    }

    fn fence(&self) {
        let (send, receive) = channel();
        self.input.send(Input::Fence(send)).unwrap();
        receive
            .recv_timeout(WAIT)
            .expect("worker did not reach receive fence");
    }
}

#[test]
fn load_counts_all_frames_and_bounds_history_frames_and_ids() {
    let fake = Fake::start(
        SessionConfig {
            frame_capacity: 120,
            id_capacity: 1,
            ..SessionConfig::default()
        },
        None,
    );
    let mut frame = parse_frame("123#00").unwrap();
    for number in 0u32..7_998 {
        frame.data[0] = number as u8;
        frame.overflow = number == 50;
        fake.frame(frame.clone());
    }
    fake.frame(parse_frame("124#").unwrap());
    fake.frame(parse_frame("125#").unwrap());
    fake.fence();
    let batch = snapshot(&fake.session, true);
    assert_eq!(batch.totals.rx, 8_000);
    assert_eq!(batch.totals.frame_drops, 7_880);
    assert_eq!(batch.totals.device_overflows, 1);
    assert_eq!(batch.totals.backend_drops, 3);
    assert_eq!(batch.totals.untracked_ids_frames, 2);
    assert_eq!(batch.frames.len(), 120);
    assert_eq!(batch.frames.last().unwrap().frame.id, 0x125);
    let ids = batch.ids.unwrap();
    let id = ids.get(&(0x123, false)).unwrap();
    assert_eq!(id.count, 7_998);
    assert_eq!(id.last_frame, frame);
    assert_eq!(id.changed_bytes, 1);
    assert!(id.period.is_some());
    assert_eq!(snapshot(&fake.session, false).frames, []);
    fake.session.close().unwrap();
    assert_eq!(fake.stopped.load(Ordering::Relaxed), 1);
}

#[test]
fn blocked_send_leaves_ui_unblocked_and_waiting_for_echo_keeps_receiving() {
    let (release, gate) = channel();
    let fake = Fake::start(SessionConfig::default(), Some(gate));
    let frame = parse_frame("123#AABB").unwrap();
    let mut ticket = fake.session.send(frame.clone()).unwrap();
    assert_eq!(fake.sent.recv_timeout(WAIT).unwrap(), frame);
    assert!(ticket.poll().is_none());
    assert_eq!(snapshot(&fake.session, false).state, SessionState::Running);

    fake.frame(frame.clone());
    fake.frame(CanFrame {
        direction: FrameDirection::TxEcho,
        id: 0x124,
        ..frame.clone()
    });
    release.send(()).unwrap();
    fake.fence();
    assert_eq!(snapshot(&fake.session, false).totals.rx, 1);
    assert!(
        ticket.poll().is_none(),
        "RX and unrelated echoes must not confirm a send"
    );
    fake.frame(CanFrame {
        direction: FrameDirection::TxEcho,
        ..frame
    });
    result(ticket).unwrap();
    fake.fence();
    assert_eq!(snapshot(&fake.session, false).totals.tx, 2);
}

#[test]
fn bus_off_cancels_tx_and_restart_permits_confirmed_send() {
    let fake = Fake::start(SessionConfig::default(), None);
    let frame = parse_frame("123#00").unwrap();
    let pending = fake.session.send(frame.clone()).unwrap();
    fake.sent.recv_timeout(WAIT).unwrap();
    fake.frame(parse_frame("20000240#000000000000FF11").unwrap());
    assert!(matches!(result(pending), Err(XcanError::BusOff)));
    fake.fence();
    let before = snapshot(&fake.session, false);
    assert_eq!(before.state, SessionState::BusOff);
    assert_eq!(before.bus.tx_errors, Some(255));
    assert_eq!(before.bus.rx_errors, Some(17));
    assert_eq!(before.totals.error_frames, 1);
    result(fake.session.restart().unwrap()).unwrap();
    let pending = fake.session.send(frame.clone()).unwrap();
    assert_eq!(fake.sent.recv_timeout(WAIT).unwrap(), frame);
    fake.frame(CanFrame {
        direction: FrameDirection::TxEcho,
        ..frame
    });
    result(pending).unwrap();
    assert_eq!(snapshot(&fake.session, false).state, SessionState::Running);
}

#[test]
fn jcan_drop_and_unplug_are_typed_and_stop_the_bus() {
    let fake = Fake::start(SessionConfig::default(), None);
    let frame = parse_frame("123#1111").unwrap();
    let dropped = fake.session.send(frame.clone()).unwrap();
    fake.sent.recv_timeout(WAIT).unwrap();
    fake.input.send(Input::DropTx(1)).unwrap();
    assert!(matches!(result(dropped), Err(XcanError::JcanTxDropped(1))));
    let unplugged = fake.session.send(frame).unwrap();
    fake.sent.recv_timeout(WAIT).unwrap();
    fake.input.send(Input::Unplug).unwrap();
    assert!(matches!(
        result(unplugged),
        Err(XcanError::Disconnected { .. })
    ));
    let batch = snapshot(&fake.session, false);
    assert_eq!(batch.state, SessionState::Disconnected);
    assert_eq!(batch.totals.jcan_tx_dropped, 1);
    assert_eq!(batch.totals.tx, 0);
    assert!(
        batch
            .events
            .iter()
            .any(|event| matches!(event.error, XcanError::Disconnected { .. }))
    );
    fake.session.close().unwrap();
    assert_eq!(fake.stopped.load(Ordering::Relaxed), 1);
}

#[test]
fn close_joins_worker_even_when_receive_is_always_ready() {
    struct Saturated {
        first_frame: Option<Sender<()>>,
        stopped: Sender<()>,
    }
    impl CanBus for Saturated {
        fn send(&mut self, _: &CanFrame) -> Result<()> {
            unreachable!()
        }
        fn recv(&mut self, _: Duration) -> Result<Option<CanFrame>> {
            if let Some(first) = self.first_frame.take() {
                first.send(()).unwrap();
            }
            Ok(Some(parse_frame("123#08").unwrap()))
        }
        fn stop(&mut self) -> Result<()> {
            self.stopped.send(()).unwrap();
            Ok(())
        }
    }
    let (first_frame, first) = channel();
    let (stopped, stop) = channel();
    let bus = Saturated {
        first_frame: Some(first_frame),
        stopped,
    };
    let session =
        Session::spawn(SessionConfig::default(), move || Ok((None, Box::new(bus)))).unwrap();
    first.recv_timeout(WAIT).unwrap();
    let (joined, join) = channel();
    thread::spawn(move || joined.send(session.close()).unwrap());
    stop.recv_timeout(WAIT).unwrap();
    join.recv_timeout(WAIT).unwrap().unwrap();
}

struct CapturePath(PathBuf);

impl CapturePath {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let index = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self(std::env::temp_dir().join(format!(
            "xcan-capture-{}-{index}-{nanos}",
            std::process::id()
        )))
    }
}

impl Drop for CapturePath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn recordings_flush_and_round_trip_on_stop_and_close() {
    let frames = [
        "123#1122",
        "00000123#R4",
        "123##3AABB",
        "20000240#0000000000000102",
    ]
    .map(|text| parse_frame(text).unwrap());
    for format in [
        CaptureFormat::Csv,
        CaptureFormat::Jsonl,
        CaptureFormat::Candump,
    ] {
        let fake = Fake::start(SessionConfig::default(), None);
        let path = CapturePath::new();
        let recording = fake
            .session
            .start_recording(RecordingConfig {
                path: path.0.clone(),
                format,
                overwrite: false,
            })
            .unwrap();
        result(recording.started).unwrap();
        for frame in &frames {
            fake.frame(frame.clone());
        }
        fake.fence();
        if format == CaptureFormat::Candump {
            fake.session.close().unwrap();
        } else {
            result(fake.session.stop_recording().unwrap()).unwrap();
        }
        assert_eq!(result(recording.finished).unwrap(), 4);
        let capture = fs::read_to_string(&path.0).unwrap();
        let mut lines = capture.lines();
        if format == CaptureFormat::Csv {
            assert_eq!(lines.next(), Some(CSV_HEADER));
        }
        let decoded = lines
            .map(|line| match format {
                CaptureFormat::Csv => parse_csv_line(line).unwrap(),
                CaptureFormat::Jsonl => parse_jsonl_line(line).unwrap(),
                CaptureFormat::Candump => {
                    let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
                    let (secs, micros) = fields[0]
                        .strip_prefix('(')
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap()
                        .split_once('.')
                        .unwrap();
                    assert!(secs.parse::<u64>().unwrap() > 0);
                    assert_eq!(micros.len(), 6);
                    assert!(micros.parse::<u32>().unwrap() < 1_000_000);
                    assert_eq!(fields[1], "can0");
                    parse_frame(fields[2]).unwrap()
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(decoded, frames);
    }
}

#[test]
fn recording_errors_surface_without_overwriting_existing_capture() {
    let fake = Fake::start(SessionConfig::default(), None);
    let path = CapturePath::new();
    fs::write(&path.0, "keep this capture").unwrap();
    let recording = fake
        .session
        .start_recording(RecordingConfig {
            path: path.0.clone(),
            format: CaptureFormat::Csv,
            overwrite: false,
        })
        .unwrap();
    assert!(
        matches!(result(recording.started), Err(XcanError::Recording(e)) if e.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert!(matches!(
        result(recording.finished),
        Err(XcanError::Recording(_))
    ));
    assert_eq!(fs::read_to_string(&path.0).unwrap(), "keep this capture");
    fake.frame(parse_frame("123#").unwrap());
    fake.fence();
    assert_eq!(snapshot(&fake.session, false).totals.rx, 1);
}

#[cfg(target_os = "linux")]
#[test]
fn recording_reports_disk_full_during_flush() {
    let fake = Fake::start(SessionConfig::default(), None);
    let recording = fake
        .session
        .start_recording(RecordingConfig {
            path: "/dev/full".into(),
            format: CaptureFormat::Jsonl,
            overwrite: true,
        })
        .unwrap();
    result(recording.started).unwrap();
    fake.frame(parse_frame("123#00").unwrap());
    fake.fence();
    result(fake.session.stop_recording().unwrap()).unwrap();
    assert!(
        matches!(result(recording.finished), Err(XcanError::Recording(e)) if e.kind() == std::io::ErrorKind::StorageFull)
    );
}

#[test]
fn can_utils_frame_syntax_validates_ids_flags_and_lengths() {
    for frame in [
        "123#1122",
        "00000023#R",
        "1FFFFFFF#R8",
        "123##1AABB",
        "123##2",
        "20000240#0000000000000102",
    ] {
        assert_eq!(format_frame(&parse_frame(frame).unwrap()), frame);
    }
    assert_eq!(format_frame(&parse_frame("123#AA.bb").unwrap()), "123#AABB");
    assert_eq!(
        format_frame(&parse_frame("123##7AABB").unwrap()),
        "123##3AABB"
    );
    for invalid in [
        "800#11",
        "20000000#R",
        "80000000#",
        "12#22",
        "123#0",
        "123#R9",
        "123##",
        "123##8F0",
        "123#AA.",
        "123#001122334455667788",
        "123##0R",
    ] {
        assert!(parse_frame(invalid).is_err(), "{invalid}");
    }
    assert!(validate_tx_frame(&parse_frame("123##0112233445566778899").unwrap()).is_err());
}
