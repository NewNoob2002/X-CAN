//! User-space `gs_usb` CAN channel over any control and bulk transport.

use std::io;
use std::time::{Duration, Instant};

use crate::capture::matches_tx_echo;
use crate::error::{Result, XcanError};
use crate::protocol::control::{ControlClient, DEFAULT_IN_TIMEOUT, DEFAULT_OUT_TIMEOUT};
use crate::protocol::gs_usb::{self, GsChannelState};
use crate::stream::FrameRing;
use crate::transport::{BulkTransport, CanBus, ControlTransport, usb_ids};
use crate::types::{BusLoad, BusStatus, CanChannelConfig, CanFrame, CanState, FrameDirection};

/// Frames handed to the device whose echo has not come back yet (Linux `gs_usb` uses 10 too).
const MAX_IN_FLIGHT: usize = 10;
/// Frames received while `send` waits, kept for later `recv` calls.
pub(crate) const BACKLOG_CAPACITY: usize = 4096;
/// The firmware applies start and stop requests asynchronously, in its CAN task.
const MODE_TIMEOUT: Duration = Duration::from_millis(500);
const MODE_POLL_INTERVAL: Duration = Duration::from_millis(1);
/// The bulk IN endpoint counts as empty after this long without a frame.
const DRAIN_IDLE: Duration = Duration::from_millis(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(1);
/// While the device refuses data, `send` alternates between writing and reading, so that a
/// device waiting for the host to read events cannot block it.
const SEND_SLICE: Duration = Duration::from_millis(10);
const SEND_POLL: Duration = Duration::from_millis(1);
/// `CAN_ERR_BUSOFF` from Linux `can/error.h`.
pub(crate) const ERROR_BUS_OFF: u32 = 0x40;

/// A running CAN channel on the X-CAN `gs_usb` interface.
///
/// Every frame sent comes back from [`CanBus::recv`] as [`FrameDirection::TxEcho`] once the device
/// is done with it. `gs_usb` cannot mark an echo as failed, so an echo does not prove that the
/// frame reached the bus; `GET_CAN_DIAG.tx_failed` has the real count.
///
/// After bus-off the device drops frames until [`Self::restart`]. Dropping the bus stops the
/// channel.
pub struct GsUsbBus<C: ControlTransport, B: BulkTransport> {
    control: C,
    bulk: B,
    config: CanChannelConfig,
    running: bool,
    bus_off: bool,
    tx_stream_broken: bool,
    /// Sent frames indexed by `echo_id`.
    in_flight: [Option<CanFrame>; MAX_IN_FLIGHT],
    backlog: FrameRing,
    strict_echo: Option<Box<dyn ControlTransport>>,
    empty_rejection_baseline: Option<u32>,
}

impl<C: ControlTransport, B: BulkTransport> GsUsbBus<C, B> {
    /// Check that the device supports `config`, then start the channel.
    pub fn start(control: C, bulk: B, config: CanChannelConfig) -> Result<Self> {
        gs_usb::validate_fdcan_config(&config)?;
        let mut bus = Self {
            control,
            bulk,
            config,
            running: false,
            bus_off: false,
            tx_stream_broken: false,
            in_flight: Default::default(),
            backlog: FrameRing::new(BACKLOG_CAPACITY),
            strict_echo: None,
            empty_rejection_baseline: None,
        };
        // wValue 1 matches the Linux driver.
        bus.control.control_out(
            usb_ids::INTERFACE_CAN,
            gs_usb::BREQ_HOST_FORMAT,
            1,
            &gs_usb::encode_host_format(),
            DEFAULT_OUT_TIMEOUT,
        )?;
        let limits =
            gs_usb::decode_bt_const(&bus.read(gs_usb::BREQ_BT_CONST, gs_usb::LEN_BT_CONST)?)?;
        if limits.fclk_can != gs_usb::XCAN_FDCAN_CLOCK_HZ {
            return Err(XcanError::Unsupported(format!(
                "CAN clock {} Hz (expected {} Hz)",
                limits.fclk_can,
                gs_usb::XCAN_FDCAN_CLOCK_HZ
            )));
        }
        let missing = gs_usb::mode_flags_to_wire(config.modes) & !limits.feature;
        if missing != 0 {
            return Err(XcanError::Unsupported(format!(
                "gs_usb channel mode bits {missing:#x}"
            )));
        }
        bus.restart()?;
        Ok(bus)
    }

    pub(crate) fn verify_echoes(&mut self, app_control: Box<dyn ControlTransport>) {
        self.strict_echo = Some(app_control);
    }

    fn rejected_frames(&self) -> Result<Option<u32>> {
        self.strict_echo
            .as_deref()
            .map(|control| {
                ControlClient::new(control)
                    .get_status()
                    .map(|status| status.usb_rx_rejected)
            })
            .transpose()
    }

    /// Start the channel again with the same configuration, for example after bus-off.
    /// Frames still waiting to be sent or received are discarded.
    pub fn restart(&mut self) -> Result<()> {
        self.stop()?;
        self.wait_for_mode(false)?;
        self.drain()?;

        self.write(
            gs_usb::BREQ_BITTIMING,
            &gs_usb::encode_bit_timing(&self.config.nominal),
        )?;
        if let Some(data) = &self.config.data {
            self.write(
                gs_usb::BREQ_DATA_BITTIMING,
                &gs_usb::encode_bit_timing(data),
            )?;
        }
        let flags = gs_usb::mode_flags_to_wire(self.config.modes);
        let started = self
            .write(gs_usb::BREQ_MODE, &gs_usb::encode_mode(true, flags))
            .and_then(|()| self.wait_for_mode(true));
        if let Err(error) = started {
            let _ = self.stop();
            return Err(error);
        }
        self.running = true;
        Ok(())
    }

    /// Read the controller state and error counters.
    pub fn state(&self) -> Result<GsChannelState> {
        gs_usb::decode_channel_state(&self.read(gs_usb::BREQ_GET_STATE, gs_usb::LEN_GET_STATE)?)
    }

    fn read(&self, request: u8, length: usize) -> Result<Vec<u8>> {
        self.control.control_in(
            usb_ids::INTERFACE_CAN,
            request,
            0,
            length,
            DEFAULT_IN_TIMEOUT,
        )
    }

    fn write(&self, request: u8, data: &[u8]) -> Result<()> {
        self.control.control_out(
            usb_ids::INTERFACE_CAN,
            request,
            0,
            data,
            DEFAULT_OUT_TIMEOUT,
        )
    }

    fn wait_for_mode(&self, running: bool) -> Result<()> {
        let deadline = Instant::now() + MODE_TIMEOUT;
        while (self.state()?.state != CanState::Stopped) != running {
            if Instant::now() >= deadline {
                return Err(XcanError::Timeout {
                    operation: format!(
                        "waiting for the CAN channel to {}",
                        if running { "start" } else { "stop" }
                    ),
                });
            }
            std::thread::sleep(MODE_POLL_INTERVAL);
        }
        Ok(())
    }

    /// Discard frames of the previous session, which may use another wire length.
    fn drain(&self) -> Result<()> {
        let deadline = Instant::now() + MODE_TIMEOUT;
        let mut buffer = [0; gs_usb::FRAME_LEN_FD_TS];
        while Instant::now() < deadline {
            match self.bulk.bulk_in(&mut buffer, DRAIN_IDLE) {
                Ok(_) => {}
                Err(XcanError::Timeout { .. }) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn require_running(&self) -> Result<()> {
        if self.running {
            return Ok(());
        }
        Err(io::Error::new(io::ErrorKind::NotConnected, "gs_usb CAN bus is stopped").into())
    }

    /// Wait for one transfer. `None` means a timeout or an echo that belongs to no sent frame.
    fn receive_one(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        let mut buffer = [0; gs_usb::FRAME_LEN_FD_TS];
        let length = match self.bulk.bulk_in(&mut buffer, timeout) {
            Ok(0) | Err(XcanError::Timeout { .. }) => return Ok(None),
            Ok(length) => length,
            Err(error) => return Err(error),
        };
        let (frame, echo_id) =
            gs_usb::decode_rx_frame(&buffer[..length], self.config.modes.hw_timestamp)?;
        if frame.error && (frame.id & ERROR_BUS_OFF) != 0 {
            self.bus_off = true;
        }
        if frame.direction != FrameDirection::TxEcho {
            return Ok(Some(frame));
        }
        // The echo of a frame the firmware rejected is empty, so return the frame as it was sent.
        let sent = usize::try_from(echo_id)
            .ok()
            .and_then(|slot| self.in_flight.get_mut(slot))
            .and_then(Option::take);
        if self.strict_echo.is_some()
            && let Some(sent) = sent.as_ref()
        {
            let rejected = self.empty_rejection_baseline.take();
            if !matches_tx_echo(sent, &frame)
                || (rejected.is_some() && self.rejected_frames()? != rejected)
            {
                return Err(XcanError::TxRejected);
            }
        }
        if self.strict_echo.is_some() {
            return Ok(sent.map(|_| frame));
        }
        Ok(sent.map(|sent| CanFrame {
            direction: FrameDirection::TxEcho,
            timestamp_us: frame.timestamp_us,
            overflow: frame.overflow,
            ..sent
        }))
    }

    /// Move one received frame, if any, to the backlog.
    fn pump(&mut self) -> Result<()> {
        if let Some(frame) = self.receive_one(SEND_POLL)? {
            self.backlog.push(frame);
        }
        Ok(())
    }

    /// Fail while the device is in bus-off, where it silently drops frames.
    fn check_bus_off(&mut self) -> Result<()> {
        if self.bus_off {
            self.bus_off = self.state()?.state == CanState::BusOff;
        }
        if self.bus_off {
            return Err(io::Error::new(
                io::ErrorKind::NetworkDown,
                "CAN controller is in bus-off; restart the channel",
            )
            .into());
        }
        Ok(())
    }

    fn tx_wire(&self, frame: &CanFrame) -> Result<Vec<u8>> {
        self.require_running()?;
        if self.tx_stream_broken {
            return Err(XcanError::TxUndrained);
        }
        if self.config.modes.listen_only {
            return Err(XcanError::InvalidArgument(
                "cannot send in listen-only mode".into(),
            ));
        }
        // The firmware ignores a timestamp on frames from the host.
        gs_usb::encode_tx_frame(frame, 0, 0, self.config.modes.fd, false)
    }

    fn write_frame(&mut self, wire: &[u8], deadline: Instant) -> Result<()> {
        let mut sent = 0;
        loop {
            // A partly sent frame continues in the next transfer: the device only sees packets.
            match self.bulk.bulk_out(&wire[sent..], SEND_SLICE) {
                Ok(length) => sent += length,
                Err(XcanError::Timeout { .. }) => {}
                Err(error) => return Err(error),
            }
            if sent >= wire.len() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                if sent == 0 {
                    return Err(send_timeout());
                }
                // The next frame would be appended to this one.
                let _ = self.stop();
                return Err(XcanError::Protocol(
                    "the device took only part of a CAN frame; restart the channel".into(),
                ));
            }
            self.pump()?;
        }
    }
}

impl<C: ControlTransport, B: BulkTransport> CanBus for GsUsbBus<C, B> {
    /// Hand a frame to the device, waiting up to one second for space.
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        let mut wire = self.tx_wire(frame)?;

        let deadline = Instant::now() + SEND_TIMEOUT;
        let slot = loop {
            self.check_bus_off()?;
            if let Some(slot) = self.in_flight.iter().position(Option::is_none) {
                break slot;
            }
            if Instant::now() >= deadline {
                return Err(send_timeout());
            }
            self.pump()?;
        };
        wire[..4].copy_from_slice(&(slot as u32).to_le_bytes());

        if frame.id == 0 && !frame.extended && !frame.rtr && !frame.fd && frame.data.is_empty() {
            // A rejected packet and a successful empty standard ID 0 have the same wire echo.
            self.empty_rejection_baseline = self.rejected_frames()?;
        }
        self.in_flight[slot] = Some(frame.clone());
        let result = self.write_frame(&wire, deadline);
        if result.is_err() {
            self.in_flight[slot] = None;
        }
        result
    }

    fn try_send(&mut self, frame: &CanFrame) -> Result<bool> {
        if self.bus_off {
            return Err(XcanError::BusOff);
        }
        let Some(slot) = self.in_flight.iter().position(Option::is_none) else {
            return Ok(false);
        };
        // Isolate the only packet whose rejection cannot be detected from its echo.
        let check_rejection = self.strict_echo.is_some()
            && frame.id == 0
            && !frame.extended
            && !frame.rtr
            && !frame.fd
            && frame.data.is_empty();
        if self.empty_rejection_baseline.is_some()
            || (check_rejection && self.in_flight.iter().any(Option::is_some))
        {
            return Ok(false);
        }
        let mut wire = self.tx_wire(frame)?;
        wire[..4].copy_from_slice(&(slot as u32).to_le_bytes());
        let baseline = if check_rejection {
            self.rejected_frames()?
        } else {
            None
        };
        match self.bulk.bulk_out(&wire, SEND_SLICE) {
            Ok(0) | Err(XcanError::Timeout { .. }) => Ok(false),
            Ok(written) if written == wire.len() => {
                self.in_flight[slot] = Some(frame.clone());
                self.empty_rejection_baseline = baseline;
                Ok(true)
            }
            Ok(_) => {
                self.tx_stream_broken = true;
                Err(XcanError::Protocol(
                    "the device took only part of a CAN frame; restart the channel".into(),
                ))
            }
            Err(error) => Err(error),
        }
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        self.require_running()?;
        if let Some(frame) = self.backlog.pop_front() {
            return Ok(Some(frame));
        }
        let start = Instant::now();
        loop {
            let frame = self.receive_one(timeout.saturating_sub(start.elapsed()))?;
            if frame.is_some() || start.elapsed() >= timeout {
                return Ok(frame);
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.running = false;
        self.bus_off = false;
        self.tx_stream_broken = false;
        self.in_flight = Default::default();
        self.empty_rejection_baseline = None;
        self.backlog.clear();
        self.write(gs_usb::BREQ_MODE, &gs_usb::encode_mode(false, 0))
    }

    fn restart(&mut self) -> Result<()> {
        Self::restart(self)
    }

    fn status(&mut self) -> Result<BusStatus> {
        if let Some(control) = self.strict_echo.as_deref() {
            let diag = ControlClient::new(control).get_can_diag()?;
            self.bus_off = diag.can_state == CanState::BusOff;
            return Ok(BusStatus {
                state: Some(diag.can_state),
                tx_errors: Some(diag.tx_errors),
                rx_errors: Some(diag.rx_errors),
                device_rx_drops: Some(diag.rx_dropped),
                load: (diag.bus_load_permille <= 1_000)
                    .then(|| BusLoad::LowerBound(diag.bus_load_permille * 10)),
            });
        }
        let state = self.state()?;
        Ok(BusStatus {
            state: Some(state.state),
            tx_errors: Some(state.txerr),
            rx_errors: Some(state.rxerr),
            ..BusStatus::default()
        })
    }

    fn receive_drops(&self) -> u64 {
        self.backlog.dropped()
    }

    fn require_tx_confirmation(&mut self) -> Result<()> {
        if self.strict_echo.is_some() && !self.config.modes.one_shot && !self.config.modes.loopback
        {
            Ok(())
        } else {
            Err(XcanError::TxConfirmationUnavailable)
        }
    }
}

impl<C: ControlTransport, B: BulkTransport> Drop for GsUsbBus<C, B> {
    fn drop(&mut self) {
        if self.running {
            let _ = self.stop();
        }
    }
}

pub(crate) fn send_timeout() -> XcanError {
    XcanError::Timeout {
        operation: "sending a CAN frame (is another node on the bus acknowledging?)".into(),
    }
}
