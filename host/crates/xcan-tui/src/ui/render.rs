//! Pure `ratatui` rendering for the X-CAN interactive TUI.
//!
//! All rendering is stateless with respect to hardware and terminal I/O and can
//! be driven directly against `ratatui::backend::TestBackend`.

use std::fmt::Write as _;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};
use xcan_core::capture::format_frame;
use xcan_core::protocol::gs_usb::CAN_ERR_FLAG;
use xcan_core::session::{SessionState, Source};
use xcan_core::{BusLoad, CanFrame, CanState, FrameDirection};

use crate::ui::i18n::Lang;
use crate::ui::model::{
    ActiveTab, App, FilterForm, FilterIdType, IdRow, JobStatus, LiveSessionView,
    MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH, Modal, QUIT_TIMEOUT, RecordForm, RecordingStatus,
    Screen, SetupFocus, SingleTxStatus, TxForm, UiFrame,
};
use crate::ui::text::{TextInput, display_width, pad_right, truncate_to_width};
use crate::ui::update::parse_tx_form_frame;

/// Render the entire application frame. Returns the table viewport height used.
pub fn render(frame: &mut Frame, app: &App, now: Instant) -> usize {
    let area = frame.area();
    if area.width < MIN_TERMINAL_WIDTH || area.height < MIN_TERMINAL_HEIGHT {
        render_too_small(frame, area, app.lang);
        return 10;
    }

    let table_height = match app.screen {
        Screen::Setup => {
            render_setup(frame, area, app);
            10
        }
        Screen::Session => render_session(frame, area, app),
    };

    if !matches!(app.modal, Modal::None) {
        render_modal(frame, area, app, now);
    }

    table_height
}

fn render_too_small(frame: &mut Frame, area: Rect, lang: Lang) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let msg = lang.terminal_too_small(
        area.width,
        area.height,
        MIN_TERMINAL_WIDTH,
        MIN_TERMINAL_HEIGHT,
    );
    let widget = if area.width >= 6 && area.height >= 4 {
        Paragraph::new(msg)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(truncate_to_width(
                        lang.text().app_title,
                        usize::from(area.width.saturating_sub(2)),
                    )),
            )
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true })
    } else {
        Paragraph::new(msg).wrap(Wrap { trim: true })
    };
    frame.render_widget(widget, area);
}

fn render_setup(frame: &mut Frame, area: Rect, app: &App) {
    let text = app.lang.text();
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(area);

    // Top bar
    let lang_badge = match app.lang {
        Lang::En => "[EN]",
        Lang::Zh => "[中文]",
    };
    let header_text = format!(" {} — {}  {lang_badge}", text.app_title, text.setup_title);
    let header = Paragraph::new(truncate_to_width(
        &header_text,
        usize::from(vertical[0].width),
    ))
    .style(
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );
    frame.render_widget(header, vertical[0]);

    // Body split adapts for compact widths (e.g. 60x20) vs standard/wide (80x24, 120x40).
    let panes = if vertical[1].width >= 74 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(vertical[1])
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(vertical[1])
    };

    render_setup_sources(frame, panes[0], app);
    render_setup_settings(frame, panes[1], app);

    // Footer
    let footer = Paragraph::new(truncate_to_width(
        text.setup_footer,
        usize::from(vertical[2].width),
    ))
    .style(Style::default().fg(Color::Black).bg(Color::Gray));
    frame.render_widget(footer, vertical[2]);
}

fn render_setup_sources(frame: &mut Frame, area: Rect, app: &App) {
    let text = app.lang.text();
    let focused = app.setup.focus == SetupFocus::Sources;
    let border_style = if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(format!(" {} ", text.sources_panel));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if app.setup.scanning {
        lines.push(Line::from(Span::styled(
            text.scanning_sources.to_owned(),
            Style::default().fg(Color::Yellow),
        )));
    }
    if let Some(error) = &app.setup.scan_error {
        lines.push(Line::from(Span::styled(
            format!("! {error}"),
            Style::default().fg(Color::Red),
        )));
    }
    if app.setup.sources.is_empty() {
        if !app.setup.scanning {
            lines.push(Line::from(Span::styled(
                text.no_sources_found.to_owned(),
                Style::default().fg(Color::DarkGray),
            )));
        }
    } else {
        let visible_h = usize::from(inner.height.max(1));
        let offset = scroll_offset(
            app.setup.selected_source,
            app.setup.sources.len(),
            visible_h,
        );
        for (idx, source) in app
            .setup
            .sources
            .iter()
            .enumerate()
            .skip(offset)
            .take(visible_h)
        {
            let selected = idx == app.setup.selected_source;
            let prefix = if selected { "> " } else { "  " };
            let label = truncate_to_width(&format!("{prefix}{source}"), usize::from(inner.width));
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(label, style)));
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_setup_settings(frame: &mut Frame, area: Rect, app: &App) {
    let text = app.lang.text();
    let focused = app.setup.focus == SetupFocus::Settings;
    let border_style = if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(format!(" {} ", text.settings_panel));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines = if app.setup.is_socketcan() {
        vec![Line::from(Span::styled(
            text.socketcan_system_note.to_owned(),
            Style::default().fg(Color::Cyan),
        ))]
    } else {
        build_usb_settings_lines(app, focused, inner.width)
    };

    if let Some(error) = &app.setup.error {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("! {error}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn build_usb_settings_lines(app: &App, focused: bool, width: u16) -> Vec<Line<'static>> {
    let text = app.lang.text();
    let usb = app.setup.usb;
    let nom_val = format_bitrate(usb.nominal_bitrate);
    let data_val = usb
        .data_bitrate
        .map_or_else(|| text.value_classic_off.to_owned(), format_bitrate);
    let sp_val = format!(
        "{} ({:.1}%)",
        usb.sample_point,
        f64::from(usb.sample_point) / 10.0
    );
    let dsp_val = if usb.data_bitrate.is_some() {
        usb.data_sample_point.map_or_else(
            || text.value_same_as_nominal.to_owned(),
            |sp| format!("{sp} ({:.1}%)", f64::from(sp) / 10.0),
        )
    } else {
        "—".into()
    };
    let mode_val = if usb.listen_only {
        text.mode_listen_only_long.to_owned()
    } else {
        text.mode_normal_long.to_owned()
    };
    let mode_style = if usb.listen_only {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    };
    let dsp_style = if usb.data_bitrate.is_some() {
        Style::default()
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let rows: Vec<(&str, String, Style)> = vec![
        (text.label_nominal_bitrate, nom_val, Style::default()),
        (text.label_data_bitrate, data_val, Style::default()),
        (text.label_sample_point, sp_val, Style::default()),
        (text.label_data_sample_point, dsp_val, dsp_style),
        (text.label_mode, mode_val, mode_style),
    ];
    let label_col = rows
        .iter()
        .map(|(label, _, _)| display_width(label))
        .max()
        .unwrap_or(16)
        .min(usize::from(width) / 2);

    let mut lines: Vec<Line<'static>> = rows
        .into_iter()
        .enumerate()
        .map(|(idx, (label, val, val_style))| {
            let is_sel = focused && app.setup.setting_row == idx;
            let marker = if is_sel { "> " } else { "  " };
            let row_style = if is_sel {
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let aligned_label = pad_right(label, label_col);
            let content = truncate_to_width(
                &format!("{marker}{aligned_label} : {val}"),
                usize::from(width),
            );
            Line::from(Span::styled(content, val_style.patch(row_style)))
        })
        .collect();

    if matches!(app.setup.current_source(), Some(Source::Xcan(_)) | None) {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            text.xcan_data_rates_note.to_owned(),
            Style::default().fg(Color::DarkGray),
        )));
        lines.push(Line::from(Span::styled(
            text.xcan_term_note.to_owned(),
            Style::default().fg(Color::DarkGray),
        )));
    }
    lines
}

fn render_session(frame: &mut Frame, area: Rect, app: &App) -> usize {
    let Some(view) = &app.session else {
        return 10;
    };
    let text = app.lang.text();

    let alert_line = build_alert_or_loss_line(view, app.lang);
    let alert_height = u16::from(alert_line.is_some());
    let status = build_status_header(view, app.lang, usize::from(area.width));
    let footer_str = match app.active_tab {
        ActiveTab::LiveFrames => text.session_footer_live,
        ActiveTab::PerId => text.session_footer_per_id,
        ActiveTab::Transmit => text.session_footer_tx,
    };
    let controls = text.session_footer_controls;
    let width = usize::from(area.width);
    let footer = if display_width(footer_str) + 2 + display_width(controls) <= width {
        vec![Line::raw(format!("{footer_str}  {controls}"))]
    } else {
        vec![
            Line::raw(truncate_to_width(footer_str, width)),
            Line::raw(controls),
        ]
    };
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(status.len() as u16),
            Constraint::Length(alert_height),
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(footer.len() as u16),
        ])
        .split(area);

    frame.render_widget(Paragraph::new(status), layout[0]);
    if let Some(line) = alert_line {
        frame.render_widget(Paragraph::new(line), layout[1]);
    }
    render_tab_bar(frame, layout[2], app.active_tab, app.lang);

    let table_height = match app.active_tab {
        ActiveTab::LiveFrames => render_live_tab(frame, layout[3], view, app.lang),
        ActiveTab::PerId => render_per_id_tab(frame, layout[3], view, app.lang),
        ActiveTab::Transmit => render_tx_tab(frame, layout[3], view, app.lang),
    };

    let footer = Paragraph::new(footer).style(Style::default().fg(Color::Black).bg(Color::Gray));
    frame.render_widget(footer, layout[4]);

    table_height
}

fn build_status_header(view: &LiveSessionView, lang: Lang, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![
        build_status_line1(view, lang, width),
        build_status_line2(view, lang),
    ];
    if view.filter.is_active() {
        let filter = format!(
            "[F:{} ({})]",
            view.filter.summary(),
            lang.text().badge_filter_display_only
        );
        lines.push(Line::styled(
            truncate_to_width(&filter, width),
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if view.recording.status != RecordingStatus::Idle {
        let (summary, style) = format_recording_badge(view, lang);
        lines.push(Line::styled(truncate_to_width(&summary, width), style));
    }
    lines
}

fn build_status_line1(view: &LiveSessionView, lang: Lang, width: usize) -> Line<'static> {
    let text = lang.text();
    let timing = if view.is_socketcan() {
        "sys".to_owned()
    } else if let Some(data_br) = view.usb.data_bitrate {
        format!(
            "{}/{} FD",
            format_bitrate_short(view.usb.nominal_bitrate),
            format_bitrate_short(data_br)
        )
    } else {
        format_bitrate_short(view.usb.nominal_bitrate)
    };

    let (mode_badge, mode_style) = if view.is_socketcan() {
        (
            text.mode_system_badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    } else if view.usb.listen_only {
        (
            text.mode_listen_only_badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (
            text.mode_normal_badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    };

    let state_style = match view.state {
        SessionState::Running => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        SessionState::Opening | SessionState::Stopped | SessionState::Closed => {
            Style::default().fg(Color::Yellow)
        }
        SessionState::BusOff | SessionState::Disconnected | SessionState::Failed => {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        }
    };

    // Unknown TEC/REC/state/load are ALWAYS displayed as "?" / "Unknown", NEVER 0.
    let tec = view
        .bus
        .tx_errors
        .map_or_else(|| "?".to_owned(), |v| v.to_string());
    let rec = view
        .bus
        .rx_errors
        .map_or_else(|| "?".to_owned(), |v| v.to_string());
    let bus_state_style = match view.bus.state {
        Some(CanState::ErrorActive) => Style::default().fg(Color::Green),
        Some(CanState::ErrorWarning | CanState::ErrorPassive) => Style::default().fg(Color::Yellow),
        Some(CanState::BusOff) => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        Some(CanState::Stopped) | None => Style::default().fg(Color::DarkGray),
    };

    let mut line = Line::from(vec![
        Span::styled(format!("[{mode_badge}]"), mode_style),
        Span::raw(" "),
        Span::styled(lang.session_state(view.state), state_style),
        Span::raw(format!(" | {}:", text.label_bus)),
        Span::styled(lang.can_state(view.bus.state), bus_state_style),
        Span::raw(format!(" TEC:{tec} REC:{rec}")),
    ]);
    let available = width.saturating_sub(line.width() + 1);
    if available > 0 {
        let source = truncate_to_width(&format!("{} ({timing})", view.source), available);
        line.spans.insert(
            0,
            Span::styled(
                format!("{source} "),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        );
    }
    line
}

fn build_status_line2(view: &LiveSessionView, lang: Lang) -> Line<'static> {
    let text = lang.text();
    let load_str = match view.bus.load {
        Some(BusLoad::DeviceReported(bp)) => format!("{:.1}%", f64::from(bp) / 100.0),
        Some(BusLoad::LowerBound(bp)) => format!("≥{:.1}%", f64::from(bp) / 100.0),
        None => "?".to_owned(),
    };

    let mut spans = vec![Span::raw(format!(
        "RX:{} TX:{} ERR:{} | {}:{} ",
        view.totals.rx, view.totals.tx, view.totals.error_frames, text.label_load, load_str
    ))];
    if view.paused {
        spans.push(Span::styled(
            format!("[{}] ", text.badge_paused),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
    } else if view.follow_newest {
        spans.push(Span::styled(
            format!("[{}] ", text.badge_follow),
            Style::default().fg(Color::Cyan),
        ));
    } else {
        spans.push(Span::styled(
            format!("[{}] ", text.badge_manual_scroll),
            Style::default().fg(Color::Yellow),
        ));
    }

    Line::from(spans)
}

fn format_recording_badge(view: &LiveSessionView, lang: Lang) -> (String, Style) {
    let text = lang.text();
    if let Some(error) = &view.recording.stop_error {
        return (
            format!("[{}:ERR {error}]", text.label_rec),
            Style::default().fg(Color::Red),
        );
    }
    let fmt = lang.capture_format(view.recording.format);
    let path_name = view
        .recording
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or_else(
            || {
                view.recording
                    .path
                    .as_ref()
                    .map_or_else(String::new, |p| p.to_string_lossy().into_owned())
            },
            |n| n.to_string_lossy().into_owned(),
        );
    match &view.recording.status {
        RecordingStatus::Idle => (String::new(), Style::default()),
        RecordingStatus::Starting => (
            format!(
                "[{}:{fmt} {path_name} {}]",
                text.label_rec, text.rec_starting
            ),
            Style::default().fg(Color::Yellow),
        ),
        RecordingStatus::Recording => (
            format!(
                "[{}:{fmt} {path_name} ({})]",
                text.rec_recording, text.rec_unfiltered_tag
            ),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        RecordingStatus::Flushing => (
            format!("[{}:{fmt} {}]", text.label_rec, text.rec_flushing),
            Style::default().fg(Color::Yellow),
        ),
        RecordingStatus::Stopped { written } => (
            format!(
                "{}:{path_name} {}",
                text.label_rec,
                lang.recording_written(*written)
            ),
            Style::default().fg(Color::Green),
        ),
        RecordingStatus::Error(err) => (
            format!("[{}:ERR {err}]", text.label_rec),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
    }
}

fn collect_non_zero_losses(view: &LiveSessionView, lang: Lang) -> Vec<String> {
    let text = lang.text();
    let mut losses = Vec::new();
    if view.totals.tx_missed_periods > 0 {
        losses.push(format!(
            "{}:{}",
            text.loss_tx_missed_periods, view.totals.tx_missed_periods
        ));
    }
    if let Some(dev_drops) = view.bus.device_rx_drops
        && dev_drops > 0
    {
        losses.push(format!("{}:{dev_drops}", text.loss_device));
    }
    if view.totals.device_overflows > 0 {
        losses.push(format!(
            "{}:{}",
            text.loss_overflow, view.totals.device_overflows
        ));
    }
    if view.totals.backend_drops > 0 {
        losses.push(format!(
            "{}:{}",
            text.loss_backend, view.totals.backend_drops
        ));
    }
    let ui_sess_drops = view
        .totals
        .frame_drops
        .saturating_add(view.totals.event_drops)
        .saturating_add(view.totals.untracked_ids_frames);
    if ui_sess_drops > 0 {
        losses.push(format!("{}:{ui_sess_drops}", text.loss_ui_session));
    }
    if view.totals.recording_drops > 0 {
        losses.push(format!(
            "{}:{}",
            text.loss_recording, view.totals.recording_drops
        ));
    }
    if view.totals.jcan_tx_dropped > 0 {
        losses.push(format!(
            "{}:{}",
            text.loss_jcan_tx, view.totals.jcan_tx_dropped
        ));
    }
    if view.totals.tx_failures > 0 {
        losses.push(format!("{}:{}", text.loss_tx_fail, view.totals.tx_failures));
    }
    if view.totals.io_errors > 0 {
        losses.push(format!("{}:{}", text.loss_io_err, view.totals.io_errors));
    }
    losses
}

fn build_alert_or_loss_line(view: &LiveSessionView, lang: Lang) -> Option<Line<'static>> {
    let text = lang.text();
    let losses = collect_non_zero_losses(view, lang);

    let state_banner = match view.state {
        SessionState::BusOff => Some((
            text.banner_bus_off.to_owned(),
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )),
        SessionState::Disconnected => Some((
            text.banner_disconnected.to_owned(),
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )),
        SessionState::Stopped => Some((
            text.banner_stopped.to_owned(),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )),
        SessionState::Failed => {
            let detail = view
                .last_event_error
                .as_deref()
                .map_or_else(String::new, |e| format!(" ({e})"));
            Some((
                format!("{}{detail}", text.banner_failed),
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ))
        }
        _ => None,
    };

    if let Some((banner, style)) = state_banner {
        let mut spans = vec![Span::styled(banner, style)];
        if !losses.is_empty() {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("{}: {}", text.loss_prefix, losses.join(" ")),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        return Some(Line::from(spans));
    }

    if let Some(err) = &view.restart_error {
        return Some(Line::from(Span::styled(
            format!("! {err}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    }

    if !losses.is_empty() {
        return Some(Line::from(Span::styled(
            format!("{}: {}", text.loss_prefix, losses.join(" ")),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
    }

    None
}

fn render_tab_bar(frame: &mut Frame, area: Rect, active: ActiveTab, lang: Lang) {
    let text = lang.text();
    let tabs = [
        (ActiveTab::LiveFrames, text.tab_live),
        (ActiveTab::PerId, text.tab_per_id),
        (ActiveTab::Transmit, text.tab_transmit),
    ];
    let mut spans = Vec::new();
    for (idx, (tab, label)) in tabs.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw(" | "));
        }
        let style = if tab == active {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        spans.push(Span::styled(format!(" {label} "), style));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_live_tab(frame: &mut Frame, area: Rect, view: &LiveSessionView, lang: Lang) -> usize {
    let text = lang.text();
    let show_detail = area.height >= 10 && view.visible_live_len() > 0;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(4),
            Constraint::Length(u16::from(show_detail)),
        ])
        .split(area);

    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(chunks[0]);
    frame.render_widget(block, chunks[0]);

    let total = view.visible_live_len();
    let visible_rows = usize::from(inner.height.saturating_sub(1)).max(1);

    if total == 0 {
        frame.render_widget(
            Paragraph::new(text.live_empty).style(Style::default().fg(Color::DarkGray)),
            inner,
        );
        return visible_rows;
    }

    let compact = inner.width < 74;
    let selected = view.live_selected.min(total - 1);
    let offset = scroll_offset(selected, total, visible_rows);

    let mut rows = Vec::with_capacity(visible_rows);
    for idx in offset..(offset + visible_rows).min(total) {
        if let Some(ui_frame) = view.visible_live_get(idx) {
            rows.push(build_live_row(ui_frame, idx == selected, compact));
        }
    }

    let (header_cells, widths): (Vec<&str>, Vec<Constraint>) = if compact {
        (
            vec![
                text.col_dir,
                text.col_id,
                text.col_flags,
                text.col_dlc,
                text.col_data,
            ],
            vec![
                Constraint::Length(4),
                Constraint::Length(8),
                Constraint::Length(13),
                Constraint::Length(3),
                Constraint::Min(10),
            ],
        )
    } else {
        (
            vec![
                text.col_seq,
                text.col_time,
                text.col_dir,
                text.col_id,
                text.col_flags,
                text.col_dlc,
                text.col_data,
            ],
            vec![
                Constraint::Length(6),
                Constraint::Length(11),
                Constraint::Length(4),
                Constraint::Length(8),
                Constraint::Length(14),
                Constraint::Length(3),
                Constraint::Min(16),
            ],
        )
    };

    let header = Row::new(header_cells).style(
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    );
    let table = Table::new(rows, widths).header(header).column_spacing(1);
    frame.render_widget(table, inner);

    if show_detail && let Some(sel) = view.visible_live_get(selected) {
        let detail = format_frame_detail(sel);
        let detail_line = Paragraph::new(truncate_to_width(&detail, usize::from(chunks[1].width)))
            .style(Style::default().fg(Color::Cyan));
        frame.render_widget(detail_line, chunks[1]);
    }

    visible_rows
}

fn build_live_row(ui_frame: &UiFrame, selected: bool, compact: bool) -> Row<'static> {
    let f = &ui_frame.captured.frame;
    let is_err = f.error || f.direction == FrameDirection::Error;
    let dir = match f.direction {
        FrameDirection::Rx => "RX",
        FrameDirection::TxEcho => "TX",
        FrameDirection::Error => "ERR",
    };
    let id = format_can_id(f);
    let flags = format_flags(f);
    let dlc = display_dlc(f);
    let data = format_frame_payload(f);

    let base_style = if selected {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else if is_err {
        Style::default().fg(Color::Red)
    } else if f.direction == FrameDirection::TxEcho {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };

    let cells = if compact {
        vec![
            Cell::from(dir),
            Cell::from(id),
            Cell::from(flags),
            Cell::from(dlc),
            Cell::from(data),
        ]
    } else {
        let ts = format_timestamp(ui_frame);
        vec![
            Cell::from(ui_frame.seq.to_string()),
            Cell::from(ts),
            Cell::from(dir),
            Cell::from(id),
            Cell::from(flags),
            Cell::from(dlc),
            Cell::from(data),
        ]
    };
    Row::new(cells).style(base_style)
}

fn render_per_id_tab(frame: &mut Frame, area: Rect, view: &LiveSessionView, lang: Lang) -> usize {
    let text = lang.text();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(4)])
        .split(area);

    frame.render_widget(
        Paragraph::new(truncate_to_width(
            text.per_id_legend,
            usize::from(chunks[0].width),
        ))
        .style(Style::default().fg(Color::DarkGray)),
        chunks[0],
    );

    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(chunks[1]);
    frame.render_widget(block, chunks[1]);

    let rows_data = view.visible_id_rows();
    let total = rows_data.len();
    let visible_rows = usize::from(inner.height.saturating_sub(1)).max(1);
    if total == 0 {
        frame.render_widget(
            Paragraph::new(text.per_id_empty).style(Style::default().fg(Color::DarkGray)),
            inner,
        );
        return visible_rows;
    }

    let selected = view.id_selected.min(total - 1);
    let offset = scroll_offset(selected, total, visible_rows);
    let compact = inner.width < 74;

    let mut rows = Vec::with_capacity(visible_rows);
    for (idx, row) in rows_data.iter().enumerate().skip(offset).take(visible_rows) {
        rows.push(build_per_id_row(row, idx == selected, compact));
    }

    let (header_cells, widths): (Vec<&str>, Vec<Constraint>) = if compact {
        (
            vec![
                text.col_id,
                text.col_type,
                text.col_count,
                text.col_period,
                text.col_data,
            ],
            vec![
                Constraint::Length(8),
                Constraint::Length(4),
                Constraint::Length(6),
                Constraint::Length(8),
                Constraint::Min(16),
            ],
        )
    } else {
        (
            vec![
                text.col_id,
                text.col_type,
                text.col_count,
                text.col_period,
                text.col_flags,
                text.col_dlc,
                text.col_data,
            ],
            vec![
                Constraint::Length(8),
                Constraint::Length(4),
                Constraint::Length(8),
                Constraint::Length(9),
                Constraint::Length(10),
                Constraint::Length(3),
                Constraint::Min(20),
            ],
        )
    };

    let header = Row::new(header_cells).style(
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    );
    let table = Table::new(rows, widths).header(header).column_spacing(1);
    frame.render_widget(table, inner);
    visible_rows
}

fn build_per_id_row(row: &IdRow, selected: bool, compact: bool) -> Row<'static> {
    let id = if row.extended {
        format!("{:08X}", row.id)
    } else {
        format!("{:03X}", row.id)
    };
    let kind = if row.extended { "EXT" } else { "STD" };
    let period = row.period.map_or_else(|| "—".to_owned(), format_period);
    let data_line = format_changed_bytes_line(row);

    let row_style = if selected {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };

    let cells = if compact {
        vec![
            Cell::from(id),
            Cell::from(kind),
            Cell::from(row.count.to_string()),
            Cell::from(period),
            Cell::from(data_line),
        ]
    } else {
        let flags = format_flags_short(&row.last_frame);
        let dlc = display_dlc(&row.last_frame);
        vec![
            Cell::from(id),
            Cell::from(kind),
            Cell::from(row.count.to_string()),
            Cell::from(period),
            Cell::from(flags),
            Cell::from(dlc),
            Cell::from(data_line),
        ]
    };
    Row::new(cells).style(row_style)
}

/// Format payload bytes for Per-ID view, highlighting changed bytes with BOTH
/// bold+underline+color AND a `*` marker so changes are clear without relying on color alone.
pub fn format_changed_bytes_line(row: &IdRow) -> Line<'static> {
    let Some(data) = row.last_data.as_ref().filter(|_| !row.last_frame.rtr) else {
        return Line::from(Span::styled(
            format!("<RTR len={}>", row.last_frame.data.len()),
            Style::default().fg(Color::Magenta),
        ));
    };
    if data.is_empty() {
        return Line::from(Span::raw("(empty)"));
    }
    let mut spans = Vec::with_capacity(data.len() * 2);
    for (idx, &byte) in data.iter().enumerate() {
        let changed = idx < 64 && (row.changed_bytes & (1u64 << idx)) != 0;
        if idx > 0 {
            spans.push(Span::raw(" "));
        }
        if changed {
            spans.push(Span::styled(
                format!("{byte:02X}*"),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            ));
        } else {
            spans.push(Span::raw(format!("{byte:02X} ")));
        }
    }
    Line::from(spans)
}

fn render_tx_tab(frame: &mut Frame, area: Rect, view: &LiveSessionView, lang: Lang) -> usize {
    let text = lang.text();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(4)])
        .split(area);

    frame.render_widget(Paragraph::new(build_tx_banner_lines(view, lang)), chunks[0]);

    let block = Block::default().borders(Borders::ALL);
    let inner = block.inner(chunks[1]);
    frame.render_widget(block, chunks[1]);

    let total = view.periodic_jobs.len();
    let visible_rows = usize::from(inner.height.saturating_sub(1)).max(1);
    if total == 0 {
        frame.render_widget(
            Paragraph::new(text.tx_empty)
                .style(Style::default().fg(Color::DarkGray))
                .wrap(Wrap { trim: true }),
            inner,
        );
        return visible_rows;
    }

    let selected = view.tx_selected.min(total - 1);
    let offset = scroll_offset(selected, total, visible_rows);
    let rows: Vec<Row<'static>> = view
        .periodic_jobs
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
        .map(|(idx, job)| build_periodic_job_row(job, idx == selected, lang))
        .collect();

    let header = Row::new(vec![
        text.col_seq,
        text.col_data,
        text.col_period,
        text.col_count,
        text.col_job_state,
        text.col_confirmed,
        text.col_error,
    ])
    .style(
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    );
    let table = Table::new(
        rows,
        [
            Constraint::Length(4),
            Constraint::Min(14),
            Constraint::Length(8),
            Constraint::Length(6),
            Constraint::Length(8),
            Constraint::Length(9),
            Constraint::Min(8),
        ],
    )
    .header(header)
    .column_spacing(1);
    frame.render_widget(table, inner);
    visible_rows
}

fn build_tx_banner_lines(view: &LiveSessionView, lang: Lang) -> Vec<Line<'static>> {
    let text = lang.text();
    let single_line = match &view.single_tx {
        SingleTxStatus::Idle => Line::from(format!("{}: —", text.tx_single_status_label)),
        SingleTxStatus::Sending { frame: f } => Line::from(vec![
            Span::raw(format!("{}: {f} ", text.tx_single_status_label)),
            Span::styled(text.tx_sending, Style::default().fg(Color::Yellow)),
        ]),
        SingleTxStatus::Confirmed { frame: f } => Line::from(vec![
            Span::raw(format!("{}: {f} ", text.tx_single_status_label)),
            Span::styled(text.tx_confirmed, Style::default().fg(Color::Green)),
        ]),
        SingleTxStatus::Error { frame: f, error } => Line::from(vec![
            Span::raw(format!("{}: {f} ", text.tx_single_status_label)),
            Span::styled(error.clone(), Style::default().fg(Color::Red)),
        ]),
    };
    let mode_line = if view.is_listen_only() {
        Line::from(Span::styled(
            lang.err_listen_only_tx(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ))
    } else if view.state != SessionState::Running {
        Line::from(Span::styled(
            lang.err_channel_not_running(),
            Style::default().fg(Color::Red),
        ))
    } else if view.is_socketcan() {
        Line::from(text.tx_socketcan_confirmation)
    } else {
        Line::from("")
    };
    vec![single_line, mode_line]
}

fn build_periodic_job_row(
    job: &crate::ui::model::PeriodicEntry,
    selected: bool,
    lang: Lang,
) -> Row<'static> {
    let text = lang.text();
    let (state_str, state_style) = match &job.status {
        JobStatus::Idle => (text.job_idle, Style::default().fg(Color::DarkGray)),
        JobStatus::Running => (
            text.job_running,
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        JobStatus::Done => (text.job_done, Style::default().fg(Color::Cyan)),
        JobStatus::Stopped => (text.job_stopped, Style::default().fg(Color::Yellow)),
        JobStatus::Error(_) => ("ERR", Style::default().fg(Color::Red)),
    };
    let count_str = job.count.map_or_else(|| "∞".to_owned(), |c| c.to_string());
    let err_str = job.last_error.as_deref().unwrap_or("");
    let row_style = if selected {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    Row::new(vec![
        Cell::from(job.slot.to_string()),
        Cell::from(format_frame(&job.frame)),
        Cell::from(format!("{} ms", job.period_ms)),
        Cell::from(count_str),
        Cell::from(Span::styled(state_str, state_style)),
        Cell::from(job.confirmed.to_string()),
        Cell::from(err_str.to_owned()),
    ])
    .style(row_style)
}

fn render_modal(frame: &mut Frame, area: Rect, app: &App, now: Instant) {
    let text = app.lang.text();
    match &app.modal {
        Modal::None => {}
        Modal::Filter(form) => render_filter_modal(frame, area, form, app.lang),
        Modal::Tx(form) => render_tx_modal(frame, area, form, app),
        Modal::Record(form) => render_record_modal(frame, area, form, app.lang),
        Modal::OverwriteConfirm { path, .. } => {
            let body = app.lang.overwrite_prompt(&path.to_string_lossy());
            render_confirm_modal(
                frame,
                area,
                text.modal_overwrite_title,
                &body,
                text.modal_confirm_hint,
                Color::Yellow,
            );
        }
        Modal::RestartConfirm => {
            let mut body = text.modal_restart_body.to_owned();
            if app
                .session
                .as_ref()
                .is_some_and(LiveSessionView::is_socketcan)
            {
                body.push_str("\n\n");
                body.push_str(text.modal_restart_socketcan_note);
            }
            render_confirm_modal(
                frame,
                area,
                text.modal_restart_title,
                &body,
                text.modal_confirm_hint,
                Color::Red,
            );
        }
        Modal::StartJobConfirm { slot } => {
            let body = app
                .session
                .as_ref()
                .and_then(|s| s.periodic_jobs.iter().find(|j| j.slot == *slot))
                .map_or_else(String::new, |job| {
                    app.lang
                        .start_job_prompt(&format_frame(&job.frame), job.period_ms, job.count)
                });
            render_confirm_modal(
                frame,
                area,
                text.modal_start_job_title,
                &body,
                text.modal_confirm_hint,
                Color::Yellow,
            );
        }
        Modal::Help => {
            let popup = centered_box(area, 72, 13);
            frame.render_widget(Clear, popup);
            let widget = Paragraph::new(text.help_body)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(format!(" {} ", text.modal_help_title)),
                )
                .wrap(Wrap { trim: false });
            frame.render_widget(widget, popup);
        }
        Modal::Quitting {
            started_at,
            bus_closed,
            rec_pending,
            ..
        } => {
            let elapsed = now.saturating_duration_since(*started_at);
            let rem_ms = QUIT_TIMEOUT
                .saturating_sub(elapsed)
                .as_millis()
                .min(u128::from(u64::MAX)) as u64;
            let body = app.lang.quitting_status(*bus_closed, *rec_pending, rem_ms);
            let popup = centered_box(area, 56, 8);
            frame.render_widget(Clear, popup);
            let widget = Paragraph::new(body)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Yellow))
                        .title(format!(" {} ", text.modal_quitting_title)),
                )
                .wrap(Wrap { trim: true });
            frame.render_widget(widget, popup);
        }
    }
}

fn render_confirm_modal(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    body: &str,
    hint: &str,
    color: Color,
) {
    let popup = centered_box(area, 62, 11);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(color).add_modifier(Modifier::BOLD))
        .title(format!(" {title} "));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);
    frame.render_widget(Paragraph::new(body).wrap(Wrap { trim: false }), chunks[0]);
    frame.render_widget(
        Paragraph::new(truncate_to_width(hint, usize::from(chunks[1].width)))
            .style(Style::default().fg(Color::Yellow)),
        chunks[1],
    );
}

fn render_filter_modal(frame: &mut Frame, area: Rect, form: &FilterForm, lang: Lang) {
    let text = lang.text();
    let popup = centered_box(area, 64, 12);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Magenta))
        .title(format!(" {} ", text.modal_filter_title));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let type_str = match form.id_type {
        FilterIdType::Any => text.filter_type_any,
        FilterIdType::Standard => "STD (11-bit)",
        FilterIdType::Extended => "EXT (29-bit)",
    };

    let mut cursor_pos: Option<(u16, u16)> = None;
    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled(
        text.modal_filter_note.to_owned(),
        Style::default().fg(Color::Cyan),
    )));
    lines.push(Line::from(""));

    let (l0, c0) = render_input_line(
        text.field_filter_id,
        &form.id_input,
        form.focus == 0,
        inner.width,
    );
    if let Some(col) = c0 {
        cursor_pos = Some((inner.x + col, inner.y + 2));
    }
    lines.push(l0);

    let (l1, c1) = render_input_line(
        text.field_filter_mask,
        &form.mask_input,
        form.focus == 1,
        inner.width,
    );
    if let Some(col) = c1 {
        cursor_pos = Some((inner.x + col, inner.y + 3));
    }
    lines.push(l1);

    lines.push(render_toggle_line(
        text.field_filter_type,
        type_str,
        form.focus == 2,
        inner.width,
    ));

    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(
            format!("! {err}"),
            Style::default().fg(Color::Red),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        truncate_to_width(text.modal_filter_hint, usize::from(inner.width)),
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines), inner);
    if let Some((cx, cy)) = cursor_pos
        && cx < inner.x + inner.width
        && cy < inner.y + inner.height
    {
        frame.set_cursor_position((cx, cy));
    }
}

fn render_tx_modal(frame: &mut Frame, area: Rect, form: &TxForm, app: &App) {
    let text = app.lang.text();
    let title = if !form.is_periodic {
        text.modal_send_title
    } else if form.editing_slot.is_some() {
        text.modal_periodic_edit_title
    } else {
        text.modal_periodic_add_title
    };
    let popup = centered_box(area, 68, if form.is_periodic { 14 } else { 12 });
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Green))
        .title(format!(" {title} "));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let (mut lines, cursor_pos) = build_tx_modal_lines(form, app.lang, inner);
    if app
        .session
        .as_ref()
        .is_some_and(LiveSessionView::is_socketcan)
    {
        lines.push(Line::from(truncate_to_width(
            text.tx_socketcan_confirmation,
            usize::from(inner.width),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if let Some((cx, cy)) = cursor_pos
        && cx < inner.x + inner.width
        && cy < inner.y + inner.height
    {
        frame.set_cursor_position((cx, cy));
    }
}

fn build_tx_modal_lines(
    form: &TxForm,
    lang: Lang,
    inner: Rect,
) -> (Vec<Line<'static>>, Option<(u16, u16)>) {
    let text = lang.text();
    let mut cursor_pos: Option<(u16, u16)> = None;
    let mut lines = Vec::new();

    let (l0, c0) = render_input_line(
        text.field_id_hex,
        &form.id_input,
        form.focus == 0,
        inner.width,
    );
    if let Some(col) = c0 {
        cursor_pos = Some((inner.x + col, inner.y));
    }
    lines.push(l0);

    let fmt_str = if form.extended {
        "EXT (29-bit)"
    } else {
        "STD (11-bit)"
    };
    lines.push(render_toggle_line(
        text.field_id_format,
        fmt_str,
        form.focus == 1,
        inner.width,
    ));
    lines.push(render_toggle_line(
        text.field_frame_kind,
        form.kind.label(),
        form.focus == 2,
        inner.width,
    ));

    let data_label = if form.kind.is_rtr() {
        text.field_rtr_dlc
    } else {
        text.field_data_hex
    };
    let (l3, c3) = render_input_line(data_label, &form.data_input, form.focus == 3, inner.width);
    if let Some(col) = c3 {
        cursor_pos = Some((inner.x + col, inner.y + 3));
    }
    lines.push(l3);

    if form.is_periodic {
        let (l4, c4) = render_input_line(
            text.field_period_ms,
            &form.period_input,
            form.focus == 4,
            inner.width,
        );
        if let Some(col) = c4 {
            cursor_pos = Some((inner.x + col, inner.y + 4));
        }
        lines.push(l4);

        let (l5, c5) = render_input_line(
            text.field_count_opt,
            &form.count_input,
            form.focus == 5,
            inner.width,
        );
        if let Some(col) = c5 {
            cursor_pos = Some((inner.x + col, inner.y + 5));
        }
        lines.push(l5);
    }

    let preview = match parse_tx_form_frame(form, lang) {
        Ok(f) => format!("{}: {}", text.field_preview, format_frame(&f)),
        Err(e) => format!("! {e}"),
    };
    let preview_style = if preview.starts_with('!') {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Cyan)
    };
    lines.push(Line::from(Span::styled(
        truncate_to_width(&preview, usize::from(inner.width)),
        preview_style,
    )));
    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(
            truncate_to_width(&format!("! {err}"), usize::from(inner.width)),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    }
    lines.push(Line::from(Span::styled(
        truncate_to_width(text.modal_form_hint, usize::from(inner.width)),
        Style::default().fg(Color::DarkGray),
    )));
    (lines, cursor_pos)
}

fn render_record_modal(frame: &mut Frame, area: Rect, form: &RecordForm, lang: Lang) {
    let text = lang.text();
    let popup = centered_box(area, 66, 11);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Red))
        .title(format!(" {} ", text.modal_record_title));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let mut lines = Vec::new();
    lines.push(Line::from(Span::styled(
        text.modal_record_note.to_owned(),
        Style::default().fg(Color::Cyan),
    )));
    lines.push(Line::from(""));
    lines.push(render_toggle_line(
        text.field_format,
        lang.capture_format(form.format),
        form.focus == 0,
        inner.width,
    ));
    let (path_line, cursor_col) = render_input_line(
        text.field_path,
        &form.path_input,
        form.focus == 1,
        inner.width,
    );
    lines.push(path_line);

    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(
            format!("! {err}"),
            Style::default().fg(Color::Red),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        truncate_to_width(text.modal_form_hint, usize::from(inner.width)),
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines), inner);
    if let Some(col) = cursor_col {
        let cx = inner.x + col;
        let cy = inner.y + 3;
        if cx < inner.x + inner.width && cy < inner.y + inner.height {
            frame.set_cursor_position((cx, cy));
        }
    }
}

/// Render a labeled text input row using CJK-aware display widths, returning
/// the line and the visual cursor column offset when focused.
fn render_input_line(
    label: &str,
    input: &TextInput,
    focused: bool,
    total_width: u16,
) -> (Line<'static>, Option<u16>) {
    let prefix = if focused {
        format!("> {label}: ")
    } else {
        format!("  {label}: ")
    };
    let prefix_w = crate::ui::text::display_width(&prefix);
    let field_w = usize::from(total_width).saturating_sub(prefix_w);
    let (visible, cursor_rel) = input.visible_slice(field_w);
    let style = if focused {
        Style::default()
            .fg(Color::White)
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let line = Line::from(vec![
        Span::styled(prefix, style),
        Span::styled(visible.to_owned(), style),
    ]);
    let cursor = focused.then(|| (prefix_w as u16).saturating_add(cursor_rel));
    (line, cursor)
}

fn render_toggle_line(label: &str, value: &str, focused: bool, total_width: u16) -> Line<'static> {
    let marker = if focused { "> " } else { "  " };
    let text = truncate_to_width(
        &format!("{marker}{label}: < {value} >"),
        usize::from(total_width),
    );
    let style = if focused {
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    Line::from(Span::styled(text, style))
}

fn centered_box(area: Rect, max_w: u16, max_h: u16) -> Rect {
    let width = max_w.min(area.width.saturating_sub(2)).max(10);
    let height = max_h.min(area.height.saturating_sub(2)).max(5);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn scroll_offset(selected: usize, total: usize, visible: usize) -> usize {
    if total <= visible || selected < visible {
        0
    } else {
        (selected + 1 - visible).min(total - visible)
    }
}

fn format_bitrate(bitrate: u32) -> String {
    if bitrate >= 1_000_000 && bitrate.is_multiple_of(1_000_000) {
        format!("{} Mbit/s", bitrate / 1_000_000)
    } else if bitrate >= 1_000 && bitrate.is_multiple_of(1_000) {
        format!("{} kbit/s", bitrate / 1_000)
    } else {
        format!("{bitrate} bit/s")
    }
}

fn format_bitrate_short(bitrate: u32) -> String {
    if bitrate >= 1_000_000 && bitrate.is_multiple_of(1_000_000) {
        format!("{}M", bitrate / 1_000_000)
    } else if bitrate >= 1_000 && bitrate.is_multiple_of(1_000) {
        format!("{}k", bitrate / 1_000)
    } else {
        bitrate.to_string()
    }
}

fn format_can_id(frame: &CanFrame) -> String {
    if frame.error || frame.direction == FrameDirection::Error {
        format!("{:08X}", frame.id | CAN_ERR_FLAG)
    } else if frame.extended {
        format!("{:08X}", frame.id)
    } else {
        format!("{:03X}", frame.id)
    }
}

fn display_dlc(frame: &CanFrame) -> String {
    xcan_core::protocol::gs_usb::len_to_dlc(frame.data.len(), frame.fd)
        .map_or_else(|_| "?".into(), |dlc| dlc.to_string())
}

fn format_flags(frame: &CanFrame) -> String {
    let mut parts = Vec::with_capacity(5);
    if frame.error || frame.direction == FrameDirection::Error {
        parts.push("ERR");
    } else {
        parts.push(if frame.extended { "EXT" } else { "STD" });
    }
    if frame.fd {
        parts.push("FD");
    }
    if frame.brs {
        parts.push("BRS");
    }
    if frame.esi {
        parts.push("ESI");
    }
    if frame.rtr {
        parts.push("RTR");
    }
    if frame.overflow {
        parts.push("OVF");
    }
    parts.join(" ")
}

fn format_flags_short(frame: &CanFrame) -> String {
    let mut parts = Vec::with_capacity(4);
    if frame.fd {
        parts.push("FD");
    }
    if frame.brs {
        parts.push("BRS");
    }
    if frame.esi {
        parts.push("ESI");
    }
    if frame.rtr {
        parts.push("RTR");
    }
    if parts.is_empty() {
        "CAN".into()
    } else {
        parts.join(" ")
    }
}

fn format_frame_payload(frame: &CanFrame) -> String {
    if frame.error || frame.direction == FrameDirection::Error {
        let summary = decode_error_summary(frame);
        let hex = format_hex_spaced(&frame.data);
        if summary.is_empty() {
            hex
        } else if hex.is_empty() {
            summary
        } else {
            format!("[{summary}] {hex}")
        }
    } else if frame.rtr {
        format!("<RTR len={}>", frame.data.len())
    } else {
        format_hex_spaced(&frame.data)
    }
}

fn format_hex_spaced(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn decode_error_summary(frame: &CanFrame) -> String {
    let mut tags = Vec::new();
    if frame.id & 0x0040 != 0 {
        tags.push("BUSOFF");
    }
    if frame.id & 0x0100 != 0 {
        tags.push("RESTARTED");
    }
    if frame.id & 0x0004 != 0 {
        tags.push("CRTL");
    }
    if frame.id & 0x0008 != 0 {
        tags.push("PROT");
    }
    if frame.id & 0x0020 != 0 {
        tags.push("ACK");
    }
    if frame.id & 0x0002 != 0 {
        tags.push("LOSTARB");
    }
    if frame.id & 0x0001 != 0 {
        tags.push("TX_TIMEOUT");
    }
    if frame.id & 0x0010 != 0 {
        tags.push("TRX");
    }
    if frame.id & 0x0080 != 0 {
        tags.push("BUSERR");
    }
    if frame.id & 0x0200 != 0 {
        tags.push("CNT");
    }
    tags.join("|")
}

fn format_timestamp(ui_frame: &UiFrame) -> String {
    if let Some(ts) = ui_frame.captured.frame.timestamp_us {
        format!("{}.{:06}", ts / 1_000_000, ts % 1_000_000)
    } else if let Ok(d) = ui_frame.captured.host_time.duration_since(UNIX_EPOCH) {
        let secs = d.as_secs() % 86_400;
        format!("{secs:5}.{:03}", d.subsec_millis())
    } else {
        "—".into()
    }
}

fn format_period(period: Duration) -> String {
    let us = period.as_micros();
    if us < 1_000 {
        format!("{us} us")
    } else if us < 1_000_000 {
        let tenths_ms = (us + 50) / 100;
        format!("{}.{} ms", tenths_ms / 10, tenths_ms % 10)
    } else {
        let hundredths_s = (us + 5_000) / 10_000;
        format!("{}.{:02} s", hundredths_s / 100, hundredths_s % 100)
    }
}

fn format_frame_detail(ui_frame: &UiFrame) -> String {
    let f = &ui_frame.captured.frame;
    format!(
        "#{} {} {} [{}] DLC={}: {}",
        ui_frame.seq,
        match f.direction {
            FrameDirection::Rx => "RX",
            FrameDirection::TxEcho => "TX",
            FrameDirection::Error => "ERR",
        },
        format_can_id(f),
        format_flags(f),
        f.data.len(),
        format_frame_payload(f)
    )
}
