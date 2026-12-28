use std::sync::Mutex;

use clap::error::ErrorKind;
use xcan_core::protocol::control;
use xcan_core::transport::usb_ids;
use xcan_core::{CanFrame, CanState, InjectState};

use super::*;

#[test]
fn flash_accepts_a_path_no_reboot_and_global_serial() {
    let args = Cli::try_parse_from([
        "xcan-tui",
        "flash",
        "a signed file.bin",
        "--no-reboot",
        "--serial-number",
        "ABC1",
    ])
    .unwrap();
    assert_eq!(args.serial_number.as_deref(), Some("ABC1"));
    assert!(
        matches!(args.command, Some(Command::Flash { image, no_reboot: true }) if image == Path::new("a signed file.bin"))
    );
}

#[test]
fn config_set_requires_fields_and_checks_printable_ascii() {
    let args = Cli::try_parse_from([
        "xcan-tui",
        "config",
        "set",
        "--label",
        "",
        "--hw-revision",
        "0",
    ])
    .unwrap();
    let Some(Command::Config {
        command: ConfigCommand::Set(fields),
    }) = args.command
    else {
        panic!("expected config set")
    };
    assert_eq!(fields.hw_revision, Some(0));
    assert_eq!(fields.label.as_deref(), Some(""));
    assert!(fields.serial.is_none());
    let missing = Cli::try_parse_from(["xcan-tui", "config", "set"])
        .err()
        .unwrap();
    assert_eq!(missing.kind(), ErrorKind::MissingRequiredArgument);
    for (flag, value) in [
        ("--serial", "设备"),
        ("--label", "hidden\nline"),
        ("--hw-revision", "256"),
        ("--hw-revision", "+1"),
        ("--hw-revision", "0000"),
        ("--serial", "123456789012345678901"),
    ] {
        assert!(Cli::try_parse_from(["xcan-tui", "config", "set", flag, value]).is_err());
    }
}

#[test]
fn injection_requires_explicit_yes_and_validates_parameters() {
    let missing = Cli::try_parse_from(["xcan-tui", "inject", "--width", "1us"])
        .err()
        .unwrap();
    assert_eq!(missing.kind(), ErrorKind::MissingRequiredArgument);
    assert!(missing.to_string().contains("--yes"));
    let params = Cli::try_parse_from([
        "xcan-tui",
        "inject",
        "--yes",
        "--mode",
        "frame-sync",
        "--width",
        "1us",
        "--delay",
        "10.2bit",
        "--bitrate",
        "1000000",
        "--count",
        "5",
    ])
    .unwrap();
    let Some(Command::Inject(args)) = params.command else {
        panic!("expected inject")
    };
    let request = args.request().unwrap();
    assert_eq!(request.mode, InjectMode::FrameSync);
    assert_eq!(request.width_ns, 1_000);
    assert_eq!(request.delay_ns, 10_200);
    assert_eq!(request.count, 5);

    let invalid = Cli::try_parse_from([
        "xcan-tui", "inject", "--yes", "--width", "1us", "--count", "2",
    ])
    .unwrap();
    let Some(Command::Inject(args)) = invalid.command else {
        panic!("expected inject")
    };
    assert!(args.request().is_err());
}

const CAN_START: u8 = 0xfe;
const CAN_STOP: u8 = 0xff;

struct InjectionBench(Arc<Mutex<Vec<u8>>>);

impl ControlTransport for InjectionBench {
    fn mode(&self) -> DeviceMode {
        DeviceMode::App
    }

    fn serial(&self) -> &'static str {
        "TEST"
    }

    fn control_in(
        &self,
        interface: u8,
        request: u8,
        _: u16,
        length: usize,
        _: Duration,
    ) -> xcan_core::Result<Vec<u8>> {
        assert_eq!(interface, usb_ids::INTERFACE_CONTROL);
        let mut calls = self.0.lock().unwrap();
        calls.push(request);
        let mut reply = vec![0; length];
        match request {
            control::REQ_GET_INFO => {
                reply[0..2].copy_from_slice(&control::PROTOCOL_VERSION.to_le_bytes());
                reply[8..12].copy_from_slice(&xcan_core::AppCapabilities::INJECT.to_le_bytes());
            }
            control::REQ_GET_STATUS => {
                reply[6] = if calls.contains(&CAN_START) {
                    CanState::ErrorActive as u8
                } else {
                    CanState::Stopped as u8
                };
            }
            control::REQ_INJECT_STATUS => {
                reply[0] = if calls.contains(&control::REQ_INJECT_LOCK) {
                    InjectState::Locked as u8
                } else {
                    InjectState::Running as u8
                };
            }
            _ => panic!("unexpected control IN {request:#x}"),
        }
        Ok(reply)
    }

    fn control_out(
        &self,
        interface: u8,
        request: u8,
        _: u16,
        _: &[u8],
        _: Duration,
    ) -> xcan_core::Result<()> {
        assert_eq!(interface, usb_ids::INTERFACE_CONTROL);
        self.0.lock().unwrap().push(request);
        Ok(())
    }
}

impl CanBus for InjectionBench {
    fn send(&mut self, _: &CanFrame) -> xcan_core::Result<()> {
        panic!("inject should not send CAN data frames");
    }

    fn recv(&mut self, _: Duration) -> xcan_core::Result<Option<CanFrame>> {
        panic!("inject should not receive CAN data frames");
    }

    fn stop(&mut self) -> xcan_core::Result<()> {
        self.0.lock().unwrap().push(CAN_STOP);
        Ok(())
    }
}

#[test]
fn inject_can_option_starts_channel_and_stops_it_after_cancel_and_lock() {
    let cli = Cli::try_parse_from([
        "xcan-tui",
        "inject",
        "--yes",
        "--start-can",
        "500000",
        "--sample-point",
        "800",
        "--width",
        "1bit",
    ])
    .unwrap();
    let Some(Command::Inject(args)) = cli.command else {
        panic!("expected inject")
    };
    let request = args.request().unwrap();
    let config = args.can_config().unwrap();
    assert_eq!(request.width_ns, 2_000);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let bench = InjectionBench(Arc::clone(&calls));
    let outcome = inject_on_device(
        &bench,
        &request,
        args.unlock_seconds,
        config,
        |config| {
            assert_eq!(
                config,
                gs_usb::xcan_channel_config(500_000, None, 800, CanModeFlags::default()).unwrap()
            );
            calls.lock().unwrap().push(CAN_START);
            Ok(Box::new(InjectionBench(Arc::clone(&calls))))
        },
        || calls.lock().unwrap().contains(&control::REQ_INJECT_START),
    );
    assert_eq!(
        outcome.unwrap_err().to_string(),
        "fault injection cancelled"
    );
    assert_eq!(
        *calls.lock().unwrap(),
        [
            CAN_START,
            control::REQ_GET_INFO,
            control::REQ_GET_STATUS,
            control::REQ_INJECT_UNLOCK,
            control::REQ_INJECT_START,
            control::REQ_INJECT_LOCK,
            control::REQ_INJECT_STATUS,
            CAN_STOP
        ]
    );
}

#[test]
fn inject_already_cancelled_leaves_can_and_injection_untouched() {
    let bench = InjectionBench(Arc::new(Mutex::new(Vec::new())));
    let request = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 1_000,
        delay_ns: 0,
    };
    let config = gs_usb::xcan_channel_config(500_000, None, 875, CanModeFlags::default()).unwrap();
    let error = inject_on_device(
        &bench,
        &request,
        5,
        Some(config),
        |_| panic!("cancelled task started CAN"),
        || true,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "fault injection cancelled");
    assert_eq!(*bench.0.lock().unwrap(), [] as [u8; 0]);
}

#[test]
fn inject_with_stopped_can_suggests_start_option() {
    let bench = InjectionBench(Arc::new(Mutex::new(Vec::new())));
    let request = InjectStartRequest {
        mode: InjectMode::Immediate,
        count: 1,
        width_ns: 1_000,
        delay_ns: 0,
    };
    let error = inject_on_device(
        &bench,
        &request,
        5,
        None,
        |_| panic!("no CAN start requested"),
        || false,
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("CAN channel is stopped") && error.contains("--start-can"),
        "{error}"
    );
    assert_eq!(
        *bench.0.lock().unwrap(),
        [control::REQ_GET_INFO, control::REQ_GET_STATUS]
    );
}

#[test]
fn can_test_accepts_direction_timing_rate_limit_and_seed() {
    let args = Cli::try_parse_from([
        "xcan-tui",
        "can-test",
        "--count",
        "17",
        "--nominal-bitrate",
        "1000000",
        "--data-bitrate",
        "8000000",
        "--sample-point",
        "800",
        "--rate-limit",
        "0",
        "--direction",
        "jcan-to-xcan",
        "--seed",
        "42",
        "--jcan-serial-number",
        "1234",
    ])
    .unwrap();
    let Some(Command::CanTest(args)) = args.command else {
        panic!("expected can-test")
    };
    assert_eq!(
        (
            args.count,
            args.nominal_bitrate,
            args.data_bitrate,
            args.sample_point
        ),
        (17, 1_000_000, Some(8_000_000), 800)
    );
    assert_eq!((args.rate, args.seed), (0, 42));
    assert!(matches!(args.direction, Direction::JcanToXcan));
    assert_eq!(args.jcan_serial_number.as_deref(), Some("1234"));
    assert!(Cli::try_parse_from(["xcan-tui", "can-test", "--count", "0"]).is_err());
}
