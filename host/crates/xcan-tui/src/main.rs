//! Command-line CAN capture, transmission, maintenance, and bench tests for X-CAN.

mod traffic;
mod ui;

use std::error::Error;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use xcan_core::backend::nusb_usb::{NusbDiscovery, select_device};
use xcan_core::can_test::{
    AdapterReport, CanTestOptions, DirectionReport, TestDirection, run_can_test,
};
use xcan_core::maintenance::{self, ConfigPatch, DEVICE_MODES};
use xcan_core::protocol::boot::{APP_CAPACITY, BootClient, CFG_LABEL_MAX_LEN, CFG_SERIAL_MAX_LEN};
use xcan_core::protocol::control::{
    COUNT_MAX, ControlClient, DELAY_MAX_NS, UNLOCK_MAX_S, WIDTH_MAX_NS, WIDTH_MIN_NS,
    encode_inject_start, parse_duration_ns,
};
use xcan_core::protocol::{gs_usb, jcan};
use xcan_core::{
    AppInfo, BootConfig, CanBus, CanChannelConfig, CanModeFlags, ControlTransport, DeviceDiscovery,
    DeviceMode, InjectMode, InjectStartRequest, InjectStatus, XcanError,
};

type CliResult<T = ()> = Result<T, Box<dyn Error>>;

#[derive(Parser)]
#[command(version, about = "X-CAN CAN bus analysis and maintenance")]
struct Cli {
    /// Select X-CAN by USB chip UID (see info).
    #[arg(long, global = true)]
    serial_number: Option<String>,
    /// Interactive UI language (auto uses the system locale).
    #[arg(long, value_enum, default_value = "auto")]
    lang: ui::i18n::LangArg,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List devices and show App or Boot status.
    Info,
    /// Switch from App to Boot.
    Boot,
    /// Start the installed App from Boot.
    Reboot,
    /// Upload and verify a signed App image.
    Flash {
        image: PathBuf,
        /// Stay in Boot after a successful flash.
        #[arg(long)]
        no_reboot: bool,
    },
    /// Read or write product configuration in Boot mode.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Inject errors into a running CAN test bus.
    Inject(InjectArgs),
    /// Exchange and verify random frames between X-CAN and JCAN on a test bus.
    CanTest(CanTestArgs),
    /// List selectable CAN sources.
    Sources,
    /// Capture CAN frames to standard output or a file.
    Dump(traffic::DumpArgs),
    /// Send CAN frames and wait for transmit confirmation.
    #[command(long_about = "Send CAN frames and wait for transmit confirmation.\n\n\
        SocketCAN confirmation uses kernel echo and is weaker than direct USB confirmation. \
        Physical interfaces require driver echo (IFF_ECHO). Virtual vcan and vxcan are supported. \
        One-shot, controller loopback and listen-only modes are unsupported for SocketCAN sending.")]
    Send(traffic::SendArgs),
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Read product configuration.
    Show,
    /// Update the supplied fields and verify the result by readback.
    Set(ConfigArgs),
}

#[derive(Args)]
#[group(required = true, multiple = true)]
struct ConfigArgs {
    #[arg(long, value_parser = parse_hw_revision)]
    hw_revision: Option<u8>,
    /// Product serial (up to 20 printable ASCII bytes).
    #[arg(long, value_parser = parse_config_text::<CFG_SERIAL_MAX_LEN>)]
    serial: Option<String>,
    /// Product label (up to 24 printable ASCII bytes).
    #[arg(long, value_parser = parse_config_text::<CFG_LABEL_MAX_LEN>)]
    label: Option<String>,
}

fn parse_hw_revision(text: &str) -> Result<u8, &'static str> {
    const ERROR: &str = "expected a decimal hardware revision from 0 to 255";
    if !(1..=3).contains(&text.len()) || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ERROR);
    }
    text.parse().map_err(|_| ERROR)
}

fn parse_config_text<const LIMIT: usize>(text: &str) -> Result<String, String> {
    if text.len() <= LIMIT && text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        Ok(text.to_owned())
    } else {
        Err(format!("expected at most {LIMIT} printable ASCII bytes"))
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum InjectionMode {
    Immediate,
    FrameSync,
}

#[derive(Args)]
struct InjectArgs {
    /// Confirm that the test may disrupt bus communication.
    #[arg(long, required = true)]
    yes: bool,
    #[arg(long, value_enum, default_value = "immediate")]
    mode: InjectionMode,
    /// Pulse width, e.g. 2500ns, 2.5us, or 1bit.
    #[arg(long)]
    width: String,
    /// Delay from the start of a frame in frame-sync mode.
    #[arg(long, default_value = "0ns")]
    delay: String,
    /// Nominal bitrate in bit/s for durations specified in bit units on an already running bus.
    #[arg(long, conflicts_with = "start_can", value_parser = clap::value_parser!(u32).range(1..))]
    bitrate: Option<u32>,
    /// Start CAN for this task at the specified nominal bitrate in bit/s.
    #[arg(long, value_name = "BITRATE", value_parser = clap::value_parser!(u32).range(1..))]
    start_can: Option<u32>,
    /// Target sample point in permille when starting CAN (defaults to 875).
    #[arg(long, requires = "start_can", value_parser = clap::value_parser!(u16).range(1..1000))]
    sample_point: Option<u16>,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u16).range(1..=i64::from(COUNT_MAX)))]
    count: u16,
    /// Unlock duration in seconds.
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u16).range(1..=i64::from(UNLOCK_MAX_S)))]
    unlock_seconds: u16,
}

impl InjectArgs {
    fn request(&self) -> xcan_core::Result<InjectStartRequest> {
        if !self.yes {
            return Err(XcanError::InvalidArgument("inject requires --yes".into()));
        }
        let bitrate = self.start_can.or(self.bitrate);
        let request = InjectStartRequest {
            mode: match self.mode {
                InjectionMode::Immediate => InjectMode::Immediate,
                InjectionMode::FrameSync => InjectMode::FrameSync,
            },
            width_ns: parse_duration_ns(&self.width, WIDTH_MIN_NS, WIDTH_MAX_NS, bitrate)?,
            delay_ns: parse_duration_ns(&self.delay, 0, DELAY_MAX_NS, bitrate)?,
            count: self.count,
        };
        encode_inject_start(&request)?;
        Ok(request)
    }

    fn can_config(&self) -> xcan_core::Result<Option<CanChannelConfig>> {
        self.start_can
            .map(|bitrate| {
                gs_usb::xcan_channel_config(
                    bitrate,
                    None,
                    self.sample_point.unwrap_or(875),
                    CanModeFlags::default(),
                )
            })
            .transpose()
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Direction {
    Both,
    XcanToJcan,
    JcanToXcan,
}

#[derive(Args)]
struct CanTestArgs {
    /// Select a JCAN adapter by its USB serial number.
    #[arg(long)]
    jcan_serial_number: Option<String>,
    /// Frames per selected direction.
    #[arg(long, default_value_t = 1_000, value_parser = clap::value_parser!(u32).range(1..))]
    count: u32,
    /// Nominal bitrate in bit/s.
    #[arg(long, default_value_t = 500_000)]
    nominal_bitrate: u32,
    /// Enable CAN FD and set the data bitrate to 1000000, 2000000, 4000000 or 8000000 bit/s.
    #[arg(long)]
    data_bitrate: Option<u32>,
    /// Target sample point in permille (875 means 87.5%).
    #[arg(long, default_value_t = 875, value_parser = clap::value_parser!(u16).range(1..1000))]
    sample_point: u16,
    /// Limit frames per second per direction (0 for no limit).
    #[arg(long, visible_alias = "rate-limit", default_value_t = 500)]
    rate: u32,
    #[arg(long, value_enum, default_value = "both")]
    direction: Direction,
    #[arg(long, default_value_t = 1)]
    seed: u64,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> CliResult {
    let serial = cli.serial_number.as_deref();
    let Some(command) = cli.command else {
        return ui::run(cli.lang, serial);
    };
    let discovery = NusbDiscovery;
    let open = || maintenance::open_selected(&discovery, serial);
    match command {
        Command::Info => show_info(&discovery, serial)?,
        Command::Boot => {
            let boot = maintenance::switch_mode(&discovery, open()?, DeviceMode::Boot)?;
            BootClient::new(&*boot).get_info()?;
            println!("{} entered Boot mode", boot.serial());
        }
        Command::Reboot => {
            let app = maintenance::switch_mode(&discovery, open()?, DeviceMode::App)?;
            show_app_version(app.serial(), &ControlClient::new(&*app).get_info()?);
        }
        Command::Flash { image, no_reboot } => flash(&discovery, serial, &image, no_reboot)?,
        Command::Config { command } => {
            let device = open()?;
            let boot = BootClient::new(&*device);
            let config = match command {
                ConfigCommand::Show => boot.read_config()?,
                ConfigCommand::Set(args) => ConfigPatch {
                    hw_revision: args.hw_revision,
                    serial: args.serial,
                    label: args.label,
                }
                .apply(&boot)?,
            };
            show_config(&config);
        }
        Command::Inject(args) => inject(discovery, serial, &args)?,
        Command::CanTest(args) => can_test(discovery, serial, &args)?,
        Command::Sources => traffic::sources()?,
        Command::Dump(args) => traffic::dump(&args, serial)?,
        Command::Send(args) => traffic::send(args, serial)?,
    }
    Ok(())
}

fn show_info(discovery: &dyn DeviceDiscovery, serial: Option<&str>) -> CliResult {
    let devices = discovery.scan(&DEVICE_MODES)?;
    let devices = if serial.is_some() || devices.is_empty() {
        vec![select_device(&devices, serial)?]
    } else {
        devices
    };
    for device in &devices {
        println!("{} ({})", device.serial, device.mode.as_str());
    }
    let mut failed = false;
    for device in devices {
        println!("\n{} details", device.serial);
        let result = discovery
            .open_control(&device.serial, device.mode)
            .and_then(|control| show_device_info(&*control));
        if let Err(error) = result {
            eprintln!("{} ({}): {error}", device.serial, device.mode.as_str());
            failed = true;
        }
    }
    if failed {
        return Err("could not read all requested device details".into());
    }
    Ok(())
}

fn show_device_info(device: &dyn ControlTransport) -> xcan_core::Result<()> {
    match device.mode() {
        DeviceMode::App => {
            let app = ControlClient::new(device);
            let info = app.get_info()?;
            show_app_version(device.serial(), &info);
            println!(
                "Protocol v{}, hardware revision {}, capabilities {:#010x}",
                info.protocol_version, info.hw_revision, info.capabilities.0
            );
            println!("{:#?}", app.get_status()?);
            if info.capabilities.supports_can_diag() {
                println!("{:#?}", app.get_can_diag()?);
            } else {
                println!("CAN diagnostics unavailable (firmware capability)");
            }
        }
        DeviceMode::Boot => {
            let boot = BootClient::new(device);
            println!("{:#?}\n{:#?}", boot.get_info()?, boot.get_status()?);
        }
    }
    Ok(())
}

fn show_app_version(serial: &str, info: &AppInfo) {
    println!(
        "{serial} running App {}.{}.{}",
        info.fw_major, info.fw_minor, info.fw_patch
    );
}

fn flash(
    discovery: &dyn DeviceDiscovery,
    serial: Option<&str>,
    path: &Path,
    no_reboot: bool,
) -> CliResult {
    let mut image = Vec::new();
    File::open(path)
        .and_then(|file| file.take((APP_CAPACITY + 1) as u64).read_to_end(&mut image))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mut last_percent = 0;
    let result = maintenance::flash(
        discovery,
        serial,
        &image,
        no_reboot,
        &mut |written, total| {
            let percent = 100 * written / total;
            if percent != last_percent {
                eprint!("\rUploading {percent:3}% ({written}/{total} bytes)");
                last_percent = percent;
            }
        },
    );
    if last_percent != 0 {
        eprintln!();
    }
    let flashed = result?;
    println!("{} image verified by Boot", flashed.serial);
    if let Some(info) = flashed.app {
        show_app_version(&flashed.serial, &info);
    } else {
        println!("{} remains in Boot mode", flashed.serial);
    }
    Ok(())
}

fn show_config(config: &BootConfig) {
    println!(
        "Hardware revision {}\nProduct serial {:?}\nLabel {:?}",
        config.hw_revision, config.serial, config.label
    );
}

fn inject(discovery: NusbDiscovery, serial: Option<&str>, args: &InjectArgs) -> CliResult {
    let request = args.request()?;
    let config = args.can_config()?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancelled);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let selected = maintenance::select_app(&discovery, serial)?;
    let device = discovery.open_control(&selected.serial, DeviceMode::App)?;
    inject_on_device(
        &*device,
        &request,
        args.unlock_seconds,
        config,
        |config| {
            Ok(Box::new(discovery.open_can(
                &selected.serial,
                true,
                config,
            )?))
        },
        || cancelled.load(Ordering::Relaxed),
    )
}

fn inject_on_device(
    device: &dyn ControlTransport,
    request: &InjectStartRequest,
    unlock_seconds: u16,
    config: Option<CanChannelConfig>,
    start_can: impl FnOnce(CanChannelConfig) -> xcan_core::Result<Box<dyn CanBus>>,
    cancelled: impl Fn() -> bool,
) -> CliResult {
    if cancelled() {
        return Err(XcanError::InjectionCancelled.into());
    }
    let mut can = config.map(start_can).transpose()?;
    let client = ControlClient::new(device);
    let task = client.run_inject_task_cancellable(
        request,
        unlock_seconds,
        Duration::from_millis(20),
        &cancelled,
    );
    match &task {
        Ok(status) => show_inject_status(status),
        Err(_) if cancelled() => match client.inject_status() {
            Ok(status) => show_inject_status(&status),
            Err(error) => eprintln!("Could not read final injection state: {error}"),
        },
        Err(_) => {}
    }
    let stop = can.as_deref_mut().map(CanBus::stop).transpose();
    match (task, stop) {
        (Err(task), Err(stop)) => Err(format!("{task}; also failed to stop CAN: {stop}").into()),
        (Ok(_), Err(stop)) => Err(format!("failed to stop CAN: {stop}").into()),
        (Err(XcanError::CanStopped), Ok(_)) if config.is_none() => Err(
            "CAN channel is stopped; use --start-can <BITRATE> to start it for injection".into(),
        ),
        (Err(task), Ok(_)) => Err(task.into()),
        (Ok(_), Ok(_)) => Ok(()),
    }
}

fn show_inject_status(status: &InjectStatus) {
    println!(
        "Injection state {:?} (lock reason {:?})\nInjected {}, missed {}, remaining {}\nPulse width last/min/max {}/{}/{} ns",
        status.state,
        status.lock_reason,
        status.injected,
        status.missed,
        status.remaining,
        status.last_ns,
        status.min_ns,
        status.max_ns,
    );
}

fn can_test(discovery: NusbDiscovery, serial: Option<&str>, args: &CanTestArgs) -> CliResult {
    let modes = CanModeFlags {
        fd: args.data_bitrate.is_some(),
        berr_reporting: true,
        ..CanModeFlags::default()
    };
    let xcan_config = gs_usb::xcan_channel_config(
        args.nominal_bitrate,
        args.data_bitrate,
        args.sample_point,
        modes,
    )?;
    let jcan_config = jcan::channel_config(
        args.nominal_bitrate,
        args.data_bitrate,
        args.sample_point,
        modes,
    )?;
    let xcan_device = maintenance::select_app(&discovery, serial)?;
    let jcan_devices = discovery.scan_jcan()?;
    let jcan_serial = select_jcan(&jcan_devices, args.jcan_serial_number.as_deref())?;
    let mut jcan = discovery.open_jcan(jcan_serial, jcan_config, true)?;
    let mut xcan = discovery.open_can(&xcan_device.serial, true, xcan_config)?;
    println!(
        "X-CAN {} / JCAN {jcan_serial}, seed {}",
        xcan_device.serial, args.seed
    );
    let report = run_can_test(
        &mut xcan,
        &mut jcan,
        CanTestOptions {
            direction: match args.direction {
                Direction::Both => TestDirection::Both,
                Direction::XcanToJcan => TestDirection::XcanToJcan,
                Direction::JcanToXcan => TestDirection::JcanToXcan,
            },
            count: args.count,
            rate: args.rate,
            fd: modes.fd,
            seed: args.seed,
        },
    );
    let xcan_stop = xcan.stop();
    let jcan_stop = jcan.stop();
    let report = report?;
    show_direction("X-CAN -> JCAN", &report.xcan_to_jcan);
    show_direction("JCAN -> X-CAN", &report.jcan_to_xcan);
    show_adapter("X-CAN", &report.xcan);
    show_adapter("JCAN", &report.jcan);
    println!(
        "JCAN transmit losses confirmed by adapter: {}",
        report.jcan_tx_dropped
    );
    xcan_stop.map_err(|error| format!("stopping X-CAN: {error}"))?;
    jcan_stop.map_err(|error| format!("stopping JCAN: {error}"))?;
    let limit = report.jcan_loss_limit();
    if report.jcan_tx_dropped > limit {
        return Err(format!(
            "CAN test failed: JCAN transmit losses ({}) exceeded the 1% limit ({limit} frames)",
            report.jcan_tx_dropped
        )
        .into());
    }
    if !report.passed() {
        return Err("CAN test failed (see frame and adapter counts above)".into());
    }
    Ok(())
}

fn select_jcan<'a>(devices: &'a [String], serial: Option<&str>) -> CliResult<&'a str> {
    let mut matching = devices
        .iter()
        .filter(|candidate| serial.is_none_or(|uid| candidate.eq_ignore_ascii_case(uid)));
    match (matching.next(), matching.next()) {
        (Some(device), None) => Ok(device),
        _ if devices.is_empty() => Err(XcanError::NotFound("no JCAN adapters".into()).into()),
        (None, _) => Err(XcanError::NotFound(format!(
            "JCAN serial {}; available: {}",
            serial.unwrap_or_default(),
            devices.join(", ")
        ))
        .into()),
        _ => Err(format!(
            "multiple JCAN adapters; use --jcan-serial-number (available: {})",
            devices.join(", ")
        )
        .into()),
    }
}

fn show_direction(name: &str, report: &DirectionReport) {
    println!(
        "{name}: sent={} received={} matched={} lost={} mismatched={}",
        report.sent, report.received, report.matched, report.lost, report.mismatched
    );
}

fn show_adapter(name: &str, report: &AdapterReport) {
    println!("{name}: echo={} errors={}", report.echoes, report.errors);
    if let Some(error) = &report.first_error {
        eprintln!("{name}: {error}");
    }
}

#[cfg(test)]
mod tests;
