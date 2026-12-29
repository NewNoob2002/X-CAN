use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use clap::{Args, ValueEnum};
use xcan_core::capture::{CaptureFormat, CapturedFrame, format_frame, parse_transmit_frame};
use xcan_core::session::{
    Session, SessionBatch, SessionConfig, SessionState, Source, Ticket, UsbChannel, list_sources,
};
use xcan_core::stream::FrameFilter;
use xcan_core::{CanFrame, FrameDirection, XcanError};

use crate::CliResult;

const POLL: Duration = Duration::from_millis(10);

#[derive(Args)]
struct ChannelArgs {
    /// CAN source (xcan:SERIAL, jcan:SERIAL, or socketcan:IFACE). See `sources`.
    #[arg(long, conflicts_with = "serial_number")]
    source: Option<Source>,
    /// USB nominal bit rate in bit/s. `SocketCAN` uses system settings.
    #[arg(long, visible_alias = "bitrate", default_value_t = 500_000)]
    nominal_bitrate: u32,
    /// USB CAN-FD data bit rate in bit/s. Supplying it enables FD.
    #[arg(long)]
    data_bitrate: Option<u32>,
    /// Enable USB CAN FD (default data rate 2 Mbit/s).
    #[arg(long)]
    fd: bool,
    /// USB nominal sample point in permille.
    #[arg(long, default_value_t = 875)]
    sample_point: u16,
    /// USB CAN-FD data sample point in permille. Defaults to the nominal sample point.
    #[arg(long)]
    data_sample_point: Option<u16>,
    /// Enable the JCAN adapter's built-in termination.
    #[arg(long)]
    termination: bool,
}

impl ChannelArgs {
    fn config(&self, serial: Option<&str>, listen_only: bool, fd_frame: bool) -> SessionConfig {
        SessionConfig {
            source: self
                .source
                .clone()
                .or_else(|| serial.map(|serial| Source::Xcan(serial.into()))),
            usb: UsbChannel {
                nominal_bitrate: self.nominal_bitrate,
                data_bitrate: self
                    .data_bitrate
                    .or_else(|| (self.fd || fd_frame).then_some(2_000_000)),
                sample_point: self.sample_point,
                data_sample_point: self.data_sample_point,
                listen_only,
                jcan_termination: self.termination.then_some(true),
            },
            ..SessionConfig::default()
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Csv,
    Jsonl,
    Candump,
}

impl Format {
    fn capture(self) -> Option<CaptureFormat> {
        match self {
            Self::Text => None,
            Self::Csv => Some(CaptureFormat::Csv),
            Self::Jsonl => Some(CaptureFormat::Jsonl),
            Self::Candump => Some(CaptureFormat::Candump),
        }
    }
}

#[derive(Args)]
pub(crate) struct DumpArgs {
    #[command(flatten)]
    channel: ChannelArgs,
    /// Listen without transmitting or acknowledging on USB adapters.
    #[arg(long)]
    listen_only: bool,
    /// Match this hexadecimal CAN ID (with or without 0x).
    #[arg(long, value_parser = parse_id)]
    id: Option<u32>,
    /// Hexadecimal ID mask. Defaults to an exact ID match.
    #[arg(long, requires = "id", value_parser = parse_id)]
    mask: Option<u32>,
    /// Output format. Text/candump use host time; CSV/JSONL retain device time if available.
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    /// Write to a new file instead of standard output.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Allow replacing an existing output file.
    #[arg(long, requires = "output")]
    force: bool,
    /// Stop after writing this many matching frames.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    count: Option<u64>,
    /// Stop after this duration (seconds by default, or e.g. 200ms).
    #[arg(long, value_parser = parse_duration)]
    duration: Option<Duration>,
}

#[derive(Args)]
pub(crate) struct SendArgs {
    #[command(flatten)]
    channel: ChannelArgs,
    /// Compact CAN frame, e.g. 123#1122, 00000123#R, or 123##1AABB.
    #[arg(value_parser = parse_transmit_frame)]
    frame: CanFrame,
    /// Repeat at this interval (seconds by default, or e.g. 100ms).
    #[arg(long, value_parser = parse_duration)]
    period: Option<Duration>,
    /// Stop after this many confirmations. Defaults to one, or unlimited with --period.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    count: Option<u64>,
}

pub(crate) fn sources() -> CliResult {
    let sources = list_sources()?;
    match write_sources(&sources, &mut io::stdout().lock(), &mut io::stderr().lock()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}

fn write_sources(sources: &[Source], out: &mut impl Write, err: &mut impl Write) -> io::Result<()> {
    if sources.is_empty() {
        return writeln!(err, "No CAN sources found.");
    }
    for source in sources {
        writeln!(out, "{source}")?;
    }
    out.flush()
}

pub(crate) fn dump(args: &DumpArgs, serial: Option<&str>) -> CliResult {
    let mut config = args.channel.config(serial, args.listen_only, false);
    config.filter = FrameFilter {
        id_mask: args.id.map(|id| (id, args.mask.unwrap_or(0x1fff_ffff))),
        ..FrameFilter::default()
    };
    let cancelled = interrupt_flag()?;
    let session = Session::open(config)?;
    let Some(first) = await_open(&session, &cancelled)? else {
        return session.close().map_err(Into::into);
    };
    let output: Box<dyn Write> = if let Some(path) = &args.output {
        Box::new(
            OpenOptions::new()
                .write(true)
                .create(true)
                .create_new(!args.force)
                .truncate(args.force)
                .open(path)?,
        )
    } else {
        Box::new(io::stdout().lock())
    };
    let mut out = BufWriter::new(output);
    let result = dump_frames(&session, &cancelled, first, args, &mut out);
    let stop = session.close();
    match result {
        Err(error)
            if args.output.is_none()
                && error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            Ok(())
        }
        result => {
            result?;
            stop?;
            Ok(())
        }
    }
}

fn dump_frames(
    session: &Session,
    cancelled: &AtomicBool,
    mut batch: SessionBatch,
    args: &DumpArgs,
    out: &mut impl Write,
) -> CliResult {
    if let Some(format) = args.format.capture() {
        format.write_header(out)?;
    }
    let started = Instant::now();
    let mut written = 0;
    let result = loop {
        let interface = batch.source.as_ref().map_or("can0", Source::log_interface);
        for frame in &batch.frames {
            if args.count == Some(written) {
                break;
            }
            write_frame(out, args.format, interface, frame)?;
            written += 1;
        }
        out.flush()?;
        if let Some(error) = terminal_error(&mut batch) {
            break Err(error.into());
        }
        if args.count == Some(written)
            || cancelled.load(Ordering::Relaxed)
            || args
                .duration
                .is_some_and(|limit| started.elapsed() >= limit)
        {
            break Ok(());
        }
        batch = next_batch(session);
    };
    let totals = batch.totals;
    if totals.frame_drops != 0 || totals.backend_drops != 0 || totals.device_overflows != 0 {
        eprintln!(
            "CAN capture loss: {} session drops, {} backend drops, {} device overflow indications",
            totals.frame_drops, totals.backend_drops, totals.device_overflows
        );
    }
    result
}

fn write_frame(
    out: &mut impl Write,
    format: Format,
    interface: &str,
    captured: &CapturedFrame,
) -> io::Result<()> {
    if let Some(format) = format.capture() {
        return format.write_frame(out, interface, captured);
    }
    let stamp = captured
        .host_time
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let direction = match captured.frame.direction {
        FrameDirection::Rx => "RX",
        FrameDirection::TxEcho => "TX",
        FrameDirection::Error => "ERR",
    };
    writeln!(
        out,
        "{}.{:06} {interface} {direction} {}",
        stamp.as_secs(),
        stamp.subsec_micros(),
        format_frame(&captured.frame)
    )
}

pub(crate) fn send(args: SendArgs, serial: Option<&str>) -> CliResult {
    let config = args.channel.config(serial, false, args.frame.fd);
    let cancelled = interrupt_flag()?;
    let mut session = Session::open(config)?;
    let Some(SessionBatch { source, .. }) = await_open(&session, &cancelled)? else {
        return Err(XcanError::SessionCancelled.into());
    };
    if matches!(source, Some(Source::SocketCan(_))) {
        eprintln!(
            "SocketCAN confirmation uses kernel echo (driver-reported on physical interfaces) and is weaker than direct USB confirmation."
        );
    }
    let result = if let Some(period) = args.period {
        session
            .start_periodic(args.frame, period, args.count)
            .and_then(|job| await_confirmation(&session, &cancelled, job.finished))
    } else {
        send_repeated(&session, &cancelled, &args.frame, args.count.unwrap_or(1))
    };
    let stop = session.close();
    result?;
    stop?;
    Ok(())
}

fn send_repeated(
    session: &Session,
    cancelled: &AtomicBool,
    frame: &CanFrame,
    count: u64,
) -> xcan_core::Result<()> {
    const WINDOW: usize = 32;
    let mut submitted = VecDeque::with_capacity(WINDOW);
    for _ in 0..count {
        if cancelled.load(Ordering::Relaxed) {
            return Err(XcanError::SessionCancelled);
        }
        if submitted.len() == WINDOW {
            await_confirmation(session, cancelled, submitted.pop_front().unwrap())?;
        }
        submitted.push_back(session.send(frame.clone())?);
    }
    for ticket in submitted {
        await_confirmation(session, cancelled, ticket)?;
    }
    Ok(())
}

fn interrupt_flag() -> CliResult<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&flag);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    Ok(flag)
}

fn await_open(session: &Session, cancelled: &AtomicBool) -> CliResult<Option<SessionBatch>> {
    while !cancelled.load(Ordering::Relaxed) {
        let mut batch = next_batch(session);
        if let Some(error) = terminal_error(&mut batch) {
            return Err(error.into());
        }
        if batch.state != SessionState::Opening {
            return Ok(Some(batch));
        }
    }
    Ok(None)
}

fn await_confirmation(
    session: &Session,
    cancelled: &AtomicBool,
    mut ticket: Ticket<()>,
) -> xcan_core::Result<()> {
    loop {
        if let Some(mut batch) = session.poll(false)
            && let Some(error) = terminal_error(&mut batch)
        {
            return Err(error);
        }
        if let Some(result) = ticket.poll() {
            return result;
        }
        if cancelled.load(Ordering::Relaxed) {
            return Err(XcanError::SessionCancelled);
        }
        thread::sleep(POLL);
    }
}

fn next_batch(session: &Session) -> SessionBatch {
    loop {
        thread::sleep(POLL);
        if let Some(batch) = session.poll(false) {
            return batch;
        }
    }
}

fn terminal_error(batch: &mut SessionBatch) -> Option<XcanError> {
    batch.state.is_terminal().then(|| {
        batch
            .events
            .pop()
            .map_or(XcanError::CanStopped, |event| event.error)
    })
}

fn parse_id(value: &str) -> Result<u32, &'static str> {
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    u32::from_str_radix(digits, 16)
        .ok()
        .filter(|id| *id <= 0x1fff_ffff)
        .ok_or("expected a hexadecimal CAN ID or mask (up to 1FFFFFFF)")
}

fn parse_duration(value: &str) -> Result<Duration, &'static str> {
    let (digits, scale) = [
        ("ms", 0.001),
        ("us", 0.000_001),
        ("ns", 0.000_000_001),
        ("s", 1.0),
    ]
    .iter()
    .find_map(|&(unit, scale)| value.strip_suffix(unit).map(|digits| (digits, scale)))
    .unwrap_or((value, 1.0));
    digits
        .parse::<f64>()
        .ok()
        .and_then(|value| Duration::try_from_secs_f64(value * scale).ok())
        .filter(|duration| !duration.is_zero())
        .ok_or("expected a positive duration (e.g. 2s or 100ms)")
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::{Cli, Command};

    #[test]
    fn empty_sources_reports_on_stderr_only() {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        write_sources(&[], &mut stdout, &mut stderr).unwrap();
        assert_eq!(stdout, []);
        assert_eq!(stderr, b"No CAN sources found.\n");
    }

    #[test]
    fn dump_parses_source_filter_and_capture_limits() {
        let cli = Cli::try_parse_from([
            "xcan-tui",
            "dump",
            "--source",
            "socketcan:can0",
            "--id",
            "0x123",
            "--mask",
            "7f0",
            "--duration",
            "250ms",
            "--listen-only",
            "--format",
            "candump",
            "--count",
            "42",
        ])
        .unwrap();
        let Some(Command::Dump(args)) = cli.command else {
            panic!("expected dump")
        };
        assert_eq!(args.id, Some(0x123));
        assert_eq!(args.mask, Some(0x7f0));
        assert_eq!(args.duration, Some(Duration::from_millis(250)));
        assert_eq!(args.count, Some(42));
        assert!(args.listen_only);
        assert!(matches!(args.format, Format::Candump));
        assert_eq!(args.channel.source, Some(Source::SocketCan("can0".into())));
        assert!(Cli::try_parse_from(["xcan-tui", "dump", "--mask", "7FF"]).is_err());
        assert!(Cli::try_parse_from(["xcan-tui", "dump", "--duration", "0s"]).is_err());
        assert!(Cli::try_parse_from(["xcan-tui", "dump", "--force"]).is_err());
    }

    #[test]
    fn send_parses_fd_and_rejects_frames_the_channel_cannot_transmit() {
        let cli = Cli::try_parse_from([
            "xcan-tui",
            "send",
            "--period",
            "100ms",
            "--count",
            "3",
            "123##1AABB",
        ])
        .unwrap();
        let Some(Command::Send(args)) = cli.command else {
            panic!("expected send")
        };
        assert!(args.frame.fd && args.frame.brs);
        assert_eq!(args.count, Some(3));
        assert_eq!(args.period, Some(Duration::from_millis(100)));
        assert_eq!(
            args.channel
                .config(None, false, args.frame.fd)
                .usb
                .data_bitrate,
            Some(2_000_000)
        );
        assert!(Cli::try_parse_from(["xcan-tui", "send", "20000240#"]).is_err());
        assert!(Cli::try_parse_from(["xcan-tui", "send", "123##0112233445566778899"]).is_err());
    }
}
