//! Bidirectional frame comparison for X-CAN and JCAN on an isolated CAN bus.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::protocol::gs_usb::{CAN_EFF_MASK, CAN_SFF_MASK, dlc_to_len};
use crate::{CanBus, CanFrame, FrameDirection, Result, XcanError};

const POLL: Duration = Duration::from_millis(2);
// JCAN reports on a 100 ms cadence and waits 300 ms of inactivity to declare a drop.
const FINAL_DRAIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestDirection {
    Both,
    XcanToJcan,
    JcanToXcan,
}

#[derive(Debug, Clone, Copy)]
pub struct CanTestOptions {
    pub direction: TestDirection,
    /// Frames per selected direction.
    pub count: u32,
    /// Per-direction rate in frames per second. Zero allows the fastest rate of the adapters.
    pub rate: u32,
    pub fd: bool,
    pub seed: u64,
}

#[derive(Debug)]
pub struct DirectionReport {
    pub sent: usize,
    pub received: usize,
    pub matched: usize,
    /// Missing frames with no matching receive or confirmed JCAN transmit drop.
    pub lost: usize,
    /// Unexpected frames, including frames whose contents differ from those sent.
    pub mismatched: usize,
}

#[derive(Debug, Default)]
pub struct AdapterReport {
    pub echoes: usize,
    pub errors: usize,
    pub first_error: Option<String>,
}

#[derive(Debug)]
pub struct CanTestReport {
    pub xcan_to_jcan: DirectionReport,
    pub jcan_to_xcan: DirectionReport,
    pub xcan: AdapterReport,
    pub jcan: AdapterReport,
    pub jcan_tx_dropped: usize,
}

impl CanTestReport {
    /// Allow up to one percent of accepted JCAN sends to be lost, with a one-frame minimum.
    pub fn jcan_loss_limit(&self) -> usize {
        (self.jcan_to_xcan.sent / 100).max(1)
    }

    pub fn passed(&self) -> bool {
        let fwd = &self.xcan_to_jcan;
        let rev = &self.jcan_to_xcan;
        let received = if rev.sent == 0 {
            fwd.matched
        } else {
            rev.matched
        };
        received > 0
            && self.jcan_tx_dropped <= self.jcan_loss_limit()
            && fwd.lost == 0
            && fwd.mismatched == 0
            && rev.lost == 0
            && rev.mismatched == 0
            && self.xcan.errors == 0
            && self.jcan.errors == 0
            && self.xcan.echoes == fwd.sent
            && self.jcan.echoes.saturating_add(self.jcan_tx_dropped) == rev.sent
            && rev.matched.saturating_add(self.jcan_tx_dropped) == rev.sent
    }
}

/// Exercise two running CAN channels. Controller and I/O failures are included in the report.
pub fn run_can_test(
    xcan: &mut dyn CanBus,
    jcan: &mut dyn CanBus,
    options: CanTestOptions,
) -> Result<CanTestReport> {
    if options.count == 0 {
        return Err(XcanError::InvalidArgument(
            "CAN test count must be positive".into(),
        ));
    }
    let interval = if options.rate == 0 {
        Duration::ZERO
    } else {
        Duration::from_nanos(1_000_000_000u64.div_ceil(u64::from(options.rate)))
    };
    let mut pair = BusPair {
        xcan: Adapter::new(xcan, false),
        jcan: Adapter::new(jcan, true),
    };
    let mut rng = FrameGenerator(options.seed);
    for index in 0..options.count {
        let next_send = Instant::now() + interval;
        if options.direction != TestDirection::JcanToXcan
            && !pair.xcan.send(rng.frame(index, options.fd))
        {
            break;
        }
        if options.direction != TestDirection::XcanToJcan
            && !pair.jcan.send(rng.frame(index, options.fd))
        {
            break;
        }
        pair.drain(Duration::ZERO);
        pair.drain_until(next_send, true);
        if pair.xcan.recv_failed || pair.jcan.recv_failed {
            break;
        }
    }
    pair.drain_until(Instant::now() + FINAL_DRAIN, false);
    Ok(CanTestReport {
        xcan_to_jcan: pair.xcan.outgoing.report(0),
        jcan_to_xcan: pair.jcan.outgoing.report(pair.jcan.dropped),
        xcan: pair.xcan.report,
        jcan: pair.jcan.report,
        jcan_tx_dropped: pair.jcan.dropped,
    })
}

struct BusPair<'a> {
    xcan: Adapter<'a>,
    jcan: Adapter<'a>,
}

impl BusPair<'_> {
    fn drain(&mut self, wait: Duration) {
        self.xcan.drain(&mut self.jcan.outgoing, wait);
        self.jcan.drain(&mut self.xcan.outgoing, Duration::ZERO);
        if self.xcan.recv_failed && !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }

    fn drain_until(&mut self, deadline: Instant, sending: bool) {
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            if (self.xcan.recv_failed && self.jcan.recv_failed)
                || (sending && (self.xcan.recv_failed || self.jcan.recv_failed))
            {
                break;
            }
            self.drain(remaining.min(POLL));
        }
    }
}

struct Adapter<'a> {
    bus: &'a mut dyn CanBus,
    is_jcan: bool,
    outgoing: Traffic,
    report: AdapterReport,
    dropped: usize,
    recv_failed: bool,
}

impl<'a> Adapter<'a> {
    fn new(bus: &'a mut dyn CanBus, is_jcan: bool) -> Self {
        Self {
            bus,
            is_jcan,
            outgoing: Traffic::default(),
            report: AdapterReport::default(),
            dropped: 0,
            recv_failed: false,
        }
    }

    fn error(&mut self, describe: impl FnOnce() -> String) {
        self.report.errors += 1;
        self.report.first_error.get_or_insert_with(describe);
    }

    fn send(&mut self, frame: CanFrame) -> bool {
        match self.bus.send(&frame) {
            Ok(()) => {
                self.outgoing.sent(frame, !self.is_jcan);
                true
            }
            Err(error) => {
                self.error(|| format!("send: {error}"));
                false
            }
        }
    }

    fn drain(&mut self, incoming: &mut Traffic, mut wait: Duration) {
        if self.recv_failed {
            return;
        }
        // Bound each batch so traffic on one endpoint cannot starve the other.
        for _ in 0..64 {
            let frame = match self.bus.recv(std::mem::take(&mut wait)) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(XcanError::JcanTxDropped(count)) if self.is_jcan => {
                    self.dropped = self.dropped.saturating_add(count);
                    continue;
                }
                Err(error) => {
                    self.error(|| format!("receive: {error}"));
                    self.recv_failed = true;
                    break;
                }
            };
            if frame.overflow {
                self.error(|| "CAN receive overflow".into());
            }
            match frame.direction {
                FrameDirection::TxEcho => self.report.echoes += 1,
                FrameDirection::Rx => incoming.received(frame, self.is_jcan),
                FrameDirection::Error => {
                    // JCAN reports transitions back to error-active as status frames.
                    const CONTROLLER_WITH_COUNTERS: u32 = 0x204;
                    const ERROR_ACTIVE: u8 = 0x40;
                    if frame.id != CONTROLLER_WITH_COUNTERS
                        || frame.data.get(1) != Some(&ERROR_ACTIVE)
                    {
                        self.error(|| {
                            format!("CAN error frame {:#x} {:02x?}", frame.id, frame.data)
                        });
                    }
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct FrameKey {
    id: u32,
    extended: bool,
    rtr: bool,
    fd: bool,
    brs: bool,
    esi: bool,
    data: Vec<u8>,
}

impl FrameKey {
    fn new(frame: CanFrame, jcan_receiver: bool) -> Self {
        Self {
            id: frame.id,
            extended: frame.extended,
            rtr: frame.rtr,
            fd: frame.fd,
            brs: frame.brs,
            esi: frame.esi,
            // JCAN always reports DLC 0 for received remote frames.
            data: if frame.rtr && jcan_receiver {
                Vec::new()
            } else {
                frame.data
            },
        }
    }
}

#[derive(Default)]
struct Traffic {
    sent: usize,
    received: usize,
    matched: usize,
    pending: HashMap<FrameKey, usize>,
}

impl Traffic {
    fn sent(&mut self, frame: CanFrame, jcan_receiver: bool) {
        self.sent += 1;
        *self
            .pending
            .entry(FrameKey::new(frame, jcan_receiver))
            .or_default() += 1;
    }

    fn received(&mut self, frame: CanFrame, jcan_receiver: bool) {
        self.received += 1;
        if let std::collections::hash_map::Entry::Occupied(mut entry) =
            self.pending.entry(FrameKey::new(frame, jcan_receiver))
        {
            self.matched += 1;
            *entry.get_mut() -= 1;
            if *entry.get() == 0 {
                entry.remove();
            }
        }
    }

    fn report(&self, known_drops: usize) -> DirectionReport {
        let mismatched = self.received - self.matched;
        DirectionReport {
            sent: self.sent,
            received: self.received,
            matched: self.matched,
            lost: (self.sent - self.matched).saturating_sub(known_drops),
            mismatched,
        }
    }
}

struct FrameGenerator(u64);

impl FrameGenerator {
    fn next(&mut self) -> u64 {
        // SplitMix64 gives reproducible traffic, including when the seed is zero.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn frame(&mut self, index: u32, allow_fd: bool) -> CanFrame {
        // Cycle through every frame type so short runs cover all enabled formats.
        let format = index % if allow_fd { 6 } else { 4 };
        let extended = format % 2 != 0;
        let rtr = matches!(format, 2 | 3);
        let fd = format >= 4;
        let id = self.next() as u32 & if extended { CAN_EFF_MASK } else { CAN_SFF_MASK };
        let dlc = (self.next() % if fd { 16 } else { 9 }) as u8;
        let length = dlc_to_len(dlc, fd).expect("generated DLC is in range");
        CanFrame {
            id,
            extended,
            rtr,
            error: false,
            fd,
            brs: fd && self.next() & 1 != 0,
            esi: false,
            overflow: false,
            direction: FrameDirection::TxEcho,
            timestamp_us: None,
            data: if rtr {
                vec![0; length]
            } else {
                (0..length).map(|_| self.next() as u8).collect()
            },
        }
    }
}
