//! Unit, `TestBackend` rendering, and synthetic 8000 fps load tests for the interactive TUI.

use std::io;
use std::time::{Duration, Instant, UNIX_EPOCH};

use clap::Parser;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use xcan_core::capture::{CaptureFormat, CapturedFrame};
use xcan_core::session::{SessionBatch, SessionEvent, SessionState, Source, Totals, UsbChannel};
use xcan_core::stream::StreamStats;
use xcan_core::{BusLoad, BusStatus, CanFrame, CanState, FrameDirection, XcanError};

use crate::Cli;
use crate::ui::i18n::{Lang, LangArg, is_chinese_locale};
use crate::ui::model::{
    Action, ActiveTab, App, DATA_SAMPLE_POINT_PRESETS, FilterForm, FilterIdType,
    JCAN_DATA_BITRATE_PRESETS, JobStatus, LIVE_FRAME_CAPACITY, LiveSessionView, Modal,
    NOMINAL_BITRATE_PRESETS, QUIT_TIMEOUT, RecordingStatus, SAMPLE_POINT_PRESETS, Screen,
    SetupFocus, TxForm, TxFrameKind, XCAN_DATA_BITRATE_PRESETS,
};
use crate::ui::render::{format_changed_bytes_line, render};
use crate::ui::text::{TextInput, display_width, pad_right, truncate_to_width};
use crate::ui::update::{
    parse_filter_form, parse_periodic_params, parse_tx_form_frame, validate_channel_config,
};

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn release(code: KeyCode) -> KeyEvent {
    KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Release,
        state: crossterm::event::KeyEventState::NONE,
    }
}

fn make_frame(id: u32, extended: bool, data: &[u8]) -> CanFrame {
    CanFrame {
        id,
        extended,
        rtr: false,
        error: false,
        fd: data.len() > 8,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: Some(1_000_000),
        data: data.to_vec(),
    }
}

fn captured(frame: CanFrame, secs: u64) -> CapturedFrame {
    CapturedFrame {
        frame,
        host_time: UNIX_EPOCH + Duration::from_secs(secs),
    }
}

fn running_app(lang: Lang, source: Source, usb: UsbChannel) -> App {
    let mut app = App::new(lang, None);
    app.screen = Screen::Session;
    let mut view = LiveSessionView::new(source, usb);
    view.state = SessionState::Running;
    app.session = Some(view);
    app
}

fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let now = Instant::now();
    terminal
        .draw(|frame| {
            let _ = render(frame, app, now);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let sym = buf[(x, y)].symbol();
            out.push_str(sym);
            let step = u16::try_from(display_width(sym).max(1)).unwrap_or(1);
            x = x.saturating_add(step);
        }
        out.push('\n');
    }
    out
}

#[test]
fn cli_no_subcommand_opens_tui_and_parses_lang() {
    let cli = Cli::try_parse_from(["xcan-tui"]).unwrap();
    assert!(cli.command.is_none());
    assert_eq!(cli.lang, LangArg::Auto);

    let cli_zh = Cli::try_parse_from(["xcan-tui", "--lang", "zh"]).unwrap();
    assert!(cli_zh.command.is_none());
    assert_eq!(cli_zh.lang, LangArg::Zh);

    let cli_en =
        Cli::try_parse_from(["xcan-tui", "--lang", "en", "--serial-number", "ABC"]).unwrap();
    assert!(cli_en.command.is_none());
    assert_eq!(cli_en.lang, LangArg::En);
    assert_eq!(cli_en.serial_number.as_deref(), Some("ABC"));
}

#[test]
fn locale_detection_respects_posix_priority_and_windows_fallback() {
    assert!(is_chinese_locale("zh_CN.UTF-8"));
    assert!(is_chinese_locale("zh-Hans-CN"));
    assert!(is_chinese_locale("zh_TW@euro"));
    assert!(is_chinese_locale("ZH"));
    assert!(!is_chinese_locale("en_US.UTF-8"));
    assert!(!is_chinese_locale("ja_JP.UTF-8"));
    assert!(!is_chinese_locale("C"));

    // LC_ALL overrides LC_MESSAGES and LANG (even when LC_ALL=C and LANG=zh_CN.UTF-8).
    assert_eq!(
        Lang::detect_from_sources(
            Some("C"),
            Some("zh_CN.UTF-8"),
            Some("zh_CN.UTF-8"),
            Some("zh-CN")
        ),
        Lang::En
    );
    assert_eq!(
        Lang::detect_from_sources(
            Some("zh_CN.UTF-8"),
            Some("en_US.UTF-8"),
            Some("en_US.UTF-8"),
            None
        ),
        Lang::Zh
    );
    // Empty LC_ALL falls through to LC_MESSAGES.
    assert_eq!(
        Lang::detect_from_sources(Some(""), Some("zh_TW.UTF-8"), Some("en_US.UTF-8"), None),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect_from_sources(None, Some("en_GB.UTF-8"), Some("zh_CN.UTF-8"), None),
        Lang::En
    );
    // Empty LC_ALL and LC_MESSAGES fall through to LANG.
    assert_eq!(
        Lang::detect_from_sources(None, None, Some("zh_CN.UTF-8"), None),
        Lang::Zh
    );
    // Windows fallback when POSIX vars are unset.
    assert_eq!(
        Lang::detect_from_sources(None, None, None, Some("zh-CN")),
        Lang::Zh
    );
    assert_eq!(
        Lang::detect_from_sources(None, None, None, Some("en-US")),
        Lang::En
    );
    assert_eq!(Lang::detect_from_sources(None, None, None, None), Lang::En);

    // Manual override beats system.
    assert_eq!(Lang::resolve(LangArg::En), Lang::En);
    assert_eq!(Lang::resolve(LangArg::Zh), Lang::Zh);
}

#[test]
fn cjk_width_truncation_padding_and_cursor_position() {
    assert_eq!(display_width("CAN总线"), 7);
    assert_eq!(display_width("中文"), 4);

    // Never splits a 2-column Chinese character.
    let t = truncate_to_width("中文测试ABC", 5);
    assert!(display_width(&t) <= 5);
    assert_eq!(t, "中文…");

    let padded = pad_right("总线", 8);
    assert_eq!(display_width(&padded), 8);
    assert_eq!(padded, "总线    ");

    // Cursor editing with Chinese file path.
    let mut input = TextInput::new("/tmp/日志.csv");
    assert_eq!(input.cursor_display_col(), display_width("/tmp/日志.csv"));
    input.move_left(); // before 'v'
    input.move_left(); // before 's'
    input.move_left(); // before 'c'
    input.move_left(); // before '.'
    assert_eq!(input.cursor_display_col(), display_width("/tmp/日志"));
    input.insert_char('新');
    assert_eq!(input.as_str(), "/tmp/日志新.csv");
    assert_eq!(input.cursor_display_col(), display_width("/tmp/日志新"));
    input.backspace();
    assert_eq!(input.as_str(), "/tmp/日志.csv");

    // Visible slice keeps cursor within narrow viewport with CJK chars.
    let (vis, col) = input.visible_slice(8);
    assert!(display_width(vis) <= 8);
    assert!(usize::from(col) < 8);
}

#[test]
fn windows_release_key_events_are_ignored() {
    let mut app = running_app(Lang::En, Source::Xcan("U1".into()), UsbChannel::default());
    let now = Instant::now();
    // Release of 'q' must NOT quit.
    let actions = app.handle_key(release(KeyCode::Char('q')), now);
    assert!(actions.is_empty());
    assert!(!app.should_exit);
    assert!(!app.is_quitting());

    // Press of '2' switches to PerId; Release of '1' does not switch back.
    let _ = app.handle_key(press(KeyCode::Char('2')), now);
    assert_eq!(app.active_tab, ActiveTab::PerId);
    let _ = app.handle_key(release(KeyCode::Char('1')), now);
    assert_eq!(app.active_tab, ActiveTab::PerId);
}

#[test]
fn setup_defaults_to_normal_mode_and_validates_xcan_and_socketcan() {
    let mut app = App::new(Lang::En, None);
    assert!(
        !app.setup.usb.listen_only,
        "default mode must be normal (ACK)"
    );
    assert_eq!(app.setup.usb.nominal_bitrate, 500_000);
    assert_eq!(app.setup.usb.data_bitrate, None);

    let xcan = Source::Xcan("DEV1".into());
    let jcan = Source::Jcan("DEV2".into());
    for (source, data_rates) in [
        (&xcan, XCAN_DATA_BITRATE_PRESETS),
        (&jcan, JCAN_DATA_BITRATE_PRESETS),
    ] {
        for &nominal_bitrate in NOMINAL_BITRATE_PRESETS {
            for &sample_point in SAMPLE_POINT_PRESETS {
                let usb = UsbChannel {
                    nominal_bitrate,
                    sample_point,
                    ..UsbChannel::default()
                };
                assert!(
                    validate_channel_config(source, usb).is_ok(),
                    "{source}: {usb:?}"
                );
            }
        }
        for &data_bitrate in data_rates.iter().filter(|rate| rate.is_some()) {
            for &data_sample_point in DATA_SAMPLE_POINT_PRESETS {
                let usb = UsbChannel {
                    data_bitrate,
                    data_sample_point,
                    ..UsbChannel::default()
                };
                assert!(
                    validate_channel_config(source, usb).is_ok(),
                    "{source}: {usb:?}"
                );
            }
        }
    }

    // X-CAN rejects 5 Mbit/s data bitrate (48 MHz clock).
    let invalid_5m = UsbChannel {
        nominal_bitrate: 500_000,
        data_bitrate: Some(5_000_000),
        ..UsbChannel::default()
    };
    let error = validate_channel_config(&xcan, invalid_5m).unwrap_err();
    assert!(
        error.contains("5000000") && error.contains("48 MHz"),
        "{error}"
    );

    // SocketCAN ignores USB settings and always validates.
    let sock = Source::SocketCan("can0".into());
    assert!(validate_channel_config(&sock, invalid_5m).is_ok());

    // Selecting sources & switching to settings toggles listen-only explicitly.
    app.on_sources_scanned(Ok(vec![
        Source::Jcan("J1".into()),
        Source::SocketCan("can0".into()),
        Source::Xcan("X1".into()),
    ]));
    let now = Instant::now();
    // Source 0 is JCAN -> Tab enters Settings, row 4 is Mode.
    let _ = app.handle_key(press(KeyCode::Tab), now);
    assert_eq!(app.setup.focus, SetupFocus::Settings);
    for _ in 0..4 {
        let _ = app.handle_key(press(KeyCode::Down), now);
    }
    let _ = app.handle_key(press(KeyCode::Char(' ')), now);
    assert!(app.setup.usb.listen_only);
    // Open in listen-only mode and preserve the adapter's termination setting.
    let actions = app.handle_key(press(KeyCode::Enter), now);
    assert_eq!(actions.len(), 1);
    let Action::OpenSession(cfg) = &actions[0] else {
        panic!("expected OpenSession");
    };
    assert_eq!(cfg.source, Some(Source::Jcan("J1".into())));
    assert!(cfg.usb.listen_only);
    assert_eq!(cfg.usb.jcan_termination, None);
}

#[test]
fn ring_buffer_pause_scroll_follow_and_clear_while_frames_arrive() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let now = Instant::now();

    // Feed LIVE_FRAME_CAPACITY + 200 frames -> bounded at LIVE_FRAME_CAPACITY.
    let mut frames = Vec::new();
    for i in 0..(LIVE_FRAME_CAPACITY as u64 + 200) {
        frames.push(captured(
            make_frame((i % 0x7ff) as u32, false, &[i as u8]),
            i,
        ));
    }
    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus::default(),
        totals: Totals {
            rx: frames.len() as u64,
            ..Totals::default()
        },
        frames,
        events: Vec::new(),
        ids: None,
    });
    {
        let view = app.session.as_ref().unwrap();
        assert_eq!(view.live_frames.len(), LIVE_FRAME_CAPACITY);
        assert_eq!(view.live_frames.dropped(), 200);
        assert!(view.follow_newest);
        assert_eq!(view.live_selected, LIVE_FRAME_CAPACITY - 1);
    }

    // Pause freezes visible snapshot, while incoming frames still update totals & live ring.
    let _ = app.handle_key(press(KeyCode::Char(' ')), now);
    let paused_last_seq = {
        let view = app.session.as_ref().unwrap();
        assert!(view.paused);
        view.visible_live_get(view.visible_live_len() - 1)
            .unwrap()
            .seq
    };

    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus::default(),
        totals: Totals {
            rx: LIVE_FRAME_CAPACITY as u64 + 205,
            ..Totals::default()
        },
        frames: (0..5)
            .map(|i| captured(make_frame(0x100, false, &[0xAA, i]), 10_000 + u64::from(i)))
            .collect(),
        events: Vec::new(),
        ids: None,
    });
    {
        let view = app.session.as_ref().unwrap();
        assert_eq!(view.totals.rx, LIVE_FRAME_CAPACITY as u64 + 205);
        // Frozen snapshot still ends at the frame where pause happened.
        assert_eq!(
            view.visible_live_get(view.visible_live_len() - 1)
                .unwrap()
                .seq,
            paused_last_seq
        );
    }

    // Scrolling while paused works cleanly.
    let _ = app.handle_key(press(KeyCode::Home), now);
    assert_eq!(app.session.as_ref().unwrap().live_selected, 0);
    let _ = app.handle_key(press(KeyCode::Down), now);
    assert_eq!(app.session.as_ref().unwrap().live_selected, 1);

    // Unpause resumes follow newest and catches up to latest sequence.
    let _ = app.handle_key(press(KeyCode::Char('p')), now);
    {
        let view = app.session.as_ref().unwrap();
        assert!(!view.paused);
        assert!(view.follow_newest);
        assert_eq!(
            view.visible_live_get(view.visible_live_len() - 1)
                .unwrap()
                .seq,
            paused_last_seq + 5
        );
    }

    // Scrolling up disables follow; End/f re-enables follow.
    let _ = app.handle_key(press(KeyCode::Up), now);
    assert!(!app.session.as_ref().unwrap().follow_newest);
    let _ = app.handle_key(press(KeyCode::Char('f')), now);
    assert!(app.session.as_ref().unwrap().follow_newest);

    // Clear empties displayed frames without resetting totals.
    let _ = app.handle_key(press(KeyCode::Char('c')), now);
    {
        let view = app.session.as_ref().unwrap();
        assert_eq!(view.visible_live_len(), 0);
        assert_eq!(view.totals.rx, LIVE_FRAME_CAPACITY as u64 + 205);
    }
}

#[test]
fn per_id_distinguishes_std_and_ext_and_marks_changed_bytes_without_color_only() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    app.active_tab = ActiveTab::PerId;

    let mut stats = StreamStats::new();
    let std1 = make_frame(0x123, false, &[0x11, 0x22, 0x33]);
    let ext1 = make_frame(0x123, true, &[0xAA, 0xBB]);
    stats.record(&std1);
    stats.record(&ext1);

    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus::default(),
        totals: Totals {
            rx: 2,
            ..Totals::default()
        },
        frames: vec![captured(std1, 1), captured(ext1, 1)],
        events: Vec::new(),
        ids: Some(stats.entries().clone()),
    });

    {
        let rows = app.session.as_ref().unwrap().visible_id_rows();
        assert_eq!(
            rows.len(),
            2,
            "STD 0x123 and EXT 0x00000123 must be distinct"
        );
        assert!(!rows[0].extended);
        assert!(rows[1].extended);
        assert_eq!(rows[0].changed_bytes, 0);
    }

    // Second frame for STD 0x123 changes byte 1 (0x22 -> 0x99).
    let std2 = make_frame(0x123, false, &[0x11, 0x99, 0x33]);
    stats.record(&std2);
    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus::default(),
        totals: Totals {
            rx: 3,
            ..Totals::default()
        },
        frames: vec![captured(std2, 2)],
        events: Vec::new(),
        ids: Some(stats.entries().clone()),
    });

    let rows = app.session.as_ref().unwrap().visible_id_rows();
    assert_eq!(rows[0].count, 2);
    assert_eq!(rows[0].changed_bytes, 1 << 1);
    let line = format_changed_bytes_line(&rows[0]);
    let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(
        plain.contains("99*"),
        "changed byte must have non-color '*' marker: {plain}"
    );
    assert!(!plain.contains("11*"));
    assert!(!plain.contains("33*"));
}

#[test]
fn no_single_unconfirmed_key_sends_and_input_validation_works() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let now = Instant::now();

    // Try every printable key in LiveFrames and PerId views: none may emit SendFrame or StartPeriodic!
    for tab in [ActiveTab::LiveFrames, ActiveTab::PerId] {
        for ch in ' '..='~' {
            if ch == 'q' || ch == 'S' {
                continue;
            }
            app.active_tab = tab;
            app.modal = Modal::None;
            let actions = app.handle_key(press(KeyCode::Char(ch)), now);
            assert!(
                !actions
                    .iter()
                    .any(|a| matches!(a, Action::SendFrame(_) | Action::StartPeriodic { .. })),
                "unconfirmed key '{ch}' in {tab:?} emitted transmit action!"
            );
        }
    }

    // Validate TX form errors.
    let mut bad_id = TxForm::new_single();
    bad_id.id_input.set("800"); // > 0x7FF for STD
    assert!(parse_tx_form_frame(&bad_id, Lang::En).is_err());
    bad_id.extended = true;
    assert!(parse_tx_form_frame(&bad_id, Lang::En).is_ok());

    let mut bad_hex = TxForm::new_single();
    bad_hex.data_input.set("123"); // odd digits
    assert!(parse_tx_form_frame(&bad_hex, Lang::En).is_err());

    let mut bad_fd_len = TxForm::new_single();
    bad_fd_len.kind = TxFrameKind::FdBrs;
    bad_fd_len.data_input.set("01 02 03 04 05 06 07 08 09"); // 9 bytes invalid for FD DLC
    assert!(parse_tx_form_frame(&bad_fd_len, Lang::En).is_err());
    bad_fd_len
        .data_input
        .set("01 02 03 04 05 06 07 08 09 0A 0B 0C"); // 12 bytes valid
    let parsed_fd = parse_tx_form_frame(&bad_fd_len, Lang::En).unwrap();
    assert!(parsed_fd.fd && parsed_fd.brs && parsed_fd.data.len() == 12);

    let mut bad_rtr = TxForm::new_single();
    bad_rtr.kind = TxFrameKind::Remote;
    bad_rtr.data_input.set("9"); // > 8
    assert!(parse_tx_form_frame(&bad_rtr, Lang::En).is_err());
    bad_rtr.data_input.set("4");
    let parsed_rtr = parse_tx_form_frame(&bad_rtr, Lang::En).unwrap();
    assert!(parsed_rtr.rtr && parsed_rtr.data.len() == 4);

    let mut bad_periodic = TxForm::new_periodic();
    bad_periodic.period_input.set("0");
    assert!(parse_periodic_params(&bad_periodic, Lang::En).is_err());
    bad_periodic.period_input.set("50");
    bad_periodic.count_input.set("0");
    assert!(parse_periodic_params(&bad_periodic, Lang::En).is_err());
    bad_periodic.count_input.set("10");
    assert_eq!(
        parse_periodic_params(&bad_periodic, Lang::En).unwrap(),
        (50, Some(10))
    );

    // Listen-only channel rejects TX in modal.
    let mut listen_app = running_app(
        Lang::En,
        Source::Xcan("X1".into()),
        UsbChannel {
            listen_only: true,
            ..UsbChannel::default()
        },
    );
    let _ = listen_app.handle_key(press(KeyCode::Char('t')), now);
    let actions = listen_app.handle_key(press(KeyCode::Enter), now);
    assert!(actions.is_empty());
    assert!(matches!(listen_app.modal, Modal::Tx(ref f) if f.error.is_some()));

    // Filter validation.
    let bad_filter = FilterForm {
        id_input: TextInput::new("ZZZZ"),
        mask_input: TextInput::new(""),
        id_type: FilterIdType::Any,
        focus: 0,
        error: None,
    };
    assert!(parse_filter_form(&bad_filter, Lang::En).is_err());
}

#[test]
fn bus_off_never_auto_restarts_and_requires_manual_confirmation() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let now = Instant::now();

    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::BusOff,
        bus: BusStatus {
            state: Some(CanState::BusOff),
            tx_errors: Some(255),
            rx_errors: Some(12),
            device_rx_drops: Some(3),
            load: Some(BusLoad::LowerBound(4250)),
        },
        totals: Totals {
            error_frames: 4,
            device_overflows: 1,
            backend_drops: 2,
            frame_drops: 5,
            recording_drops: 6,
            jcan_tx_dropped: 7,
            ..Totals::default()
        },
        frames: Vec::new(),
        events: Vec::new(),
        ids: None,
    });

    // Ticking must NEVER auto-restart.
    app.on_tick(now + Duration::from_secs(10));
    assert_eq!(app.session.as_ref().unwrap().state, SessionState::BusOff);

    // Pressing 'R' opens confirmation modal, does not restart immediately.
    let actions = app.handle_key(press(KeyCode::Char('R')), now);
    assert!(actions.is_empty());
    assert!(matches!(app.modal, Modal::RestartConfirm));

    // Confirming with 'y' emits Action::RestartBus.
    let actions = app.handle_key(press(KeyCode::Char('y')), now);
    assert!(matches!(actions.as_slice(), [Action::RestartBus]));
    assert!(app.session.as_ref().unwrap().restarting);

    app.on_restart_result(Ok(()));
    assert!(!app.session.as_ref().unwrap().restarting);
}

#[test]
fn disconnect_and_unknown_telemetry_display_properly() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    // Unknown telemetry (all None) must render as "?" / "Unknown", never "0".
    let screen = render_to_string(&app, 100, 24);
    assert!(screen.contains("TEC:?"), "expected TEC:? in:\n{screen}");
    assert!(screen.contains("REC:?"), "expected REC:? in:\n{screen}");
    assert!(
        screen.contains("Bus:Unknown"),
        "expected Bus:Unknown in:\n{screen}"
    );
    assert!(screen.contains("Load:?"), "expected Load:? in:\n{screen}");

    // Adapter unplugged -> Disconnected banner shown.
    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Disconnected,
        bus: BusStatus::default(),
        totals: Totals {
            io_errors: 1,
            ..Totals::default()
        },
        frames: Vec::new(),
        events: vec![SessionEvent {
            operation: xcan_core::session::Operation::Receive,
            error: XcanError::Disconnected {
                operation: "bulk IN".into(),
            },
        }],
        ids: None,
    });
    let screen = render_to_string(&app, 100, 24);
    assert!(screen.contains("ADAPTER DISCONNECTED"), "{screen}");
}

#[test]
fn recording_asks_before_overwrite_and_tracks_state_and_errors() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let now = Instant::now();

    // Open recording modal.
    let _ = app.handle_key(press(KeyCode::Char('w')), now);
    assert!(matches!(app.modal, Modal::Record(_)));

    // The worker attempts to create a new file and asks before replacing an existing one.
    let actions = app.handle_key(press(KeyCode::Enter), now);
    assert!(matches!(actions.as_slice(), [Action::StartRecording(config)] if !config.overwrite));
    app.on_recording_started(Err(XcanError::Recording(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "exists",
    ))));
    assert!(matches!(app.modal, Modal::OverwriteConfirm { .. }));
    assert!(app.handle_key(press(KeyCode::Enter), now).is_empty());

    // Confirming overwrite emits StartRecording with overwrite=true.
    let actions = app.handle_key(press(KeyCode::Char('y')), now);
    assert_eq!(actions.len(), 1);
    let Action::StartRecording(cfg) = &actions[0] else {
        panic!("expected StartRecording");
    };
    assert!(cfg.overwrite);
    assert_eq!(cfg.format, CaptureFormat::Csv);

    app.on_recording_started(Ok(()));
    assert_eq!(
        app.session.as_ref().unwrap().recording.status,
        RecordingStatus::Recording
    );

    // Pressing 'w' again stops recording and enters Flushing.
    let actions = app.handle_key(press(KeyCode::Char('w')), now);
    assert!(matches!(actions.as_slice(), [Action::StopRecording]));
    assert_eq!(
        app.session.as_ref().unwrap().recording.status,
        RecordingStatus::Flushing
    );

    // Finished reports written count.
    app.on_recording_finished(Ok(128));
    assert_eq!(
        app.session.as_ref().unwrap().recording.status,
        RecordingStatus::Stopped { written: 128 }
    );

    // Disk error transitions to Error state.
    app.modal = Modal::None;
    app.on_recording_finished(Err(XcanError::Recording(io::Error::other("disk full"))));
    assert!(matches!(
        app.session.as_ref().unwrap().recording.status,
        RecordingStatus::Error(_)
    ));
}

#[test]
fn periodic_jobs_add_start_confirm_edit_stop_and_errors() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    app.active_tab = ActiveTab::Transmit;
    let now = Instant::now();

    // Add job via 'a' + Enter (starts Idle; requires explicit start confirmation).
    let _ = app.handle_key(press(KeyCode::Char('a')), now);
    let actions = app.handle_key(press(KeyCode::Enter), now);
    assert!(actions.is_empty());
    assert_eq!(app.session.as_ref().unwrap().periodic_jobs.len(), 1);
    assert_eq!(
        app.session.as_ref().unwrap().periodic_jobs[0].status,
        JobStatus::Idle
    );

    // Pressing Enter opens StartJobConfirm; confirming starts the job.
    let actions = app.handle_key(press(KeyCode::Enter), now);
    assert!(actions.is_empty());
    assert!(matches!(app.modal, Modal::StartJobConfirm { slot: 1 }));
    assert!(app.handle_key(press(KeyCode::Enter), now).is_empty());
    let actions = app.handle_key(press(KeyCode::Char('y')), now);
    assert!(matches!(
        actions.as_slice(),
        [Action::StartPeriodic { slot: 1, .. }]
    ));

    // Progress updates confirmed count; error transitions to JobStatus::Error.
    app.on_periodic_progress(1, 42);
    assert_eq!(app.session.as_ref().unwrap().periodic_jobs[0].confirmed, 42);
    app.on_periodic_finished(1, Err(XcanError::BusOff));
    assert!(matches!(
        app.session.as_ref().unwrap().periodic_jobs[0].status,
        JobStatus::Error(_)
    ));
}

#[test]
fn quit_flow_waits_for_bus_and_recording_with_bounded_timeout() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    app.session.as_mut().unwrap().recording.status = RecordingStatus::Recording;
    let t0 = Instant::now();

    let actions = app.handle_key(press(KeyCode::Char('q')), t0);
    assert!(matches!(actions.as_slice(), [Action::CloseSession]));
    assert!(app.is_quitting());
    assert!(!app.should_exit);

    // Bus closes first, but recording still flushing -> stays in quitting modal.
    app.on_session_closed(Ok(()));
    assert!(!app.should_exit);

    // Recording finishes -> exits cleanly.
    app.on_recording_finished(Ok(50));
    assert!(app.should_exit);
    assert!(!app.quit_timed_out);

    // Timeout case: stuck shutdown exits after QUIT_TIMEOUT.
    let mut app2 = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let _ = app2.handle_key(ctrl('c'), t0);
    assert!(!app2.should_exit);
    app2.on_tick(t0 + QUIT_TIMEOUT);
    assert!(app2.should_exit);
    assert!(app2.quit_timed_out);

    // Second Ctrl-C forces immediate exit.
    let mut app3 = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let _ = app3.handle_key(ctrl('c'), t0);
    assert!(!app3.should_exit);
    let _ = app3.handle_key(ctrl('c'), t0 + Duration::from_millis(100));
    assert!(app3.should_exit);
}

#[test]
fn return_to_setup_awaits_recording_and_exposes_flush_errors() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    app.session.as_mut().unwrap().recording.status = RecordingStatus::Recording;
    let actions = app.handle_key(press(KeyCode::Char('S')), Instant::now());
    assert!(matches!(actions.as_slice(), [Action::CloseSession]));
    app.on_session_closed(Ok(()));
    assert_eq!(app.screen, Screen::Session);
    app.on_recording_finished(Err(XcanError::Recording(io::Error::other("disk full"))));
    assert_eq!(app.screen, Screen::Setup);
    assert!(app.setup.error.as_deref().unwrap().contains("disk full"));
    assert!(!app.should_exit);
}

#[test]
fn filtering_while_paused_uses_the_frozen_frames_and_ids() {
    let mut app = running_app(Lang::En, Source::Xcan("X1".into()), UsbChannel::default());
    let mut stats = StreamStats::new();
    for id in [0x123, 0x124] {
        let frame = make_frame(id, false, &[0]);
        stats.record(&frame);
        app.apply_batch(SessionBatch {
            source: None,
            state: SessionState::Running,
            bus: BusStatus::default(),
            totals: Totals::default(),
            frames: vec![captured(frame, 0)],
            events: Vec::new(),
            ids: Some(stats.entries().clone()),
        });
    }
    let now = Instant::now();
    let _ = app.handle_key(press(KeyCode::Char('p')), now);
    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus::default(),
        totals: Totals::default(),
        frames: vec![captured(make_frame(0x123, false, &[1]), 1)],
        events: Vec::new(),
        ids: None,
    });
    let _ = app.handle_key(press(KeyCode::Char('/')), now);
    let Modal::Filter(form) = &mut app.modal else {
        panic!("expected filter");
    };
    form.id_input.set("123");
    let _ = app.handle_key(press(KeyCode::Enter), now);
    let view = app.session.as_mut().unwrap();
    assert_eq!(view.visible_live_len(), 1);
    assert_eq!(view.visible_live_get(0).unwrap().captured.frame.data, [0]);
    assert_eq!(view.visible_id_rows().len(), 1);
    assert_eq!(view.visible_id_rows()[0].id, 0x123);
    view.recording.path = Some("capture.csv".into());
    view.recording.status = RecordingStatus::Recording;
    let screen = render_to_string(&app, 80, 24);
    assert!(
        screen.contains("display only")
            && screen.contains("capture.csv")
            && screen.contains("all frames"),
        "{screen}"
    );
    assert!(screen.contains("q:Quit"), "{screen}");
}

#[test]
fn socketcan_transmit_views_explain_confirmation_in_both_languages() {
    for lang in [Lang::En, Lang::Zh] {
        let mut app = running_app(
            lang,
            Source::SocketCan("can0".into()),
            UsbChannel::default(),
        );
        app.active_tab = ActiveTab::Transmit;
        let note = lang.text().tx_socketcan_confirmation;
        assert!(render_to_string(&app, 80, 24).contains(note));
        app.active_tab = ActiveTab::LiveFrames;
        let _ = app.handle_key(press(KeyCode::Char('t')), Instant::now());
        assert!(render_to_string(&app, 80, 24).contains(note));
    }
}

#[test]
fn missed_periods_are_visible_at_80_columns_in_both_languages() {
    for (lang, label) in [(Lang::En, "missed-periods:7"), (Lang::Zh, "错过周期:7")] {
        let mut app = sample_session_app(lang);
        app.session.as_mut().unwrap().totals.tx_missed_periods = 7;
        let screen = render_to_string(&app, 80, 24);
        assert!(screen.contains(label), "{screen}");
        assert!(
            screen.contains(lang.text().session_footer_controls),
            "{screen}"
        );
    }
}

fn sample_session_app(lang: Lang) -> App {
    let mut app = running_app(
        lang,
        Source::Xcan("TEST001".into()),
        UsbChannel {
            nominal_bitrate: 500_000,
            data_bitrate: Some(2_000_000),
            ..UsbChannel::default()
        },
    );
    let mut stats = StreamStats::new();
    let f_std = make_frame(0x123, false, &[0x11, 0x22]);
    let f_ext = make_frame(0x123, true, &[0xAA, 0xBB]);
    let f_fd = CanFrame {
        id: 0x321,
        extended: false,
        rtr: false,
        error: false,
        fd: true,
        brs: true,
        esi: true,
        overflow: false,
        direction: FrameDirection::TxEcho,
        timestamp_us: Some(2_500_000),
        data: vec![0xDE; 16],
    };
    let f_rtr = CanFrame {
        id: 0x456,
        extended: false,
        rtr: true,
        error: false,
        fd: false,
        brs: false,
        esi: false,
        overflow: false,
        direction: FrameDirection::Rx,
        timestamp_us: None,
        data: vec![0; 4],
    };
    let f_err = CanFrame {
        id: 0x0040,
        extended: false,
        rtr: false,
        error: true,
        fd: false,
        brs: false,
        esi: false,
        overflow: true,
        direction: FrameDirection::Error,
        timestamp_us: None,
        data: vec![0, 0x20, 0, 0, 0, 0, 255, 0],
    };
    for f in [&f_std, &f_ext, &f_fd, &f_rtr, &f_err] {
        stats.record(f);
    }
    let f_std2 = make_frame(0x123, false, &[0x11, 0xFF]);
    stats.record(&f_std2);

    app.apply_batch(SessionBatch {
        source: None,
        state: SessionState::Running,
        bus: BusStatus {
            state: Some(CanState::ErrorWarning),
            tx_errors: Some(96),
            rx_errors: Some(4),
            device_rx_drops: Some(2),
            load: Some(BusLoad::DeviceReported(2345)),
        },
        totals: Totals {
            rx: 4,
            tx: 1,
            error_frames: 1,
            backend_drops: 1,
            recording_drops: 3,
            jcan_tx_dropped: 1,
            ..Totals::default()
        },
        frames: vec![
            captured(f_std, 1),
            captured(f_ext, 2),
            captured(f_fd, 3),
            captured(f_rtr, 4),
            captured(f_err, 5),
            captured(f_std2, 6),
        ],
        events: Vec::new(),
        ids: Some(stats.entries().clone()),
    });
    app
}

#[test]
fn render_all_views_in_en_and_zh_across_terminal_sizes() {
    let sizes = [(120, 40), (80, 24), (60, 20), (30, 8), (10, 3), (0, 0)];

    for lang in [Lang::En, Lang::Zh] {
        // 1. Setup screen with X-CAN, JCAN, SocketCAN.
        let mut setup_app = App::new(lang, None);
        setup_app.on_sources_scanned(Ok(vec![
            Source::Xcan("TEST001".into()),
            Source::Jcan("JCAN001".into()),
            Source::SocketCan("can0".into()),
        ]));
        for &(w, h) in &sizes {
            let out = render_to_string(&setup_app, w, h);
            if w >= 50 && h >= 14 {
                assert!(
                    out.contains("xcan:TEST001"),
                    "missing source at {w}x{h} {lang:?}:\n{out}"
                );
                assert!(
                    out.contains(lang.text().mode_normal_long),
                    "missing mode at {w}x{h} {lang:?}:\n{out}"
                );
            } else if w >= 30 && h >= 8 {
                assert!(
                    out.contains("30x8"),
                    "too-small screen must show resize hint: {out}"
                );
            }
        }
        setup_app.setup.selected_source = 2;
        assert!(render_to_string(&setup_app, 80, 24).contains("SocketCAN"));

        // 2. Session screen across LiveFrames, PerId, Transmit.
        let mut app = sample_session_app(lang);
        for tab in [ActiveTab::LiveFrames, ActiveTab::PerId, ActiveTab::Transmit] {
            app.active_tab = tab;
            for &(w, h) in &sizes {
                let out = render_to_string(&app, w, h);
                if w >= 80 && h >= 24 {
                    assert!(out.contains(lang.text().mode_normal_badge));
                    assert!(out.contains("TEC:96"));
                    if tab == ActiveTab::LiveFrames {
                        assert!(out.contains("BRS"));
                        assert!(out.contains("ESI"));
                        assert!(out.contains("RTR"));
                        assert!(out.contains("BUSOFF"));
                    } else if tab == ActiveTab::PerId {
                        assert!(out.contains("00000123"));
                        assert!(out.contains("FF*"));
                    }
                }
            }
        }

        // 3. Modals at 80x24 and 60x20.
        let modals = [
            Modal::Filter(FilterForm {
                id_input: TextInput::new("123"),
                mask_input: TextInput::new("7FF"),
                id_type: FilterIdType::Standard,
                focus: 0,
                error: None,
            }),
            Modal::Tx(TxForm::new_single()),
            Modal::Tx(TxForm::new_periodic()),
            Modal::Record(crate::ui::model::RecordForm::new(CaptureFormat::Csv, None)),
            Modal::OverwriteConfirm {
                path: "/tmp/日志.csv".into(),
                format: CaptureFormat::Csv,
            },
            Modal::RestartConfirm,
            Modal::Help,
            Modal::Quitting {
                started_at: Instant::now(),
                bus_closed: false,
                rec_pending: true,
                return_to_setup: false,
            },
        ];
        for modal in modals {
            app.modal = modal;
            for &(w, h) in &[(80, 24), (60, 20)] {
                let out = render_to_string(&app, w, h);
                assert_ne!(out.trim(), "");
            }
        }
    }
}

#[test]
fn synthetic_8000_fps_load_stays_bounded_and_responsive() {
    // Simulate 3 seconds at 8,000 frames/s = 24,000 frames across 90 ticks (30 Hz redraw = ~267 frames/tick).
    const TICKS: usize = 90;
    const FRAMES_PER_TICK: usize = 267;
    const TOTAL_FRAMES: usize = TICKS * FRAMES_PER_TICK;

    let mut app = running_app(
        Lang::En,
        Source::Xcan("LOAD01".into()),
        UsbChannel {
            nominal_bitrate: 1_000_000,
            data_bitrate: Some(8_000_000),
            ..UsbChannel::default()
        },
    );
    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut stats = StreamStats::with_id_capacity(256);

    let start = Instant::now();
    let mut max_tick = Duration::ZERO;
    let mut total_rx = 0u64;

    for tick in 0..TICKS {
        let tick_start = Instant::now();
        let mut batch_frames = Vec::with_capacity(FRAMES_PER_TICK);
        for i in 0..FRAMES_PER_TICK {
            let n = tick * FRAMES_PER_TICK + i;
            let id = (n % 64) as u32 + 0x100;
            let extended = n % 3 == 0;
            let mut data = vec![(n & 0xff) as u8; if n % 4 == 0 { 64 } else { 8 }];
            data[0] = (tick & 0xff) as u8;
            let frame = CanFrame {
                id,
                extended,
                rtr: false,
                error: false,
                fd: data.len() > 8,
                brs: data.len() > 8,
                esi: false,
                overflow: false,
                direction: FrameDirection::Rx,
                timestamp_us: Some((n as u32).wrapping_mul(125)),
                data,
            };
            stats.record(&frame);
            batch_frames.push(captured(frame, tick as u64));
        }
        total_rx += FRAMES_PER_TICK as u64;

        // Alternate between LiveFrames and PerId views under load.
        app.active_tab = if tick % 2 == 0 {
            ActiveTab::LiveFrames
        } else {
            ActiveTab::PerId
        };
        let ids = app.needs_ids().then(|| stats.entries().clone());
        app.apply_batch(SessionBatch {
            source: None,
            state: SessionState::Running,
            bus: BusStatus {
                state: Some(CanState::ErrorActive),
                tx_errors: Some(0),
                rx_errors: Some(0),
                device_rx_drops: Some(0),
                load: Some(BusLoad::DeviceReported(8_500)),
            },
            totals: Totals {
                rx: total_rx,
                ..Totals::default()
            },
            frames: batch_frames,
            events: Vec::new(),
            ids,
        });

        let draw_now = Instant::now();
        terminal
            .draw(|frame| {
                let _ = render(frame, &app, draw_now);
            })
            .unwrap();

        let elapsed = tick_start.elapsed();
        if elapsed > max_tick {
            max_tick = elapsed;
        }
    }

    let total_elapsed = start.elapsed();
    let fps = f64::from(u32::try_from(TOTAL_FRAMES).unwrap()) / total_elapsed.as_secs_f64();

    // Memory strictly bounded by LIVE_FRAME_CAPACITY and distinct ID count.
    let view = app.session.as_ref().unwrap();
    assert_eq!(view.live_frames.len(), LIVE_FRAME_CAPACITY);
    assert_eq!(view.totals.rx, TOTAL_FRAMES as u64);
    assert!(view.id_map.len() <= 256);

    // Even in unoptimized debug builds, 90 ticks (3 seconds of 8000 fps traffic) should finish well under 3s.
    assert!(
        total_elapsed < Duration::from_secs(3),
        "8000 fps load test too slow: {TOTAL_FRAMES} frames took {total_elapsed:?} (max tick {max_tick:?}, {fps:.0} frames/s)"
    );
    eprintln!(
        "synthetic 8000 fps load: {TOTAL_FRAMES} frames across {TICKS} ticks (120x40 render) in {total_elapsed:?} ({fps:.0} frames/s, avg {:?}/tick, max {max_tick:?}/tick)",
        total_elapsed / u32::try_from(TICKS).unwrap()
    );
}
