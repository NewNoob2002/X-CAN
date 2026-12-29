//! JCAN (JTool-CAN) CAN channel over any pair of bulk transports.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use crate::backend::gs_usb_bus::{BACKLOG_CAPACITY, ERROR_BUS_OFF, send_timeout};
use crate::error::{Result, XcanError};
use crate::protocol::jcan::{self, Event, TX_QUEUE_LEN};
use crate::stream::FrameRing;
use crate::transport::{BulkTransport, CanBus};
use crate::types::{BusLoad, BusStatus, CanChannelConfig, CanFrame, CanState, FrameDirection};

const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
/// Full USB packets, longer than any response or event message seen.
const BUFFER_LEN: usize = 512;
const DRAIN_IDLE: Duration = Duration::from_millis(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(1);
const SEND_POLL: Duration = Duration::from_millis(1);
const TRY_SEND_DRAIN: Duration = Duration::from_millis(2);
const TRY_SEND_COMMAND: Duration = Duration::from_millis(20);
/// The device reports sent frames every 100 ms while it is sending.
const DONE_FRESH: Duration = Duration::from_millis(150);
const OTHER_TRAFFIC_RECENT: Duration = Duration::from_millis(5);
/// Without a report for this long, accepted frames are not on their way to the bus.
const DONE_OVERDUE: Duration = Duration::from_millis(300);

/// A running CAN channel on a JCAN adapter.
///
/// The device reports success even if its three-frame transmit queue is full. [`CanBus::send`]
/// follows transmit reports and estimates when the queue drains between reports. Recent traffic
/// from other nodes requires an empty estimated queue because unreported traffic can delay it.
/// Rare residual loss has been observed without a confirmed cause. After sending pauses,
/// [`CanBus::recv`] reports the number of accepted frames that never came back as sent.
///
/// A sent frame comes back as [`FrameDirection::TxEcho`] when the device reports it, up to 100 ms
/// after it was on the bus. The device only counts sent frames, so after a loss echoes are off by
/// one until the loss is reported. After bus-off call [`Self::restart`]. Dropping the bus stops the
/// channel.
pub struct JcanBus<B: BulkTransport> {
    command: B,
    events: B,
    config: CanChannelConfig,
    decoder: jcan::EventDecoder,
    running: bool,
    state: CanState,
    /// Transmit and receive error counters.
    counters: (u8, u8),
    counters_reported: bool,
    load: Option<(u16, Instant)>,
    /// Frames accepted by the device but not yet reported as sent.
    in_flight: VecDeque<CanFrame>,
    /// Estimated time at which each queued frame has left the device.
    drains_at: VecDeque<Instant>,
    last_sent: Option<Instant>,
    last_done: Option<Instant>,
    last_other_traffic: Option<Instant>,
    /// A bus error was seen since the last report of sent frames.
    disturbed: bool,
    /// A receipt exceeded the number of submitted frames. Its source cannot be identified.
    tx_reports_ambiguous: bool,
    backlog: FrameRing,
}

impl<B: BulkTransport> JcanBus<B> {
    /// Configure the device and start the channel. `command` is the endpoint pair for requests,
    /// `events` the one that delivers frames. `termination` switches the built-in resistor.
    ///
    /// The device stores its settings permanently, so only those that differ are written.
    pub fn start(
        command: B,
        events: B,
        config: CanChannelConfig,
        termination: bool,
    ) -> Result<Self> {
        Self::start_with_termination(command, events, config, Some(termination))
    }

    pub(crate) fn start_with_termination(
        command: B,
        events: B,
        config: CanChannelConfig,
        termination: Option<bool>,
    ) -> Result<Self> {
        jcan::validate_config(&config)?;
        let mut bus = Self {
            command,
            events,
            config,
            decoder: jcan::EventDecoder::default(),
            running: false,
            state: CanState::Stopped,
            counters: (0, 0),
            counters_reported: false,
            load: None,
            in_flight: VecDeque::new(),
            drains_at: VecDeque::new(),
            last_sent: None,
            last_done: None,
            last_other_traffic: None,
            disturbed: false,
            tx_reports_ambiguous: false,
            backlog: FrameRing::new(BACKLOG_CAPACITY),
        };
        // Responses to a previous program would be taken for ours.
        drain(&bus.command)?;
        bus.stop()?;
        bus.set_param(
            jcan::PARAM_NOMINAL_TIMING,
            &jcan::encode_bit_timing(&config.nominal),
        )?;
        if let Some(data) = &config.data {
            bus.set_param(jcan::PARAM_DATA_TIMING, &jcan::encode_bit_timing(data))?;
        }
        bus.set_param(jcan::PARAM_FD_STANDARD, &[0])?;
        if let Some(termination) = termination {
            bus.set_param(jcan::PARAM_TERMINATION, &[u8::from(termination)])?;
        }
        bus.set_param(jcan::PARAM_BUS_OFF_RECOVERY, &[0])?;
        bus.set_param(jcan::PARAM_RETRANSMIT, &[1])?;
        bus.restart()?;
        Ok(bus)
    }

    /// Start the channel again with the same configuration, for example after bus-off.
    /// Frames still waiting to be sent or received are discarded.
    pub fn restart(&mut self) -> Result<()> {
        self.stop()?;
        drain(&self.events)?;
        self.decoder = jcan::EventDecoder::default();
        let mode = if self.config.modes.listen_only {
            jcan::MODE_SILENT
        } else if self.config.modes.loopback {
            jcan::MODE_SILENT_LOOPBACK
        } else {
            jcan::MODE_NORMAL
        };
        self.execute(jcan::MODULE_CAN, jcan::CAN_START, &[mode])?;
        self.running = true;
        self.state = CanState::ErrorActive;
        Ok(())
    }

    /// Last reported controller state with its transmit and receive error counters. Only
    /// [`CanBus::send`] and [`CanBus::recv`] update it.
    pub fn state(&self) -> (CanState, u8, u8) {
        (self.state, self.counters.0, self.counters.1)
    }

    fn request(
        &self,
        module: u8,
        command: u8,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let wire = jcan::encode_request(module, command, payload);
        if self.command.bulk_out(&wire, timeout)? != wire.len() {
            return Err(XcanError::Protocol(
                "JCAN took only part of a request; reconnect it".into(),
            ));
        }
        let deadline = Instant::now() + timeout;
        let mut buffer = [0; BUFFER_LEN];
        loop {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let length = self.command.bulk_in(&mut buffer, timeout)?;
            // The answer to an earlier request that timed out can still arrive.
            if let Some(reply) = jcan::decode_response(&buffer[..length], module, command)? {
                return Ok(reply.to_vec());
            }
            if Instant::now() >= deadline {
                return Err(XcanError::Timeout {
                    operation: "waiting for a JCAN response".into(),
                });
            }
        }
    }

    fn execute(&self, module: u8, command: u8, payload: &[u8]) -> Result<()> {
        self.execute_with_timeout(module, command, payload, COMMAND_TIMEOUT)
    }

    fn execute_with_timeout(
        &self,
        module: u8,
        command: u8,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<()> {
        match self.request(module, command, payload, timeout)?.as_slice() {
            [1] => Ok(()),
            reply => Err(XcanError::Protocol(format!(
                "JCAN rejected command {module}/{command}: {reply:02x?}"
            ))),
        }
    }

    fn set_param(&self, name: &str, value: &[u8]) -> Result<()> {
        let mut payload = jcan::encode_param_name(name);
        let current = self.request(
            jcan::MODULE_PARAM,
            jcan::PARAM_GET,
            &payload,
            COMMAND_TIMEOUT,
        )?;
        if jcan::decode_param_value(&current)? == value {
            return Ok(());
        }
        payload.extend_from_slice(value);
        self.execute(jcan::MODULE_PARAM, jcan::PARAM_SET, &payload)
    }

    fn require_running(&self) -> Result<()> {
        if self.running {
            return Ok(());
        }
        Err(io::Error::new(io::ErrorKind::NotConnected, "JCAN bus is stopped").into())
    }

    /// Process one transfer from the event endpoint. Returns whether there was one.
    fn pump(&mut self, timeout: Duration) -> Result<bool> {
        let mut buffer = [0; BUFFER_LEN];
        let length = match self.events.bulk_in(&mut buffer, timeout) {
            Ok(length) => length,
            Err(XcanError::Timeout { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        let was_ambiguous = self.tx_reports_ambiguous;
        for event in self.decoder.feed(&buffer[..length]) {
            self.handle(event);
        }
        if !was_ambiguous && self.tx_reports_ambiguous {
            return Err(XcanError::TxUndrained);
        }
        Ok(true)
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Frame(frame) => {
                self.last_other_traffic = Some(Instant::now());
                // While this frame was on the bus, ours had to wait.
                let busy = Duration::from_nanos(jcan::max_frame_ns(&frame, &self.config));
                for drains_at in &mut self.drains_at {
                    *drains_at += busy;
                }
                self.backlog.push(frame);
            }
            Event::TxDone(count) => {
                if self.tx_reports_ambiguous || self.last_sent.is_none() {
                    return;
                }
                let count = usize::from(count);
                if count > self.in_flight.len() {
                    self.tx_reports_ambiguous = true;
                    self.in_flight.clear();
                    self.drains_at.clear();
                    return;
                }
                self.last_done = Some(Instant::now());
                self.disturbed = false;
                for frame in self.in_flight.drain(..count) {
                    self.backlog.push(CanFrame {
                        direction: FrameDirection::TxEcho,
                        ..frame
                    });
                }
                if self.in_flight.is_empty() {
                    self.drains_at.clear();
                }
            }
            Event::Counters { tx, rx } => {
                self.counters = (tx, rx);
                self.counters_reported = true;
            }
            Event::BusError(code) => {
                // Code 0 says that a frame went through again.
                if code != 0 {
                    self.disturbed = true;
                    if self.config.modes.berr_reporting {
                        let counters = self.counters_reported.then_some(self.counters);
                        self.backlog.push(bus_error_frame(code, counters));
                    }
                }
            }
            Event::Status(status) => {
                self.state = match status {
                    _ if status & (jcan::STATUS_BUS_OFF | jcan::STATUS_RECOVERING) != 0 => {
                        CanState::BusOff
                    }
                    _ if status & jcan::STATUS_PASSIVE != 0 => CanState::ErrorPassive,
                    _ if status & jcan::STATUS_WARNING != 0 => CanState::ErrorWarning,
                    _ => CanState::ErrorActive,
                };
                let counters = self.counters_reported.then_some(self.counters);
                self.backlog.push(state_frame(self.state, counters));
            }
            Event::Stats { load, .. } => {
                self.load = (load <= 10_000).then(|| (load, Instant::now()));
            }
        }
    }

    /// Whether the device surely has room for another frame.
    fn has_room(&mut self) -> bool {
        let now = Instant::now();
        while self.drains_at.front().is_some_and(|&at| at <= now) {
            self.drains_at.pop_front();
        }
        if self
            .last_other_traffic
            .is_some_and(|last| now - last < OTHER_TRAFFIC_RECENT)
        {
            return self.drains_at.is_empty()
                && (self.in_flight.is_empty()
                    || (!self.disturbed
                        && self.last_done.is_some_and(|done| now - done < DONE_FRESH)));
        }
        // Beyond the physical queue, rely on the estimate only while reports show progress.
        self.in_flight.len() < TX_QUEUE_LEN
            || (!self.disturbed
                && self.last_done.is_some_and(|done| now - done < DONE_FRESH)
                && self.drains_at.len() < TX_QUEUE_LEN)
    }

    fn tx_payload(&self, frame: &CanFrame) -> Result<[u8; jcan::SEND_LEN]> {
        self.require_running()?;
        if self.tx_reports_ambiguous {
            return Err(XcanError::TxUndrained);
        }
        if self.config.modes.listen_only {
            return Err(XcanError::InvalidArgument(
                "cannot send in listen-only mode".into(),
            ));
        }
        jcan::encode_frame(frame, self.config.modes.fd)
    }

    fn submit_frame(&mut self, frame: &CanFrame, payload: &[u8], timeout: Duration) -> Result<()> {
        let duration = Duration::from_nanos(jcan::max_frame_ns(frame, &self.config));
        self.execute_with_timeout(jcan::MODULE_CAN, jcan::CAN_SEND, payload, timeout)?;
        let now = Instant::now();
        let start = self.drains_at.back().map_or(now, |&at| at.max(now));
        self.drains_at.push_back(start + duration);
        self.in_flight.push_back(frame.clone());
        self.last_sent = Some(now);
        Ok(())
    }

    /// Report accepted frames that can no longer be in the device's queue.
    fn check_dropped(&mut self) -> Result<()> {
        let overdue = |time: Option<Instant>| time.is_none_or(|time| time.elapsed() > DONE_OVERDUE);
        if !overdue(self.last_sent) || !overdue(self.last_done) {
            return Ok(());
        }
        // Without an acknowledging node the queued frames are still being repeated.
        let queued = if self.disturbed { TX_QUEUE_LEN } else { 0 };
        let dropped = self.in_flight.len().saturating_sub(queued);
        if dropped == 0 {
            return Ok(());
        }
        self.in_flight.truncate(queued);
        Err(XcanError::JcanTxDropped(dropped))
    }
}

impl<B: BulkTransport> CanBus for JcanBus<B> {
    /// Hand a frame to the device, waiting up to one second for room in its queue.
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        let payload = self.tx_payload(frame)?;
        let deadline = Instant::now() + SEND_TIMEOUT;
        let mut wait = Duration::ZERO;
        loop {
            // The estimate needs every report that has arrived.
            while self.pump(std::mem::take(&mut wait))? {
                if Instant::now() >= deadline {
                    return Err(send_timeout());
                }
            }
            if self.state == CanState::BusOff {
                return Err(io::Error::new(
                    io::ErrorKind::NetworkDown,
                    "CAN controller is in bus-off; restart the channel",
                )
                .into());
            }
            if self.has_room() {
                break;
            }
            if Instant::now() >= deadline {
                return Err(send_timeout());
            }
            wait = SEND_POLL;
        }

        self.submit_frame(frame, &payload, COMMAND_TIMEOUT)
    }

    fn try_send(&mut self, frame: &CanFrame) -> Result<bool> {
        self.require_running()?;
        let deadline = Instant::now() + TRY_SEND_DRAIN;
        // Apply the same pacing estimate only after consuming all ready reports.
        while self.pump(Duration::ZERO)? {
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
        if self.state == CanState::BusOff {
            return Err(XcanError::BusOff);
        }
        if !self.has_room() {
            return Ok(false);
        }
        let payload = self.tx_payload(frame)?;
        self.submit_frame(frame, &payload, TRY_SEND_COMMAND)?;
        Ok(true)
    }

    fn counted_tx_echoes(&self) -> bool {
        true
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        self.require_running()?;
        let start = Instant::now();
        loop {
            if let Some(frame) = self.backlog.pop_front() {
                return Ok(Some(frame));
            }
            if !self.pump(timeout.saturating_sub(start.elapsed()))? {
                self.check_dropped()?;
                return Ok(None);
            }
            if start.elapsed() >= timeout {
                return Ok(self.backlog.pop_front());
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.running = false;
        self.state = CanState::Stopped;
        self.counters = (0, 0);
        self.counters_reported = false;
        self.load = None;
        self.in_flight.clear();
        self.drains_at.clear();
        self.last_sent = None;
        self.last_done = None;
        self.last_other_traffic = None;
        self.disturbed = false;
        self.tx_reports_ambiguous = false;
        self.backlog.clear();
        self.execute(jcan::MODULE_CAN, jcan::CAN_STOP, &[])
    }

    fn restart(&mut self) -> Result<()> {
        Self::restart(self)
    }

    fn status(&mut self) -> Result<BusStatus> {
        Ok(BusStatus {
            state: Some(self.state),
            tx_errors: self.counters_reported.then_some(u32::from(self.counters.0)),
            rx_errors: self.counters_reported.then_some(u32::from(self.counters.1)),
            device_rx_drops: None,
            load: self
                .load
                .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
                .map(|(value, _)| BusLoad::DeviceReported(value)),
        })
    }

    fn receive_drops(&self) -> u64 {
        self.backlog.dropped()
    }
}

impl<B: BulkTransport> Drop for JcanBus<B> {
    fn drop(&mut self) {
        if self.running {
            let _ = self.stop();
        }
    }
}

fn drain(bulk: &impl BulkTransport) -> Result<()> {
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut buffer = [0; BUFFER_LEN];
    while Instant::now() < deadline {
        match bulk.bulk_in(&mut buffer, DRAIN_IDLE) {
            Ok(_) => {}
            Err(XcanError::Timeout { .. }) => break,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Build an error frame as Linux `can/error.h` defines it, like X-CAN sends them.
fn error_frame(mut id: u32, mut data: [u8; 8], counters: Option<(u8, u8)>) -> CanFrame {
    const ERROR_COUNTERS: u32 = 0x200;
    if let Some(known) = counters {
        (data[6], data[7]) = known;
        id |= ERROR_COUNTERS;
    }
    CanFrame {
        id,
        extended: false,
        rtr: false,
        error: true,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Error,
        timestamp_us: None,
        data: data.to_vec(),
    }
}

fn state_frame(state: CanState, counters: Option<(u8, u8)>) -> CanFrame {
    const ERROR_CONTROLLER: u32 = 0x04;
    let (tx, rx) = counters.unwrap_or_default();
    let bits = |limit: u8, rx_bit: u8, tx_bit: u8| {
        (if rx >= limit { rx_bit } else { 0 }) | (if tx >= limit { tx_bit } else { 0 })
    };
    let (id, detail) = match state {
        CanState::BusOff => (ERROR_BUS_OFF, 0),
        CanState::ErrorPassive => (ERROR_CONTROLLER, bits(128, 0x10, 0x20)),
        CanState::ErrorWarning => (ERROR_CONTROLLER, bits(96, 0x04, 0x08)),
        CanState::ErrorActive | CanState::Stopped => (ERROR_CONTROLLER, 0x40),
    };
    error_frame(id, [0, detail, 0, 0, 0, 0, 0, 0], counters)
}

fn bus_error_frame(code: u8, counters: Option<(u8, u8)>) -> CanFrame {
    const ERROR_PROTOCOL: u32 = 0x08;
    const ERROR_ACK: u32 = 0x20;
    const ERROR_BUS: u32 = 0x80;
    let (id, kind, location) = match code {
        1 => (ERROR_PROTOCOL, 0x04, 0),
        2 => (ERROR_PROTOCOL, 0x02, 0),
        3 => (ERROR_ACK, 0, 0),
        4 => (ERROR_PROTOCOL, 0x10, 0),
        5 => (ERROR_PROTOCOL, 0x08, 0),
        6 => (ERROR_PROTOCOL, 0, 0x08),
        _ => (ERROR_PROTOCOL, 0, 0),
    };
    error_frame(id | ERROR_BUS, [0, 0, kind, location, 0, 0, 0, 0], counters)
}
