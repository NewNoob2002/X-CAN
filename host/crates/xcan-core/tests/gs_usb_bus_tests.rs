//! `GsUsbBus` against a fake device that follows `module/gs_usb/gs_usb.c`.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use xcan_core::backend::gs_usb_bus::GsUsbBus;
use xcan_core::protocol::gs_usb as wire;
use xcan_core::{
    BulkTransport, CanBus, CanFrame, CanModeFlags, CanState, ControlTransport, DeviceMode,
    FrameDirection, Result, XcanError,
};

const ALL_FEATURES: u32 = 0x3fff;

struct Device {
    feature: u32,
    clock: u32,
    state: CanState,
    /// The requested state and the number of `GET_STATE` polls before it applies.
    pending: Option<(CanState, u32)>,
    ignore_start: bool,
    requests: Vec<u8>,
    start_flags: u32,
    inbound: VecDeque<Vec<u8>>,
    /// Bytes taken by each bulk OUT transfer; 0 times out. Everything is taken once it is empty.
    out_limits: VecDeque<usize>,
    /// Accept no more bulk OUT data once `out_limits` is empty.
    refuse_out: bool,
    out_bytes: Vec<u8>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<Device>>);

impl Fake {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Device {
            feature: ALL_FEATURES,
            clock: wire::XCAN_FDCAN_CLOCK_HZ,
            state: CanState::Stopped,
            pending: None,
            ignore_start: false,
            requests: Vec::new(),
            start_flags: 0,
            inbound: VecDeque::new(),
            out_limits: VecDeque::new(),
            refuse_out: false,
            out_bytes: Vec::new(),
        })))
    }

    fn device(&self) -> MutexGuard<'_, Device> {
        // A bus dropped while a failed test unwinds still talks to the device.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, modes: CanModeFlags) -> Result<GsUsbBus<Self, Self>> {
        let data_rate = modes.fd.then_some(2_000_000);
        let config = wire::xcan_channel_config(500_000, data_rate, 800, modes)?;
        GsUsbBus::start(self.clone(), self.clone(), config)
    }

    /// Queue a classic frame from the device.
    fn push(&self, echo_id: u32, can_id: u32, data: &[u8]) {
        let mut frame = vec![0; wire::FRAME_LEN_CLASSIC];
        frame[..4].copy_from_slice(&echo_id.to_le_bytes());
        frame[4..8].copy_from_slice(&can_id.to_le_bytes());
        frame[8] = data.len() as u8;
        frame[12..12 + data.len()].copy_from_slice(data);
        self.device().inbound.push_back(frame);
    }
}

fn timeout() -> XcanError {
    XcanError::Timeout {
        operation: "fake".into(),
    }
}

impl ControlTransport for Fake {
    fn mode(&self) -> DeviceMode {
        DeviceMode::App
    }

    fn serial(&self) -> &'static str {
        "FAKE"
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        value: u16,
        length: usize,
        _timeout: Duration,
    ) -> Result<Vec<u8>> {
        assert_eq!((interface, value), (0, 0));
        let mut device = self.device();
        let mut reply = vec![0; length];
        match request {
            wire::BREQ_BT_CONST => {
                reply[..4].copy_from_slice(&device.feature.to_le_bytes());
                reply[4..8].copy_from_slice(&device.clock.to_le_bytes());
            }
            wire::BREQ_GET_STATE => {
                match device.pending {
                    Some((state, 0)) => {
                        device.state = state;
                        device.pending = None;
                    }
                    Some((state, polls)) => device.pending = Some((state, polls - 1)),
                    None => {}
                }
                reply[0] = device.state as u8;
            }
            other => panic!("unexpected control IN {other}"),
        }
        Ok(reply)
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        _value: u16,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<()> {
        assert_eq!(interface, 0);
        let mut device = self.device();
        device.requests.push(request);
        if request == wire::BREQ_MODE {
            let (mode, flags) = wire::decode_mode(data)?;
            if mode == wire::MODE_RESET {
                device.pending = Some((CanState::Stopped, 2));
            } else {
                device.start_flags = flags;
                if !device.ignore_start {
                    device.pending = Some((CanState::ErrorActive, 2));
                }
            }
        }
        Ok(())
    }
}

impl BulkTransport for Fake {
    fn bulk_in(&self, buf: &mut [u8], _timeout: Duration) -> Result<usize> {
        let frame = self.device().inbound.pop_front().ok_or_else(timeout)?;
        buf[..frame.len()].copy_from_slice(&frame);
        Ok(frame.len())
    }

    fn bulk_out(&self, data: &[u8], _timeout: Duration) -> Result<usize> {
        let mut device = self.device();
        let default = if device.refuse_out { 0 } else { data.len() };
        let limit = device.out_limits.pop_front().unwrap_or(default);
        if limit == 0 {
            drop(device);
            std::thread::sleep(Duration::from_millis(1));
            return Err(timeout());
        }
        let length = limit.min(data.len());
        device.out_bytes.extend_from_slice(&data[..length]);
        Ok(length)
    }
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

const FD: CanModeFlags = CanModeFlags {
    listen_only: false,
    loopback: false,
    one_shot: false,
    hw_timestamp: false,
    fd: true,
    berr_reporting: false,
};

#[test]
fn start_configures_the_channel_and_discards_old_frames() {
    let fake = Fake::new();
    fake.push(wire::ECHO_ID_RX, 0x111, &[1]);
    let mut bus = fake.open(FD).unwrap();
    assert_eq!(
        fake.device().requests,
        [
            wire::BREQ_HOST_FORMAT,
            wire::BREQ_MODE,
            wire::BREQ_BITTIMING,
            wire::BREQ_DATA_BITTIMING,
            wire::BREQ_MODE
        ]
    );
    assert_eq!(fake.device().start_flags, wire::FEATURE_FD);
    assert_eq!(fake.device().state, CanState::ErrorActive);
    assert!(bus.recv(Duration::ZERO).unwrap().is_none());

    drop(bus);
    let device = fake.device();
    assert!(matches!(device.pending, Some((CanState::Stopped, _))));
}

#[test]
fn start_rejects_unsupported_devices_and_reports_failed_starts() {
    let fake = Fake::new();
    fake.device().feature &= !wire::FEATURE_FD;
    assert!(matches!(fake.open(FD), Err(XcanError::Unsupported(_))));

    let fake = Fake::new();
    fake.device().clock = 80_000_000;
    assert!(matches!(fake.open(FD), Err(XcanError::Unsupported(_))));

    let fake = Fake::new();
    fake.device().ignore_start = true;
    assert!(matches!(fake.open(FD), Err(XcanError::Timeout { .. })));
    // The channel is told to stop again, in case it starts late.
    assert!(matches!(
        fake.device().pending,
        Some((CanState::Stopped, _))
    ));
}

#[test]
fn echoes_return_the_sent_frame_and_free_its_slot() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    let sent = frame(0x123, &[1, 2, 3]);
    bus.send(&sent).unwrap();
    bus.send(&frame(0x124, &[4])).unwrap();
    assert_eq!(fake.device().out_bytes.len(), 2 * wire::FRAME_LEN_CLASSIC);
    assert_eq!(fake.device().out_bytes[20], 1, "second echo_id");

    // An unknown echo is skipped, and a rejected frame is echoed without its contents.
    fake.push(77, 0, &[]);
    fake.push(0, 0, &[]);
    fake.push(wire::ECHO_ID_RX, 0x200, &[9]);
    let echo = bus.recv(Duration::from_secs(1)).unwrap().unwrap();
    let expected = CanFrame {
        direction: FrameDirection::TxEcho,
        ..sent
    };
    assert_eq!(echo, expected);
    let received = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert_eq!(received, frame(0x200, &[9]));

    fake.device().out_bytes.clear();
    bus.send(&frame(0x125, &[])).unwrap();
    assert_eq!(fake.device().out_bytes[0], 0, "echo_id 0 is reused");
}

#[test]
fn send_continues_a_partial_frame_and_keeps_received_frames() {
    let fake = Fake::new();
    let mut bus = fake.open(FD).unwrap();
    fake.device().out_limits = [0, 64, 0].into();
    fake.push(wire::ECHO_ID_RX, 0x200, &[1]);
    fake.push(wire::ECHO_ID_RX, 0x201, &[2]);

    let mut sent = frame(0x123, &(0..64).collect::<Vec<_>>());
    sent.fd = true;
    bus.send(&sent).unwrap();
    let expected = wire::encode_tx_frame(&sent, 0, 0, true, false).unwrap();
    assert_eq!(fake.device().out_bytes, expected);
    for id in [0x200, 0x201] {
        assert_eq!(bus.recv(Duration::ZERO).unwrap().unwrap().id, id);
    }
}

#[test]
fn send_waits_for_a_free_slot() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    for id in 0..10 {
        bus.send(&frame(id, &[])).unwrap();
    }
    let error = bus.send(&frame(10, &[])).unwrap_err();
    assert!(matches!(error, XcanError::Timeout { .. }));

    fake.push(4, 4, &[]);
    fake.device().out_bytes.clear();
    bus.send(&frame(11, &[])).unwrap();
    assert_eq!(fake.device().out_bytes[0], 4);
    assert_eq!(bus.recv(Duration::ZERO).unwrap().unwrap().id, 4);
}

#[test]
fn send_timeouts_free_the_slot_or_stop_a_broken_stream() {
    let fake = Fake::new();
    let mut bus = fake.open(FD).unwrap();
    fake.device().refuse_out = true;
    let error = bus.send(&frame(1, &[])).unwrap_err();
    assert!(matches!(error, XcanError::Timeout { .. }));
    fake.device().refuse_out = false;
    bus.send(&frame(2, &[])).unwrap();
    assert_eq!(fake.device().out_bytes[0], 0, "echo_id 0 is reused");

    fake.device().out_limits = [64].into();
    fake.device().refuse_out = true;
    let error = bus.send(&frame(3, &[])).unwrap_err();
    assert!(matches!(error, XcanError::Protocol(_)));
    let error = bus.recv(Duration::ZERO).unwrap_err();
    assert!(matches!(error, XcanError::Io(error) if error.kind() == io::ErrorKind::NotConnected));
}

#[test]
fn bus_off_blocks_sending_until_restart() {
    let fake = Fake::new();
    let mut bus = fake.open(CanModeFlags::default()).unwrap();
    bus.send(&frame(1, &[])).unwrap();
    fake.device().state = CanState::BusOff;
    fake.push(wire::ECHO_ID_RX, wire::CAN_ERR_FLAG | 0x40, &[0; 8]);
    let error = bus.recv(Duration::ZERO).unwrap().unwrap();
    assert_eq!(error.direction, FrameDirection::Error);

    let error = bus.send(&frame(2, &[])).unwrap_err();
    assert!(matches!(error, XcanError::Io(error) if error.kind() == io::ErrorKind::NetworkDown));

    bus.restart().unwrap();
    fake.device().out_bytes.clear();
    bus.send(&frame(3, &[])).unwrap();
    assert_eq!(fake.device().out_bytes[0], 0, "the lost frame left no slot");
}

#[test]
fn listen_only_and_stopped_buses_refuse_to_send() {
    let fake = Fake::new();
    let listen_only = CanModeFlags {
        listen_only: true,
        ..CanModeFlags::default()
    };
    let mut bus = fake.open(listen_only).unwrap();
    let error = bus.send(&frame(1, &[])).unwrap_err();
    assert!(matches!(error, XcanError::InvalidArgument(_)));

    bus.stop().unwrap();
    let error = bus.send(&frame(1, &[])).unwrap_err();
    assert!(matches!(error, XcanError::Io(error) if error.kind() == io::ErrorKind::NotConnected));
    assert_eq!(fake.device().out_bytes, []);
}
