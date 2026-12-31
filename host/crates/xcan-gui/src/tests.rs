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
fn rescan_normalizes_settings_when_replacing_a_removed_adapter() {
    let xcan = Source::Xcan("xcan".into());
    let jcan = Source::Jcan("jcan".into());
    let mut setup = SetupState::default();
    setup.set_sources(vec![jcan]);
    setup.usb.jcan_termination = Some(true);
    setup.usb.data_bitrate = Some(5_000_000);
    setup.usb.data_sample_point = Some(750);

    setup.set_sources(vec![xcan.clone()]);

    let config = setup.session_config().unwrap();
    assert_eq!(config.source, Some(xcan));
    assert_eq!(config.usb.jcan_termination, None);
    assert_eq!(config.usb.data_bitrate, None);
    assert_eq!(config.usb.data_sample_point, None);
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
    let paused_revision = live.display.revision();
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
    assert_eq!(live.display.revision(), paused_revision);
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

    let revision = live.display.revision();
    live.apply_batch(batch(SessionState::Running, [frame("123#BB")]));
    assert_ne!(live.display.revision(), revision);
    assert_eq!(live.display.live_ring_len(), LIVE_FRAME_CAPACITY);
    assert_eq!(
        live.display
            .live_frame_at(LIVE_FRAME_CAPACITY - 1)
            .unwrap()
            .0,
        LIVE_FRAME_CAPACITY as u64 + 4
    );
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

#[test]
#[allow(clippy::too_many_lines)]
fn md3_theme_tokens_meet_wcag_aa_contrast_in_light_and_dark_modes() {
    use crate::theme::{Md3Palette, apply_palette_to_theme_color, contrast_ratio};
    use gpui_component::ThemeColor;

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let p = Md3Palette::for_mode(mode);

        // Normal text foreground/background pairs must meet WCAG AA >= 4.5:1
        let text_pairs = [
            ("on_surface / surface", p.on_surface, p.surface),
            (
                "on_surface / surface_container_low",
                p.on_surface,
                p.surface_container_low,
            ),
            (
                "on_surface / surface_container_default",
                p.on_surface,
                p.surface_container_default,
            ),
            (
                "on_surface / surface_container_high",
                p.on_surface,
                p.surface_container_high,
            ),
            (
                "on_surface_variant / surface",
                p.on_surface_variant,
                p.surface,
            ),
            (
                "on_surface_variant / surface_container_low",
                p.on_surface_variant,
                p.surface_container_low,
            ),
            (
                "on_surface_variant / surface_container_default",
                p.on_surface_variant,
                p.surface_container_default,
            ),
            ("on_primary / primary", p.on_primary, p.primary),
            (
                "on_primary_container / primary_container",
                p.on_primary_container,
                p.primary_container,
            ),
            ("on_secondary / secondary", p.on_secondary, p.secondary),
            (
                "on_secondary_container / secondary_container",
                p.on_secondary_container,
                p.secondary_container,
            ),
            ("on_tertiary / tertiary", p.on_tertiary, p.tertiary),
            (
                "on_tertiary_container / tertiary_container",
                p.on_tertiary_container,
                p.tertiary_container,
            ),
            ("on_error / error", p.on_error, p.error),
            (
                "on_error_container / error_container",
                p.on_error_container,
                p.error_container,
            ),
            (
                "on_rx_container / rx_container",
                p.on_rx_container,
                p.rx_container,
            ),
            (
                "on_tx_container / tx_container",
                p.on_tx_container,
                p.tx_container,
            ),
            (
                "on_fd_container / fd_container",
                p.on_fd_container,
                p.fd_container,
            ),
            (
                "on_brs_container / brs_container",
                p.on_brs_container,
                p.brs_container,
            ),
            (
                "on_changed_byte_container / changed_byte_container",
                p.on_changed_byte_container,
                p.changed_byte_container,
            ),
            (
                "on_warning_container / warning_container",
                p.on_warning_container,
                p.warning_container,
            ),
            (
                "on_success_container / success_container",
                p.on_success_container,
                p.success_container,
            ),
            ("on_recording / recording", p.on_recording, p.recording),
            (
                "on_recording_container / recording_container",
                p.on_recording_container,
                p.recording_container,
            ),
        ];

        for (label, fg, bg) in text_pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "{mode:?} pair `{label}` contrast {ratio:.2}:1 is below WCAG AA 4.5:1"
            );
        }

        // Non-text UI emphasis borders must meet WCAG >= 3.0:1 against their surface
        let graphic_pairs = [
            ("outline / surface", p.outline, p.surface),
            (
                "changed_byte_border / changed_byte_container",
                p.changed_byte_border,
                p.changed_byte_container,
            ),
            (
                "warning_border / warning_container",
                p.warning_border,
                p.warning_container,
            ),
        ];
        for (label, fg, bg) in graphic_pairs {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 3.0,
                "{mode:?} graphic pair `{label}` contrast {ratio:.2}:1 is below 3.0:1"
            );
        }

        // Verify ThemeColor synchronization maps all key MD3 roles cleanly
        let mut colors = ThemeColor::default();
        apply_palette_to_theme_color(&p, &mut colors);
        assert_eq!(colors.background, p.surface);
        assert_eq!(colors.foreground, p.on_surface);
        assert_eq!(colors.primary, p.primary);
        assert_eq!(colors.primary_foreground, p.on_primary);
        assert_eq!(colors.secondary, p.secondary_container);
        assert_eq!(colors.secondary_foreground, p.on_secondary_container);
        assert_eq!(colors.danger, p.error);
        assert_eq!(colors.danger_foreground, p.on_error);
        assert_eq!(colors.sidebar, p.surface_container_low);
        assert_eq!(colors.border, p.outline_variant);
    }
}

#[test]
fn formatting_helpers_cover_bitrates_frames_periods_and_payload_normalization() {
    use crate::format::{
        format_ascii_preview, format_bitrate, format_bus_load, format_can_id,
        format_channel_timing, format_dlc, format_hex_bytes, format_period, format_timestamp,
        normalize_payload_input, sync_recording_extension,
    };
    use xcan_core::BusLoad;

    assert_eq!(format_bitrate(20_000), "20k");
    assert_eq!(format_bitrate(500_000), "500k");
    assert_eq!(format_bitrate(2_000_000), "2M");
    assert_eq!(format_bitrate(33_333), "33333 bps");

    assert_eq!(format_can_id(0x1A, false), "0x01A");
    assert_eq!(format_can_id(0x1234, true), "0x00001234");

    assert_eq!(format_hex_bytes(&[]), "—");
    assert_eq!(format_hex_bytes(&[0x01, 0xAB, 0xFF]), "01 AB FF");

    assert_eq!(format_ascii_preview(b"Hi\x00!", false), "Hi.!");
    assert_eq!(format_ascii_preview(&[0; 4], true), "RTR(4)");

    assert_eq!(format_period(None), "—");
    assert_eq!(format_period(Some(Duration::from_micros(450))), "450 µs");
    assert_eq!(
        format_period(Some(Duration::from_micros(12_340))),
        "12.34 ms"
    );
    assert_eq!(format_period(Some(Duration::from_millis(250))), "250.0 ms");

    assert_eq!(format_bus_load(None), None);
    assert_eq!(
        format_bus_load(Some(BusLoad::DeviceReported(4250))),
        Some("42.50%".to_owned())
    );
    assert_eq!(
        format_bus_load(Some(BusLoad::LowerBound(85))),
        Some("≥0.85%".to_owned())
    );

    let mut f = frame("123##10102030405060708090A0B0C");
    f.timestamp_us = Some(1_234_567);
    assert_eq!(format_dlc(&f), "9");
    let captured = CapturedFrame {
        frame: f,
        host_time: UNIX_EPOCH,
    };
    assert_eq!(format_timestamp(&captured), "   1.234567s");

    let timing = format_channel_timing(
        &Source::Xcan("SN01".into()),
        &UsbChannel {
            nominal_bitrate: 500_000,
            data_bitrate: Some(2_000_000),
            sample_point: 875,
            data_sample_point: Some(750),
            ..UsbChannel::default()
        },
        Lang::En.text(),
    );
    assert_eq!(timing, "500k (87.5%) / 2M FD (75.0%)");

    assert_eq!(normalize_payload_input("01 02 aa"), "01.02.aa");
    assert_eq!(normalize_payload_input("01.02.AA"), "01.02.AA");
    assert_eq!(normalize_payload_input("1 2"), "1 2");

    assert_eq!(
        sync_recording_extension("capture.csv", CaptureFormat::Jsonl),
        "capture.jsonl"
    );
    assert_eq!(
        sync_recording_extension("trace.jsonl", CaptureFormat::Candump),
        "trace.log"
    );
    assert_eq!(
        sync_recording_extension("custom.dat", CaptureFormat::Csv),
        "custom.dat"
    );
}

#[test]
fn ui_forms_navigation_indexed_display_and_setup_normalization_work_end_to_end() {
    use crate::model::ActiveView;
    use crate::ui::state::UiFormState;

    // 1. Setup source switching normalizes JCAN-only 5M data bitrate and termination for X-CAN
    let mut setup = SetupState::default();
    let jcan = Source::Jcan("JC01".into());
    let xcan = Source::Xcan("XC01".into());
    setup.set_sources(vec![jcan.clone(), xcan.clone()]);
    setup.select_source(jcan);
    setup.set_data_bitrate(Some(5_000_000));
    setup.usb.data_sample_point = Some(750);
    setup.usb.jcan_termination = Some(true);
    assert!(setup.session_config().is_ok());

    setup.select_source(xcan);
    assert_eq!(setup.usb.data_bitrate, None);
    assert_eq!(setup.usb.data_sample_point, None);
    assert_eq!(setup.usb.jcan_termination, None);
    assert!(setup.session_config().is_ok());

    // 2. ActiveView syncs DisplayView so Per-ID snapshots only run when Per-ID is active
    let mut state = GuiState::new(Lang::En, None);
    let mut live = LiveState::opening(Source::Xcan("XC01".into()), UsbChannel::default());
    live.apply_batch(batch(
        SessionState::Running,
        [frame("100#01"), frame("200#02"), frame("101#03")],
    ));
    state.live = Some(live);
    state.set_active_view(ActiveView::PerId);
    assert_eq!(
        state.live.as_ref().unwrap().display.view,
        DisplayView::PerId
    );
    state.set_active_view(ActiveView::Live);
    assert_eq!(state.live.as_ref().unwrap().display.view, DisplayView::Live);

    // 3. Indexed live frame lookup preserves 1-based monotonic sequence across filtering and pause
    let live = state.live.as_mut().unwrap();
    let mut forms = UiFormState::default();
    forms.filter.id = "100".into();
    forms.filter.mask = "7FE".into();
    forms.apply_filter(live).unwrap();
    let indices = live.display.visible_live_indices();
    assert_eq!(indices, vec![0, 2]);
    assert_eq!(live.display.live_frame_at(0).unwrap().0, 1);
    assert_eq!(live.display.live_frame_at(2).unwrap().0, 3);
    assert_eq!(live.display.live_frame_at(2).unwrap().1.frame.id, 0x101);

    forms.reset_filter(live);
    assert_eq!(live.display.visible_live_indices(), vec![0, 1, 2]);

    // 4. Single-shot and periodic forms validate, edit, and respect Listen-Only / Bus-Off guards
    forms.single_tx.id = "123".into();
    forms.single_tx.payload = "DE AD BE EF".into();
    assert!(forms.single_tx.validate(Some(live)).is_ok());

    live.usb.listen_only = true;
    assert!(live.is_listen_only());
    assert!(!live.can_transmit());
    assert!(matches!(
        forms.single_tx.validate(Some(live)),
        Err(InputError::ListenOnly)
    ));
    live.usb.listen_only = false;

    forms.periodic.id = "300".into();
    forms.periodic.payload = "11 22".into();
    forms.periodic.period_ms = "50".into();
    forms.periodic.count = "10".into();
    let periodic_draft = forms.periodic.build().unwrap();
    let slot = live.tx.add_job(periodic_draft.clone()).unwrap();
    forms.periodic.load_from(slot, &periodic_draft);
    assert_eq!(forms.periodic.editing, Some(slot));
    assert_eq!(forms.periodic.payload, "11 22");
    forms.periodic.cancel_edit();
    assert_eq!(forms.periodic.editing, None);

    // 5. Recording format switch syncs extension and cancels pending overwrite
    UiFormState::set_recording_format(live, "new-name.csv", CaptureFormat::Candump);
    assert_eq!(live.recording.format, CaptureFormat::Candump);
    assert_eq!(live.recording.path.to_str().unwrap(), "new-name.log");

    // 6. Bus-Off restart eligibility check
    live.state = SessionState::Running;
    assert!(!live.can_restart());
    live.state = SessionState::BusOff;
    assert!(live.can_restart());
    live.state = SessionState::Stopped;
    assert!(live.can_restart());
}

#[test]
fn per_id_filtered_indices_and_totals_aggregates_track_errors_and_drops() {
    use xcan_core::stream::StreamStats;

    let mut live = LiveState::opening(Source::Xcan("XC02".into()), UsbChannel::default());
    let mut stats = StreamStats::new();
    let f1 = frame("100#00112233");
    let f2 = frame("100#00FF2233");
    let f3 = frame("00000200#AA");
    stats.record(&f1);
    stats.record(&f2);
    stats.record(&f3);

    let mut b = batch(SessionState::Running, [f1, f2, f3]);
    b.ids = Some(stats.entries().clone());
    b.totals.error_frames = 2;
    b.totals.io_errors = 1;
    b.totals.tx_failures = 3;
    b.totals.device_overflows = 1;
    b.totals.backend_drops = 2;
    b.totals.frame_drops = 3;
    b.totals.recording_drops = 4;
    b.totals.event_drops = 5;
    live.apply_batch(b);

    assert_eq!(live.total_errors(), 6);
    assert_eq!(live.total_drops(), 15);
    assert_eq!(live.display.visible_per_id_indices(), vec![0, 1]);
    let row0 = live.display.per_id_at(0).unwrap();
    assert_eq!(row0.id, 0x100);
    assert_eq!(row0.changed_bytes, 1 << 1);

    // Filter to Extended only — leaves only 0x00000200
    live.display
        .set_filter(DisplayFilter::parse("", "", FilterIdType::Extended).unwrap());
    assert!(live.display.is_filter_active());
    let filtered = live.display.visible_per_id_indices();
    assert_eq!(filtered, vec![1]);
    assert_eq!(live.display.per_id_at(filtered[0]).unwrap().id, 0x200);
}

#[test]
fn periodic_summary_and_en_zh_catalogs_render_non_empty_labels() {
    use crate::format::format_periodic_summary;

    let draft = PeriodicDraft {
        frame: TxDraft {
            id: "123".into(),
            extended: false,
            kind: FrameKind::FdBrs,
            dlc: None,
            payload: "AA.BB".into(),
        },
        period_ms: 25,
        count: Some(50),
    };
    let en = format_periodic_summary(&draft, Lang::En.text());
    let zh = format_periodic_summary(&draft, Lang::Zh.text());
    assert!(en.contains("0x123"));
    assert!(en.contains("25 ms"));
    assert!(en.contains("×50"));
    assert!(zh.contains("0x123"));
    assert!(zh.contains("25 ms"));
    assert_ne!(Lang::En.text().bus_off_guidance, "");
    assert_ne!(Lang::Zh.text().bus_off_guidance, "");
    assert_ne!(Lang::En.text().changed_byte_legend, "");
    assert_ne!(Lang::Zh.text().changed_byte_legend, "");
}
