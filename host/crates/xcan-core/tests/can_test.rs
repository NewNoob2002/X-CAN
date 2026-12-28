use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use xcan_core::can_test::{CanTestOptions, TestDirection, run_can_test};
use xcan_core::{CanBus, CanFrame, FrameDirection, Result, XcanError};

#[derive(Clone, Copy)]
enum Fault {
    Drop,
    JcanDrop,
    CorruptRemoteDlc,
    CorruptData,
}

#[derive(Default)]
struct Link {
    queues: [VecDeque<Result<CanFrame>>; 2],
    sent: [Vec<CanFrame>; 2],
    faults: [VecDeque<Option<Fault>>; 2],
}

struct FakeBus {
    side: usize,
    link: Arc<Mutex<Link>>,
}

impl CanBus for FakeBus {
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        let mut link = self.link.lock().unwrap();
        link.sent[self.side].push(frame.clone());
        let fault = link.faults[self.side].pop_front().flatten();
        if matches!(fault, Some(Fault::JcanDrop)) {
            link.queues[self.side].push_back(Err(XcanError::JcanTxDropped(1)));
            return Ok(());
        }
        let mut echo = frame.clone();
        echo.direction = FrameDirection::TxEcho;
        link.queues[self.side].push_back(Ok(echo));
        if !matches!(fault, Some(Fault::Drop)) {
            let mut received = frame.clone();
            received.direction = FrameDirection::Rx;
            received.timestamp_us = Some(7);
            if self.side == 0 && received.rtr {
                received.data.clear();
            }
            match fault {
                Some(Fault::CorruptRemoteDlc) => {
                    assert!(received.rtr);
                    received.data.resize((received.data.len() + 1) % 9, 0);
                }
                Some(Fault::CorruptData) => {
                    assert!(!received.rtr);
                    if let Some(first) = received.data.first_mut() {
                        *first ^= 0xff;
                    } else {
                        received.data.push(0xff);
                    }
                }
                _ => {}
            }
            link.queues[1 - self.side].push_back(Ok(received));
        }
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        let event = self.link.lock().unwrap().queues[self.side].pop_front();
        if event.is_none() && !timeout.is_zero() {
            std::thread::sleep(timeout);
        }
        event.transpose()
    }

    fn stop(&mut self) -> Result<()> {
        Ok(())
    }
}

fn bench(link: Link) -> (FakeBus, FakeBus) {
    let link = Arc::new(Mutex::new(link));
    (
        FakeBus {
            side: 0,
            link: Arc::clone(&link),
        },
        FakeBus { side: 1, link },
    )
}

const OPTIONS: CanTestOptions = CanTestOptions {
    direction: TestDirection::Both,
    count: 12,
    rate: 0,
    fd: true,
    seed: 0,
};

#[test]
fn bidirectional_test_accepts_only_confirmed_jcan_loss_and_ignores_its_remote_dlc() {
    let (mut xcan, mut jcan) = bench(Link {
        faults: [VecDeque::new(), [Some(Fault::JcanDrop)].into()],
        ..Link::default()
    });
    let report = run_can_test(&mut xcan, &mut jcan, OPTIONS).unwrap();
    assert!(report.passed(), "{report:?}");
    assert_eq!(report.jcan_tx_dropped, 1);
    assert_eq!(report.jcan_to_xcan.sent, 12);
    assert_eq!(report.jcan_to_xcan.received, 11);
    assert_eq!(report.jcan.echoes, 11);
    assert_eq!(report.xcan_to_jcan.sent, 12);
    assert_eq!(report.xcan_to_jcan.received, 12);
    assert_eq!(report.xcan_to_jcan.mismatched, 0);
    assert_eq!(report.xcan.echoes, 12);
    for frames in &xcan.link.lock().unwrap().sent {
        assert!(
            frames
                .iter()
                .any(|frame| frame.rtr && !frame.data.is_empty())
        );
        for extended in [false, true] {
            for (rtr, fd) in [(false, false), (true, false), (false, true)] {
                assert!(
                    frames
                        .iter()
                        .any(|frame| (frame.extended, frame.rtr, frame.fd) == (extended, rtr, fd))
                );
            }
        }
    }
}

#[test]
fn counts_missing_and_corrupt_frames_separately_from_echoes() {
    let (mut xcan, mut jcan) = bench(Link {
        faults: [
            [Some(Fault::Drop), Some(Fault::CorruptData)].into(),
            VecDeque::new(),
        ],
        ..Link::default()
    });
    let report = run_can_test(&mut xcan, &mut jcan, OPTIONS).unwrap();
    assert!(!report.passed());
    assert_eq!(report.xcan_to_jcan.lost, 1);
    assert_eq!(report.xcan_to_jcan.mismatched, 1);
    assert_eq!(report.xcan_to_jcan.matched, 10);
    assert_eq!(report.xcan_to_jcan.received, 11);
    assert_eq!(report.xcan.echoes, 12);
    assert_eq!(report.jcan_tx_dropped, 0);
}

#[test]
fn reverse_only_test_checks_remote_dlc_received_by_xcan() {
    let (mut xcan, mut jcan) = bench(Link {
        faults: [
            VecDeque::new(),
            [None, None, Some(Fault::CorruptRemoteDlc)].into(),
        ],
        ..Link::default()
    });
    let options = CanTestOptions {
        fd: false,
        direction: TestDirection::JcanToXcan,
        ..OPTIONS
    };
    let report = run_can_test(&mut xcan, &mut jcan, options).unwrap();
    assert!(!report.passed());
    assert_eq!(report.xcan_to_jcan.sent, 0);
    assert_eq!(report.jcan_to_xcan.mismatched, 1);
    assert_eq!(report.jcan_to_xcan.lost, 0);
    assert!(
        jcan.link.lock().unwrap().sent[1]
            .iter()
            .all(|frame| !frame.fd)
    );
}
