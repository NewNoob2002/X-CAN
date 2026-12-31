use std::time::{Duration, UNIX_EPOCH};

use xcan_core::capture::{CaptureFormat, CapturedFrame, parse_transmit_frame};
use xcan_core::session::SessionBatch;
use xcan_core::stream::StreamStats;
use xcan_core::{CanFrame, XcanError};

use crate::bridge::SessionBridge;
use crate::i18n::{Lang, LangArg};
use crate::model::{
    BusStatus, DisplayFilter, DisplayView, FilterIdType, GuiState, InputError, LIVE_FRAME_CAPACITY,
    LiveState, RecordingState, RecordingStatus, SessionState, SetupState, Source, ThemeMode,
    Totals, UsbChannel,
};
use crate::tx::{FrameKind, JobStatus, PeriodicDraft, TxDraft};

fn frame(text: &str) -> CanFrame {
    parse_transmit_frame(text).unwrap()
}

fn batch(state: SessionState, frames: impl IntoIterator<Item = CanFrame>) -> SessionBatch {
    let frames: Vec<_> = frames
        .into_iter()
        .map(|frame| CapturedFrame {
            frame,
            host_time: UNIX_EPOCH,
        })
        .collect();
    SessionBatch {
        source: None,
        state,
        bus: BusStatus::default(),
        totals: Totals {
            rx: frames.len() as u64,
            ..Totals::default()
        },
        frames,
        events: Vec::new(),
        ids: None,
    }
}

fn draft() -> TxDraft {
    TxDraft {
        id: "0x123".into(),
        payload: "AA.01".into(),
        ..TxDraft::default()
    }
}

#[test]
fn discovery_preselects_usb_serial_and_checks_adapter_settings_before_open() {
    let jcan = Source::Jcan("JC123".into());
    let xcan = Source::Xcan("XC123".into());
    let mut setup = SetupState {
        serial_hint: Some("jc123".into()),
        ..SetupState::default()
    };
    assert!(matches!(setup.session_config(), Err(InputError::NoSource)));
    setup.set_sources(vec![xcan.clone(), jcan.clone(), jcan.clone()]);
    assert_eq!(setup.sources, [xcan.clone(), jcan.clone()]);
    assert_eq!(setup.selected, Some(jcan));
    assert!(!setup.usb.listen_only);
    setup.usb.jcan_termination = Some(true);
    setup.usb.data_bitrate = Some(5_000_000);
    assert_eq!(
        setup.session_config().unwrap().usb.jcan_termination,
        Some(true)
    );
    setup.selected = Some(xcan);
    assert!(matches!(
        setup.session_config(),
        Err(InputError::DataBitrate)
    ));
    setup.usb.data_bitrate = Some(4_000_000);
    assert_eq!(setup.session_config().unwrap().usb.jcan_termination, None);
    setup.usb.nominal_bitrate = 0;
    assert!(matches!(
        setup.session_config(),
        Err(InputError::NominalBitrate)
    ));
    setup.usb.nominal_bitrate = 500_000;
    setup.usb.data_bitrate = None;
    setup.usb.data_sample_point = Some(750);
    assert!(matches!(
        setup.session_config(),
        Err(InputError::DataSamplePoint)
    ));
}

#[test]
fn display_filter_combines_mask_and_id_type_and_defaults_to_exact_id() {
    let matching = frame("123#AA");
    let extended = frame("00000123#AA");
    let masked = DisplayFilter::parse("0x120", "7F0", FilterIdType::Standard).unwrap();
    assert!(masked.matches(&matching));
    assert!(!masked.matches(&extended));
    assert!(!masked.matches(&frame("133#AA")));
    let exact = DisplayFilter::parse("123", "", FilterIdType::Any).unwrap();
    assert!(exact.matches(&matching));
    assert!(exact.matches(&extended));
    assert!(!exact.matches(&frame("00001123#AA")));
    assert!(
        DisplayFilter::parse("", "", FilterIdType::Extended)
            .unwrap()
            .matches(&extended)
    );
    assert!(matches!(
        DisplayFilter::parse("", "7F0", FilterIdType::Any),
        Err(InputError::MaskWithoutId)
    ));
    assert!(matches!(
        DisplayFilter::parse("800", "", FilterIdType::Standard),
        Err(InputError::Id)
    ));
    assert!(matches!(
        DisplayFilter::parse("1", "800", FilterIdType::Standard),
        Err(InputError::Mask)
    ));
    assert!(matches!(
        DisplayFilter::parse("+1", "", FilterIdType::Any),
        Err(InputError::Id)
    ));
}

#[test]
fn pause_freezes_display_while_batches_and_counters_continue() {
    let mut live = LiveState::opening(Source::Xcan("serial".into()), UsbChannel::default());
    live.apply_batch(batch(SessionState::Running, [frame("100#10")]));
    live.display.set_paused(true);
    let mut next = batch(SessionState::Running, [frame("101#20"), frame("102#30")]);
    next.totals.rx = 3;
    next.totals.recording_drops = 1;
    live.apply_batch(next);
    assert_eq!(
        live.display.visible_frames().next_back().unwrap().frame.id,
        0x100
    );
    assert_eq!(live.totals.rx, 3);
    assert_eq!(live.totals.recording_drops, 1);
    live.display.filter = DisplayFilter::parse("102", "", FilterIdType::Any).unwrap();
    assert_eq!(live.display.visible_frames().count(), 0);
    live.display.set_paused(false);
    assert_eq!(
        live.display.visible_frames().next().unwrap().frame.id,
        0x102
    );
    assert!(live.display.follow_tail);
    live.display.clear();
    assert_eq!(live.display.visible_frames().count(), 0);
    assert_eq!(live.totals.rx, 3);
}

#[test]
fn frame_ring_keeps_the_latest_capacity_frames() {
    let mut live = LiveState::opening(Source::Xcan("serial".into()), UsbChannel::default());
    let template = frame("00000100#AA");
    let frames = (0..LIVE_FRAME_CAPACITY + 3).map(|id| CanFrame {
        id: id as u32,
        ..template.clone()
    });
    live.apply_batch(batch(SessionState::Running, frames));
    assert_eq!(live.display.evicted_frames(), 3);
    assert_eq!(live.display.visible_frames().count(), LIVE_FRAME_CAPACITY);
    assert_eq!(live.display.visible_frames().next().unwrap().frame.id, 3);
}

#[test]
fn id_snapshot_orders_keys_and_preserves_diff_across_rtr_and_display_clear() {
    let mut live = LiveState::opening(Source::Xcan("serial".into()), UsbChannel::default());
    live.display.view = DisplayView::PerId;
    let mut stats = StreamStats::new();
    let mut first = frame("123##0");
    first.data = vec![0; 64];
    first.timestamp_us = Some(10);
    let mut remote = frame("123#R4");
    remote.timestamp_us = Some(11);
    let mut changed = first.clone();
    changed.data[0] = 1;
    changed.data[63] = 1;
    changed.timestamp_us = Some(12);
    for input in [
        &frame("00000123#AA"),
        &first,
        &remote,
        &changed,
        &frame("001#"),
    ] {
        stats.record(input);
    }
    let mut snapshot = batch(SessionState::Running, []);
    snapshot.ids = Some(stats.entries().clone());
    live.apply_batch(snapshot);
    let rows = live.display.visible_ids().collect::<Vec<_>>();
    assert_eq!(
        rows.iter()
            .map(|row| (row.id, row.extended))
            .collect::<Vec<_>>(),
        [(1, false), (0x123, false), (0x123, true)]
    );
    assert_eq!(rows[1].count, 3);
    assert_eq!(rows[1].period, Some(Duration::from_micros(1)));
    assert_eq!(rows[1].changed_bytes, 1 | (1 << 63));
    assert_eq!(rows[1].last_frame, changed);
    live.display.set_paused(true);
    changed.data[63] = 2;
    stats.record(&changed);
    let mut snapshot = batch(SessionState::Running, []);
    snapshot.ids = Some(stats.entries().clone());
    live.apply_batch(snapshot);
    assert_eq!(live.display.visible_ids().nth(1).unwrap().count, 3);
    live.display.set_paused(false);
    assert_eq!(live.display.visible_ids().nth(1).unwrap().count, 4);
    live.display.clear();
    assert_eq!(live.display.visible_ids().len(), 0);
    changed.data[1] = 1;
    stats.record(&changed);
    let mut snapshot = batch(SessionState::Running, []);
    snapshot.ids = Some(stats.entries().clone());
    live.apply_batch(snapshot);
    let row = live.display.visible_ids().next().unwrap();
    assert_eq!((row.count, row.changed_bytes), (1, 2));
}

#[test]
fn tx_draft_validates_frame_kind_id_payload_and_encoded_dlc() {
    let mut tx = draft();
    let classic = tx.validate().unwrap();
    assert_eq!(classic.data, [0xaa, 1]);
    tx.dlc = Some(1);
    assert!(matches!(tx.validate(), Err(InputError::Dlc)));
    tx.dlc = None;
    for payload in ["F", "R8", "#0AA", "AA..BB", "GG"] {
        tx.payload = payload.into();
        assert!(matches!(tx.validate(), Err(InputError::Payload)));
    }
    tx.id = "1FFFFFFF".into();
    tx.payload.clear();
    assert!(matches!(tx.validate(), Err(InputError::Id)));
    tx.extended = true;
    tx.kind = FrameKind::Rtr;
    tx.dlc = Some(8);
    let rtr = tx.validate().unwrap();
    assert!(rtr.rtr && rtr.extended);
    assert_eq!(rtr.data.len(), 8);
    tx.payload = "AA".into();
    assert!(matches!(tx.validate(), Err(InputError::RtrPayload)));
    tx.kind = FrameKind::FdBrs;
    tx.dlc = Some(9);
    tx.payload = "AB".repeat(12);
    let fd = tx.validate().unwrap();
    assert!(fd.fd && fd.brs);
    tx.kind = FrameKind::Fd;
    assert!(!tx.validate().unwrap().brs);
    tx.payload = "AB".repeat(9);
    assert!(matches!(tx.validate(), Err(InputError::Payload)));
}

#[test]
fn periodic_job_confirms_the_current_definition_and_validates_bounds() {
    let mut live = LiveState::opening(Source::Xcan("serial".into()), UsbChannel::default());
    let mut bridge = SessionBridge::default();
    let mut job = PeriodicDraft {
        frame: draft(),
        period_ms: 0,
        count: None,
    };
    assert!(matches!(
        live.tx.add_job(job.clone()),
        Err(InputError::Period)
    ));
    job.period_ms = 10;
    job.count = Some(0);
    assert!(matches!(
        live.tx.add_job(job.clone()),
        Err(InputError::Count)
    ));
    job.count = Some(4);
    let slot = live.tx.add_job(job.clone()).unwrap();
    assert!(matches!(
        bridge.confirm_start(&mut live, slot),
        Err(InputError::StartConfirmation)
    ));
    live.tx.request_start(slot).unwrap();
    job.period_ms = 20;
    bridge.edit_job(&mut live, slot, job).unwrap();
    assert_eq!(live.tx.start_confirmation(), None);
    live.tx.request_start(slot).unwrap();
    assert!(matches!(
        bridge.confirm_start(&mut live, slot),
        Err(InputError::NotRunning)
    ));
    live.apply_batch(batch(SessionState::BusOff, []));
    assert_eq!(live.tx.start_confirmation(), None);
    assert!(matches!(
        live.tx.job(slot).unwrap().status,
        JobStatus::Stopped
    ));
    bridge.stop_job(&mut live, slot, true).unwrap();
    assert!(live.tx.jobs().is_empty());
}

#[test]
fn overwrite_is_explicit_and_bound_to_the_original_recording_config() {
    let mut record = RecordingState::default();
    let safe = record.config(false).unwrap();
    assert!(!safe.overwrite);
    assert!(matches!(
        record.config(true),
        Err(InputError::OverwriteConfirmation)
    ));
    record.apply_started(
        safe,
        Err(XcanError::Recording(
            std::io::ErrorKind::AlreadyExists.into(),
        )),
    );
    assert!(matches!(
        record.status,
        RecordingStatus::ConfirmOverwrite(_)
    ));
    assert!(record.config(true).unwrap().overwrite);
    record.format = CaptureFormat::Jsonl;
    assert!(matches!(
        record.config(true),
        Err(InputError::OverwriteConfirmation)
    ));
    record.format = CaptureFormat::Csv;
    record.path = "other.csv".into();
    assert!(matches!(
        record.config(true),
        Err(InputError::OverwriteConfirmation)
    ));
    record.cancel_overwrite();
    let safe = record.config(false).unwrap();
    record.apply_started(safe, Ok(()));
    assert!(matches!(record.status, RecordingStatus::Active));
    record.apply_finished(Ok(13));
    assert_eq!(record.flushed_frames, Some(13));
    assert!(matches!(record.status, RecordingStatus::Finished));
}

#[test]
fn locale_precedence_and_preferences_preserve_live_state() {
    assert_eq!(
        Lang::detect_from_sources(Some(" C "), Some("zh_CN.UTF-8"), None, None),
        Lang::En
    );
    assert_eq!(
        Lang::detect_from_sources(Some(" "), Some("ZH-Hant-HK"), Some("en"), None),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect_from_sources(None, None, Some("zh@pinyin"), Some("en")),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect_from_sources(None, None, None, Some("zh-TW")),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect_from_sources(None, None, Some("zhong"), None),
        Lang::En
    );
    assert_eq!(Lang::resolve(LangArg::En), Lang::En);
    assert_eq!(Lang::resolve(LangArg::Zh), Lang::Zh);
    let mut state = GuiState::new(Lang::En, None);
    let mut live = LiveState::opening(Source::SocketCan("can0".into()), UsbChannel::default());
    live.apply_batch(batch(SessionState::Running, [frame("311#01")]));
    state.live = Some(live);
    state.lang = Lang::Zh;
    state.theme = ThemeMode::Dark;
    let live = state.live.unwrap();
    assert_eq!(live.totals.rx, 1);
    assert_eq!(
        live.display.visible_frames().next().unwrap().frame.id,
        0x311
    );
    assert!(
        live.socketcan_tx_notice(state.lang)
            .unwrap()
            .contains("SocketCAN")
    );
    assert!(
        Lang::En
            .text()
            .socketcan_tx_notice
            .contains("kernel driver")
    );
}
