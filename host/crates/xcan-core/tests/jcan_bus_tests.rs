//! JCAN codec and `JcanBus` against a fake device that behaves like the real adapter.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use xcan_core::backend::jcan_bus::JcanBus;
use xcan_core::protocol::jcan::{self, Event, EventDecoder};
use xcan_core::{
    BulkTransport, CanBus, CanFrame, CanModeFlags, CanState, FrameDirection, Result, XcanError,
};

/// Event messages captured from a device.
const CLASSIC: &str = "4a0501ff0d00ffaa03230100000000a1a2a399";
const EXTENDED: &str = "4a0501ff1200ffaa88785634120000010203040506070877";
const REMOTE: &str = "4a0501ff0a00ffaa20ff070000000047";
const FD: &str = "4a0501ff1600ffaa19010000000000000102030405060708090a0bed";
const ONE_DONE: &str = "4a0501ff0500ffb001002e";

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for byte in data {
        crc ^= byte;
        for _ in 0..8 {
            let carry = crc & 0x80 != 0;
            crc <<= 1;
            if carry {
                crc ^= 7;
            }
        }
    }
    crc
}

/// Wrap a record without its CRC into an event message.
fn message(record: &[u8]) -> Vec<u8> {
    let mut out = vec![0x4a, 5, 1, 0xff, record.len() as u8 + 1, 0];
    out.extend_from_slice(record);
    out.push(crc8(record));
    out
}

fn frame(id: u32, data: &[u8]) -> CanFrame {
    CanFrame {
        id,
        extended: false,
        rtr: false,
        error: false,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: None,
        data: data.to_vec(),
    }
}

#[test]
fn decodes_captured_events() {
    let stream = [CLASSIC, EXTENDED, REMOTE, FD, ONE_DONE].concat();
    let events = EventDecoder::default().feed(&hex(&stream));
    let expected = [
        Event::Frame(frame(0x123, &[0xa1, 0xa2, 0xa3])),
        Event::Frame(CanFrame {
            extended: true,
            ..frame(0x1234_5678, &[1, 2, 3, 4, 5, 6, 7, 8])
        }),
        Event::Frame(CanFrame {
            rtr: true,
            ..frame(0x7ff, &[])
        }),
        Event::Frame(CanFrame {
            fd: true,
            ..frame(1, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11])
        }),
        Event::TxDone(1),
    ];
    assert_eq!(events, expected);
}

#[test]
fn decodes_state_records() {
    let mut decoder = EventDecoder::default();
    let mut event = |record: &[u8]| decoder.feed(&message(record));
    assert_eq!(
        event(&[0xff, 0xab, 136, 7]),
        [Event::Counters { tx: 136, rx: 7 }]
    );
    assert_eq!(event(&[0xff, 0xac, 3]), [Event::BusError(3)]);
    assert_eq!(event(&[0xff, 0xad, 7]), [Event::Status(7)]);
    assert_eq!(
        event(&[0xff, 0xae, 1, 1, 2, 0, 0x10, 0x27]),
        [Event::Stats {
            tx: 257,
            rx: 2,
            load: 10_000
        }]
    );
}

#[test]
fn reassembles_split_messages_and_records() {
    // One record spread over two messages, delivered byte by byte.
    let record = &hex(FD)[6..];
    let mut stream = Vec::new();
    for part in [&record[..5], &record[5..]] {
        stream.extend_from_slice(&[0x4a, 5, 1, 0xff, part.len() as u8, 0]);
        stream.extend_from_slice(part);
    }
    let mut decoder = EventDecoder::default();
    let events: Vec<_> = stream
        .iter()
        .flat_map(|byte| decoder.feed(std::slice::from_ref(byte)))
        .collect();
    assert_eq!(events, EventDecoder::default().feed(&hex(FD)));
    assert_eq!(events.len(), 1);
}

#[test]
fn resynchronizes_after_damage() {
    let mut damaged = hex(CLASSIC);
    damaged[16] ^= 1;
    let mut stream = vec![0x4a, 0x00];
    stream.extend(damaged);
    stream.extend(hex(EXTENDED));
    stream.extend(hex(CLASSIC));
    let events = EventDecoder::default().feed(&stream);
    let [Event::Frame(first), Event::Frame(second)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(first.overflow && first.id == 0x1234_5678);
    assert!(!second.overflow);
}

#[test]
fn encodes_frames() {
    let mut sent = frame(0x1234_5678, &[1; 12]);
    (sent.extended, sent.fd, sent.brs) = (true, true, true);
    let wire = jcan::encode_frame(&sent, true).unwrap();
    assert_eq!(wire[..10], [1, 0, 1, 1, 0x78, 0x56, 0x34, 0x12, 12, 1]);
    assert_eq!(wire[21..], [0; 52]);
    assert!(jcan::encode_frame(&sent, false).is_err());

    sent.esi = true;
    assert!(matches!(
        jcan::encode_frame(&sent, true),
        Err(XcanError::Unsupported(_))
    ));
    assert!(jcan::encode_frame(&frame(0x800, &[]), true).is_err());
    assert!(jcan::encode_frame(&frame(1, &[0; 9]), true).is_err());
}

#[test]
fn configures_for_the_jcan_clock() {
    let modes = CanModeFlags {
        fd: true,
        ..CanModeFlags::default()
    };
    let config = jcan::channel_config(500_000, Some(2_000_000), 800, modes).unwrap();
    assert_eq!(
        jcan::encode_bit_timing(&config.nominal),
        [1, 0, 1, 0, 24, 0, 191, 0, 48, 0]
    );
    // 47 bits of a frame without data, 12 of them stuffed in the worst case at most.
    let time = jcan::max_frame_ns(&frame(0, &[]), &config);
    assert!((94_000..=112_000).contains(&time), "{time}");

    let refused = [
        CanModeFlags {
            one_shot: true,
            ..modes
        },
        CanModeFlags {
            hw_timestamp: true,
            ..modes
        },
        CanModeFlags {
            listen_only: true,
            loopback: true,
            ..modes
        },
        CanModeFlags::default(),
    ];
    for modes in refused {
        assert!(jcan::channel_config(500_000, Some(2_000_000), 800, modes).is_err());
    }
}

#[derive(Default)]
struct Device {
    params: BTreeMap<String, Vec<u8>>,
    writes: Vec<String>,
    /// CAN commands other than sending, with their payload.
    commands: Vec<(u8, Vec<u8>)>,
    sent: Vec<Vec<u8>>,
    /// Report each frame as sent at once.
    acknowledge: bool,
    reject: bool,
    replies: VecDeque<Vec<u8>>,
    events: VecDeque<Vec<u8>>,
    event_on_wait: Option<Vec<u8>>,
}

#[derive(Clone)]
struct Fake {
    device: Arc<Mutex<Device>>,
    events: bool,
}

impl Fake {
    fn new() -> Self {
        let params = [
            (jcan::PARAM_NOMINAL_TIMING, vec![0; 10]),
            (jcan::PARAM_DATA_TIMING, vec![0; 10]),
            (jcan::PARAM_FD_STANDARD, vec![0]),
            (jcan::PARAM_TERMINATION, vec![0]),
            (jcan::PARAM_BUS_OFF_RECOVERY, vec![1]),
            (jcan::PARAM_RETRANSMIT, vec![1]),
        ];
        let device = Device {
            params: params.map(|(name, value)| (name.into(), value)).into(),
            acknowledge: true,
            ..Device::default()
        };
        Self {
            device: Arc::new(Mutex::new(device)),
            events: false,
        }
    }

    fn device(&self) -> MutexGuard<'_, Device> {
        // A bus dropped while a failed test unwinds still talks to the device.
        self.device.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, modes: CanModeFlags) -> Result<JcanBus<Self>> {
        let data_rate = modes.fd.then_some(2_000_000);
        let config = jcan::channel_config(500_000, data_rate, 800, modes)?;
        let events = Self {
            events: true,
            ..self.clone()
        };
        JcanBus::start(self.clone(), events, config, true)
    }

    fn event(&self, record: &[u8]) {
        self.device().events.push_back(message(record));
    }
}

impl BulkTransport for Fake {
    fn bulk_in(&self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        let mut device = self.device();
        if self.events
            && device.events.is_empty()
            && !timeout.is_zero()
            && let Some(event) = device.event_on_wait.take()
        {
            device.events.push_back(event);
        }
        let queue = if self.events {
            &mut device.events
        } else {
            &mut device.replies
        };
        let Some(data) = queue.pop_front() else {
            drop(device);
            std::thread::sleep(timeout);
            return Err(XcanError::Timeout {
                operation: "fake".into(),
            });
        };
        buf[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }

    fn bulk_out(&self, data: &[u8], _timeout: Duration) -> Result<usize> {
        assert!(!self.events, "events are never written");
        assert_eq!((data[0], data[2]), (0x4a, 0));
        let (module, command, payload) = (data[1], data[3], &data[6..]);
        assert_eq!(
            usize::from(data[4]) | usize::from(data[5]) << 8,
            payload.len()
        );
        let mut guard = self.device();
        let device = &mut *guard;
        let mut reply = vec![u8::from(!device.reject)];
        if module == jcan::MODULE_PARAM {
            let end = payload.iter().position(|&byte| byte == 0).unwrap();
            let name = String::from_utf8(payload[..end].to_vec()).unwrap();
            let value = device.params.get_mut(&name).expect("known parameter");
            if command == jcan::PARAM_SET {
                *value = payload[end + 1..].to_vec();
                device.writes.push(name);
            } else {
                reply.extend([1, 0, 0, 1, value.len() as u8, 0, name.len() as u8, 0]);
                reply.extend([0; 8]);
                reply.extend_from_slice(value);
                reply.extend_from_slice(payload);
            }
        } else if command == jcan::CAN_SEND {
            device.sent.push(payload.to_vec());
            if device.acknowledge {
                device.events.push_back(hex(ONE_DONE));
            }
        } else {
            device.commands.push((command, payload.to_vec()));
        }
        let mut out = vec![0x4a, module, 1, command, reply.len() as u8, 0];
        out.extend(reply);
        device.replies.push_back(out);
        Ok(data.len())
    }
}

fn is_network_down(error: &XcanError) -> bool {
    matches!(error, XcanError::Io(error) if error.kind() == io::ErrorKind::NetworkDown)
}

#[test]
fn writes_only_changed_settings() {
    let fake = Fake::new();
    let modes = CanModeFlags {
        fd: true,
        ..CanModeFlags::default()
    };
    drop(fake.open(modes).unwrap());
    let expected = [
        jcan::PARAM_NOMINAL_TIMING,
        jcan::PARAM_DATA_TIMING,
        jcan::PARAM_TERMINATION,
        jcan::PARAM_BUS_OFF_RECOVERY,
    ];
    assert_eq!(std::mem::take(&mut fake.device().writes), expected);

    drop(fake.open(modes).unwrap());
    assert_eq!(fake.device().writes, Vec::<String>::new());
}

#[test]
fn selects_the_mode_and_stops_on_drop() {
    let listen_only = CanModeFlags {
        listen_only: true,
        ..CanModeFlags::default()
    };
    let loopback = CanModeFlags {
        loopback: true,
        ..CanModeFlags::default()
    };
    for (modes, code) in [
        (CanModeFlags::default(), jcan::MODE_NORMAL),
        (listen_only, jcan::MODE_SILENT),
        (loopback, jcan::MODE_SILENT_LOOPBACK),
    ] {
        let fake = Fake::new();
        let mut bus = fake.open(modes).unwrap();
        assert_eq!(
            fake.device().commands.last(),
            Some(&(jcan::CAN_START, vec![code]))
        );
        assert_eq!(bus.send(&frame(1, &[])).is_err(), modes.listen_only);
        drop(bus);
        assert_eq!(
            fake.device().commands.last(),
            Some(&(jcan::CAN_STOP, vec![]))
        );
    }
}

#[test]
fn reports_a_rejected_command_and_ignores_stale_replies() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device()
        .replies
        .push_back(vec![0x4a, 5, 1, jcan::CAN_STOP, 1, 0, 1]);
    bus.send(&frame(1, &[])).unwrap();
    fake.device().reject = true;
    assert!(matches!(
        bus.send(&frame(1, &[])),
        Err(XcanError::Protocol(_))
    ));
}

#[test]
fn echoes_sent_frames_and_delivers_received_ones() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    bus.send(&frame(0x55, &[1, 2])).unwrap();
    fake.device().events.push_back(hex(CLASSIC));

    let echo = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert_eq!((echo.id, echo.direction), (0x55, FrameDirection::TxEcho));
    let received = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert_eq!(received, frame(0x123, &[0xa1, 0xa2, 0xa3]));
    assert_eq!(bus.recv(Duration::ZERO).unwrap(), None);
}

#[test]
fn oversized_receipt_does_not_confirm_any_frame_and_requires_restart() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device().acknowledge = false;
    assert!(bus.try_send(&frame(1, &[])).unwrap());
    fake.event(&[0xff, 0xb0, 2, 0]);
    assert!(matches!(
        bus.recv(Duration::ZERO),
        Err(XcanError::TxUndrained)
    ));
    assert_eq!(bus.recv(Duration::ZERO).unwrap(), None);
    assert!(matches!(
        bus.try_send(&frame(2, &[])),
        Err(XcanError::TxUndrained)
    ));
    assert_eq!(fake.device().sent.len(), 1);

    bus.restart().unwrap();
    fake.device().acknowledge = true;
    assert!(bus.try_send(&frame(2, &[])).unwrap());
    let echo = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert_eq!((echo.id, echo.direction), (2, FrameDirection::TxEcho));
}

#[test]
fn never_overfills_the_queue_without_acknowledgement() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device().acknowledge = false;
    for id in 0..3 {
        bus.send(&frame(id, &[])).unwrap();
    }
    fake.event(&[0xff, 0xac, 3]);
    assert!(matches!(
        bus.send(&frame(3, &[])),
        Err(XcanError::Timeout { .. })
    ));
    assert_eq!(fake.device().sent.len(), 3);

    // The frames are still being repeated, so nothing was dropped.
    assert_eq!(bus.recv(Duration::ZERO).unwrap(), None);
    // A node appears: all three go out and there is room again.
    fake.event(&[0xff, 0xb0, 3, 0]);
    bus.send(&frame(4, &[])).unwrap();
}

#[test]
fn try_send_yields_at_full_queue_and_resumes_after_a_report() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device().acknowledge = false;
    for id in 0..3 {
        assert!(bus.try_send(&frame(id, &[])).unwrap());
    }
    fake.device().events.push_back(hex(CLASSIC));
    assert!(!bus.try_send(&frame(3, &[])).unwrap());
    assert_eq!(fake.device().sent.len(), 3);
    assert_eq!(
        bus.recv(Duration::ZERO).unwrap(),
        Some(frame(0x123, &[0xa1, 0xa2, 0xa3]))
    );

    fake.event(&[0xff, 0xb0, 3, 0]);
    assert!(bus.try_send(&frame(3, &[])).unwrap());
    assert_eq!(fake.device().sent.len(), 4);
}

#[test]
fn try_send_does_not_fill_the_physical_queue_while_a_peer_is_active() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device().acknowledge = false;
    assert!(bus.try_send(&frame(1, &[])).unwrap());
    fake.device().events.push_back(hex(CLASSIC));
    assert!(!bus.try_send(&frame(2, &[])).unwrap());
    assert_eq!(fake.device().sent.len(), 1);
    fake.device().events.push_back(hex(ONE_DONE));
    assert!(bus.try_send(&frame(2, &[])).unwrap());
}

#[test]
fn recent_peer_traffic_requires_an_empty_estimate_beyond_three_in_flight() {
    for peer_traffic in [false, true] {
        let fake = Fake::new();
        let modes = CanModeFlags {
            fd: true,
            ..CanModeFlags::default()
        };
        // A slow nominal bitrate leaves a long non-BRS frame in the estimate during the test.
        let config = jcan::channel_config(50_000, Some(2_000_000), 800, modes).unwrap();
        let events = Fake {
            events: true,
            ..fake.clone()
        };
        let mut bus = JcanBus::start(fake.clone(), events, config, true).unwrap();
        bus.send(&frame(1, &[])).unwrap();
        fake.device().acknowledge = false;
        bus.send(&frame(2, &[])).unwrap();
        bus.send(&frame(3, &[])).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        bus.send(&CanFrame {
            fd: true,
            ..frame(4, &[0; 64])
        })
        .unwrap();
        if peer_traffic {
            fake.device().events.push_back(hex(CLASSIC));
        }
        fake.device().event_on_wait = Some(hex(ONE_DONE));

        // Three sends are unreported, but only the last is still in the queue estimate.
        bus.send(&frame(5, &[])).unwrap();
        let device = fake.device();
        assert_eq!(device.sent.len(), 5);
        assert_eq!(device.event_on_wait.is_none(), peer_traffic);
    }
}

#[test]
fn reports_dropped_frames_once() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.device().acknowledge = false;
    bus.send(&frame(1, &[])).unwrap();
    bus.send(&frame(2, &[])).unwrap();
    fake.event(&[0xff, 0xb0, 1, 0]);
    assert_eq!(bus.recv(Duration::ZERO).unwrap().unwrap().id, 1);
    std::thread::sleep(Duration::from_millis(350));
    assert!(matches!(
        bus.recv(Duration::ZERO),
        Err(XcanError::JcanTxDropped(1))
    ));
    assert_eq!(bus.recv(Duration::ZERO).unwrap(), None);
}

#[test]
fn stops_sending_in_bus_off_until_restarted() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    fake.event(&[0xff, 0xab, 248, 0]);
    fake.event(&[0xff, 0xad, 7]);
    let error = bus.send(&frame(1, &[])).unwrap_err();
    assert!(is_network_down(&error), "{error}");
    assert_eq!(bus.state(), (CanState::BusOff, 248, 0));
    let report = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert!(report.error && report.id & 0x40 != 0);
    assert_eq!(report.data[6], 248);

    bus.restart().unwrap();
    assert_eq!(bus.state(), (CanState::ErrorActive, 0, 0));
    bus.send(&frame(1, &[])).unwrap();
}

#[test]
fn reports_bus_errors_only_on_request() {
    for berr_reporting in [false, true] {
        let fake = Fake::new();
        let mut bus = fake
            .open(CanModeFlags {
                berr_reporting,
                ..CanModeFlags::default()
            })
            .unwrap();
        fake.event(&[0xff, 0xac, 1]);
        let report = bus.recv(Duration::ZERO).unwrap();
        assert_eq!(report.is_some(), berr_reporting);
        if let Some(report) = report {
            assert_eq!((report.id, report.data[2]), (0x88, 0x04));
            assert_eq!(bus.status().unwrap().tx_errors, None);
        }
    }
}
