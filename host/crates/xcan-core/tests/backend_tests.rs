use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use xcan_core::backend::nusb_usb::{select_device, wait_for_reenumeration};
use xcan_core::{
    ControlTransport, DeviceDescriptor, DeviceDiscovery, DeviceMode, Result, XcanError,
};

fn device(serial: &str, mode: DeviceMode) -> DeviceDescriptor {
    DeviceDescriptor {
        serial: serial.into(),
        mode,
        bus_id: "test-bus".into(),
        device_address: 1,
    }
}

#[test]
fn selection_reports_empty_list() {
    for serial in [None, Some("A0")] {
        assert!(matches!(
            select_device(&[], serial),
            Err(XcanError::NotFound(_))
        ));
    }
}

#[test]
fn selection_returns_the_only_device_without_a_serial() {
    let app = device("A0", DeviceMode::App);
    assert_eq!(
        select_device(std::slice::from_ref(&app), None).unwrap(),
        app
    );
}

#[test]
fn selection_lists_devices_when_ambiguous() {
    let devices = [
        device("A0", DeviceMode::App),
        device("B1", DeviceMode::Boot),
    ];
    let Err(XcanError::AmbiguousDevice(available)) = select_device(&devices, None) else {
        panic!("expected ambiguous selection");
    };
    assert!(available.contains("A0 (App)"));
    assert!(available.contains("B1 (Boot)"));
}

#[test]
fn selection_matches_uid_without_regard_to_case() {
    let devices = [
        device("A0", DeviceMode::App),
        device("B1", DeviceMode::Boot),
    ];
    assert_eq!(select_device(&devices, Some("b1")).unwrap(), devices[1]);
}

#[test]
fn selection_lists_devices_when_uid_is_missing() {
    let devices = [
        device("A0", DeviceMode::App),
        device("B1", DeviceMode::Boot),
    ];
    let Err(XcanError::NotFound(detail)) = select_device(&devices, Some("C2")) else {
        panic!("expected missing UID");
    };
    assert!(detail.contains("C2"));
    assert!(detail.contains("A0 (App)"));
    assert!(detail.contains("B1 (Boot)"));
}

struct BootDiscovery(Mutex<VecDeque<Result<Vec<DeviceDescriptor>>>>);

impl DeviceDiscovery for BootDiscovery {
    fn scan(&self, modes: &[DeviceMode]) -> Result<Vec<DeviceDescriptor>> {
        assert_eq!(modes, &[DeviceMode::Boot]);
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    fn open_control(&self, _: &str, _: DeviceMode) -> Result<Box<dyn ControlTransport>> {
        panic!("re-enumeration should only scan");
    }
}

const POLL: Duration = Duration::from_millis(1);

#[test]
fn reenumeration_waits_for_the_target_uid_and_mode() {
    let target = device("A0", DeviceMode::Boot);
    let discovery = BootDiscovery(Mutex::new(VecDeque::from([
        Ok(vec![
            device("B1", DeviceMode::Boot),
            device("A0", DeviceMode::App),
        ]),
        Ok(vec![target.clone()]),
    ])));
    let found = wait_for_reenumeration(
        &discovery,
        "a0",
        DeviceMode::Boot,
        Duration::from_secs(1),
        POLL,
    );
    assert_eq!(found.unwrap(), target);
}

#[test]
fn reenumeration_retries_after_a_scan_error() {
    let target = device("A0", DeviceMode::Boot);
    let discovery = BootDiscovery(Mutex::new(VecDeque::from([
        Err(XcanError::Disconnected {
            operation: "scanning".into(),
        }),
        Ok(vec![target.clone()]),
    ])));
    let found = wait_for_reenumeration(
        &discovery,
        "A0",
        DeviceMode::Boot,
        Duration::from_secs(1),
        POLL,
    );
    assert_eq!(found.unwrap(), target);
}

#[test]
fn reenumeration_times_out_without_the_target() {
    let discovery = BootDiscovery(Mutex::new(VecDeque::from([Ok(vec![device(
        "B1",
        DeviceMode::Boot,
    )])])));
    let found = wait_for_reenumeration(
        &discovery,
        "A0",
        DeviceMode::Boot,
        Duration::from_millis(5),
        POLL,
    );
    assert!(
        matches!(found, Err(XcanError::Timeout { operation }) if operation.contains("A0") && operation.contains("Boot"))
    );
}

#[cfg(target_os = "linux")]
mod socketcan {
    use ::socketcan::{CanAnyFrame, EmbeddedFrame, Frame};
    use xcan_core::backend::socketcan_bus::{from_socketcan_frame, to_socketcan_frame};
    use xcan_core::{CanFrame, FrameDirection, XcanError};

    fn frame(id: u32, data: Vec<u8>) -> CanFrame {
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
            data,
        }
    }

    #[test]
    fn classic_standard_frame_round_trip() {
        let frame = frame(0x7ff, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        let raw = to_socketcan_frame(&frame).unwrap();
        assert!(matches!(raw, CanAnyFrame::Normal(_)));
        assert!(!raw.is_extended());
        assert_eq!(raw.raw_id(), 0x7ff);
        assert_eq!(raw.data(), &frame.data);
        assert_eq!(from_socketcan_frame(&raw), frame);
    }

    #[test]
    fn extended_frame_round_trip_even_with_a_short_id() {
        for id in [0x42, 0x1fff_ffff] {
            let mut frame = frame(id, vec![7, 5, 3]);
            frame.extended = true;
            let raw = to_socketcan_frame(&frame).unwrap();
            assert!(raw.is_extended());
            assert_eq!(raw.raw_id(), id);
            assert_eq!(from_socketcan_frame(&raw), frame);
        }
    }

    #[test]
    fn remote_frame_round_trip_preserves_dlc_without_payload() {
        let mut frame = frame(0x123, vec![0; 6]);
        frame.extended = true;
        frame.rtr = true;
        let raw = to_socketcan_frame(&frame).unwrap();
        assert!(matches!(raw, CanAnyFrame::Remote(_)));
        assert_eq!(raw.dlc(), 6);
        assert_eq!(raw.data(), []);
        assert_eq!(from_socketcan_frame(&raw), frame);
    }

    #[test]
    fn error_frame_round_trip_preserves_the_full_error_mask() {
        let mut frame = frame(0x10_0010, vec![8, 7, 6, 5, 4, 3, 2, 1]);
        frame.error = true;
        frame.direction = FrameDirection::Error;
        let raw = to_socketcan_frame(&frame).unwrap();
        let CanAnyFrame::Error(error) = raw else {
            panic!("expected error frame");
        };
        assert_eq!(error.error_bits(), frame.id);
        assert_eq!(error.data(), &frame.data);
        assert_eq!(from_socketcan_frame(&raw), frame);
    }

    #[test]
    fn fd_frame_round_trip_preserves_64_bytes_and_flags() {
        for (brs, esi) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut frame = frame(0x1ab_cdef, (0..64).collect());
            frame.extended = true;
            frame.fd = true;
            frame.brs = brs;
            frame.esi = esi;
            let raw = to_socketcan_frame(&frame).unwrap();
            let CanAnyFrame::Fd(fd) = raw else {
                panic!("expected FD frame");
            };
            assert_eq!((fd.is_brs(), fd.is_esi()), (brs, esi));
            assert_eq!(fd.data(), &frame.data);
            assert_eq!(from_socketcan_frame(&raw), frame);
        }
    }

    #[test]
    fn fd_frame_padding_preserves_the_original_payload_prefix() {
        let mut frame = frame(0x123, vec![0x31; 9]);
        frame.fd = true;
        let raw = to_socketcan_frame(&frame).unwrap();
        assert_eq!(
            raw.data(),
            &[
                0x31, 0x31, 0x31, 0x31, 0x31, 0x31, 0x31, 0x31, 0x31, 0, 0, 0
            ]
        );
    }

    #[test]
    fn conversion_rejects_out_of_range_ids_lengths_and_flags() {
        let mut fd_remote = frame(0x123, Vec::new());
        fd_remote.fd = true;
        fd_remote.rtr = true;
        for frame in [
            frame(0x800, Vec::new()),
            frame(0x123, vec![0; 9]),
            fd_remote,
        ] {
            assert!(matches!(
                to_socketcan_frame(&frame),
                Err(XcanError::InvalidArgument(_))
            ));
        }
    }
}
