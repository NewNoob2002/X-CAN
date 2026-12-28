use clap::error::ErrorKind;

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
        matches!(args.command, Command::Flash { image, no_reboot: true } if image == Path::new("a signed file.bin"))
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
    let Command::Config {
        command: ConfigCommand::Set(fields),
    } = args.command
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
    let Command::Inject(args) = params.command else {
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
    let Command::Inject(args) = invalid.command else {
        panic!("expected inject")
    };
    assert!(args.request().is_err());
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
    let Command::CanTest(args) = args.command else {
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
