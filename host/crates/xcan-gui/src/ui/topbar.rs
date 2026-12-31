//! Top App Bar (`surfaceContainer`), compact tabular telemetry strip, and feedback banners.

use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder as _, px};
use gpui_component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
};
use xcan_core::CanState;

use crate::format::{format_bus_load, format_channel_timing};
use crate::model::{ActiveView, InputError, RecordingStatus, RestartStatus, SessionState};
use crate::theme::{Md3Palette, SHAPES};
use crate::ui::Desktop;
use crate::ui::widgets::{
    filled_button, md3_banner, outlined_button, recording_button_variant, status_badge,
    warning_tonal_button_variant,
};

impl Desktop {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_top_bar(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();

        let (source_title, timing_summary) = if let Some(live) = &self.state.live {
            (
                live.source.to_string(),
                format_channel_timing(&live.source, &live.usb, text),
            )
        } else if let Some(selected) = &self.state.setup.selected {
            (
                selected.to_string(),
                format_channel_timing(selected, &self.state.setup.usb, text),
            )
        } else {
            (text.no_active_channel.to_owned(), String::new())
        };

        let session_badge = self.state.live.as_ref().map(|live| {
            let label = if live.closing {
                text.closing
            } else {
                text.session_state(live.state)
            };
            let (bg, fg, icon) = if live.closing {
                (
                    palette.warning_container,
                    palette.on_warning_container,
                    IconName::LoaderCircle,
                )
            } else {
                match live.state {
                    SessionState::Running => (
                        palette.success_container,
                        palette.on_success_container,
                        IconName::CircleCheck,
                    ),
                    SessionState::Opening => (
                        palette.primary_container,
                        palette.on_primary_container,
                        IconName::LoaderCircle,
                    ),
                    SessionState::BusOff | SessionState::Failed => (
                        palette.error_container,
                        palette.on_error_container,
                        IconName::CircleAlert,
                    ),
                    SessionState::Stopped | SessionState::Disconnected => (
                        palette.warning_container,
                        palette.on_warning_container,
                        IconName::TriangleAlert,
                    ),
                    SessionState::Closed => (
                        palette.surface_container_highest,
                        palette.on_surface_variant,
                        IconName::Square,
                    ),
                }
            };
            status_badge(label, bg, fg, None, Some(icon))
        });

        let listen_only_badge = self
            .state
            .live
            .as_ref()
            .filter(|live| live.is_listen_only())
            .map(|_| {
                status_badge(
                    text.listen_only,
                    palette.warning_container,
                    palette.on_warning_container,
                    Some(palette.warning_border),
                    Some(IconName::Eye),
                )
            });

        let can_state_strip = self.state.live.as_ref().map(|live| {
            let (bg, fg, icon) = match live.bus.state {
                Some(CanState::ErrorActive) => (
                    palette.success_container,
                    palette.on_success_container,
                    IconName::CircleCheck,
                ),
                Some(CanState::ErrorWarning | CanState::ErrorPassive) => (
                    palette.warning_container,
                    palette.on_warning_container,
                    IconName::TriangleAlert,
                ),
                Some(CanState::BusOff) => (
                    palette.error_container,
                    palette.on_error_container,
                    IconName::CircleAlert,
                ),
                Some(CanState::Stopped) | None => (
                    palette.surface_container_highest,
                    palette.on_surface_variant,
                    IconName::Info,
                ),
            };
            let tec = live
                .bus
                .tx_errors
                .map_or_else(|| "—".to_owned(), |v| v.to_string());
            let rec = live
                .bus
                .rx_errors
                .map_or_else(|| "—".to_owned(), |v| v.to_string());
            let load = format_bus_load(live.bus.load);

            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(status_badge(
                    text.can_state(live.bus.state),
                    bg,
                    fg,
                    None,
                    Some(icon),
                ))
                .child(
                    div()
                        .font_family(mono_font.clone())
                        .text_xs()
                        .text_color(palette.on_surface_variant)
                        .child(format!("{}:{tec}  {}:{rec}", text.tec, text.rec)),
                )
                .when_some(load, |el, load_str| {
                    el.child(
                        div()
                            .font_family(mono_font.clone())
                            .text_xs()
                            .text_color(palette.on_surface_variant)
                            .child(format!("· {load_str}")),
                    )
                })
        });

        let show_restart = self.state.live.as_ref().is_some_and(|live| {
            matches!(live.state, SessionState::BusOff | SessionState::Stopped)
                && self.bridge.has_session()
        });
        let can_restart = self
            .state
            .live
            .as_ref()
            .is_some_and(crate::model::LiveState::can_restart);
        let restarting = self
            .state
            .live
            .as_ref()
            .is_some_and(|live| matches!(live.restart, RestartStatus::Pending));

        let rec_active = self.state.live.as_ref().is_some_and(|live| {
            matches!(
                live.recording.status,
                RecordingStatus::Active | RecordingStatus::Starting | RecordingStatus::Flushing
            )
        });
        let rec_label = match self.state.live.as_ref().map(|live| &live.recording.status) {
            Some(RecordingStatus::Active) => text.recording_active_short,
            Some(RecordingStatus::Starting) => text.starting,
            Some(RecordingStatus::Flushing) => text.flushing,
            _ => text.record_short,
        };
        let can_open_recording = self.state.live.is_some() && !self.quitting;

        let has_session = self.bridge.has_session();
        let is_closing = self.state.live.as_ref().is_some_and(|live| live.closing);

        div()
            .flex()
            .flex_col()
            .w_full()
            .bg(palette.surface_container_default)
            .border_b_1()
            .border_color(palette.outline_variant)
            // Primary Top App Bar row
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::Cpu)
                                            .small()
                                            .text_color(palette.primary),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(palette.on_surface)
                                            .child(source_title),
                                    ),
                            )
                            .when(!timing_summary.is_empty(), |el| {
                                el.child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_xs()
                                        .text_color(palette.on_surface_variant)
                                        .child(timing_summary),
                                )
                            })
                            .children(session_badge)
                            .children(listen_only_badge)
                            .children(can_state_strip),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .when(show_restart, |el| {
                                el.child(
                                    Button::new("topbar-restart-bus")
                                        .small()
                                        .custom(warning_tonal_button_variant(palette, cx))
                                        .rounded(ButtonRounded::Size(SHAPES.sm))
                                        .icon(IconName::RotateCw)
                                        .label(if restarting {
                                            text.restarting
                                        } else {
                                            text.restart
                                        })
                                        .disabled(!can_restart || self.quitting)
                                        .on_click(cx.listener(|desktop, _, _, cx| {
                                            desktop.trigger_restart_bus();
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(if rec_active {
                                Button::new("topbar-recording")
                                    .small()
                                    .custom(recording_button_variant(palette, cx))
                                    .rounded(ButtonRounded::Size(SHAPES.sm))
                                    .icon(IconName::HardDrive)
                                    .label(rec_label)
                                    .disabled(!can_open_recording)
                                    .on_click(cx.listener(|desktop, _, window, cx| {
                                        desktop.open_recording_dialog(window, cx);
                                        cx.notify();
                                    }))
                            } else {
                                outlined_button("topbar-recording", rec_label)
                                    .small()
                                    .icon(IconName::HardDrive)
                                    .disabled(!can_open_recording)
                                    .on_click(cx.listener(|desktop, _, window, cx| {
                                        desktop.open_recording_dialog(window, cx);
                                        cx.notify();
                                    }))
                            })
                            .child(if has_session {
                                outlined_button(
                                    "topbar-close",
                                    if is_closing { text.closing } else { text.close },
                                )
                                .small()
                                .danger()
                                .icon(IconName::Square)
                                .disabled(self.quitting || is_closing)
                                .on_click(cx.listener(
                                    |desktop, _, _, cx| {
                                        desktop.bridge.request_close(&mut desktop.state);
                                        cx.notify();
                                    },
                                ))
                            } else {
                                filled_button("topbar-open", text.open)
                                    .small()
                                    .icon(IconName::Play)
                                    .disabled(self.quitting || self.state.setup.selected.is_none())
                                    .on_click(cx.listener(|desktop, _, window, cx| {
                                        desktop.open_selected_channel(window, cx);
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
            // Compact tabular monospace telemetry strip when live session exists
            .when_some(self.state.live.as_ref(), |el, live| {
                let err_total = live.total_errors();
                let drop_total = live.total_drops();
                let missed = live.totals.tx_missed_periods;
                let jcan_drop = live.totals.jcan_tx_dropped;
                let evicted = live.display.evicted_frames();

                el.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_4()
                        .px(px(16.0))
                        .py(px(5.0))
                        .bg(palette.surface_container_low)
                        .border_t_1()
                        .border_color(palette.outline_variant)
                        .font_family(mono_font.clone())
                        .text_xs()
                        .child(counter_item(
                            text.rx,
                            live.totals.rx,
                            palette.on_rx_container,
                            None,
                            palette,
                        ))
                        .child(counter_item(
                            text.tx,
                            live.totals.tx,
                            palette.on_tx_container,
                            None,
                            palette,
                        ))
                        .child(counter_item(
                            text.err_short,
                            err_total,
                            if err_total > 0 {
                                palette.on_error_container
                            } else {
                                palette.on_surface_variant
                            },
                            (err_total > 0).then_some(palette.error_container),
                            palette,
                        ))
                        .child(counter_item(
                            text.drops_short,
                            drop_total,
                            if drop_total > 0 {
                                palette.on_warning_container
                            } else {
                                palette.on_surface_variant
                            },
                            (drop_total > 0).then_some(palette.warning_container),
                            palette,
                        ))
                        .child(counter_item(
                            text.missed_short,
                            missed,
                            if missed > 0 {
                                palette.on_warning_container
                            } else {
                                palette.on_surface_variant
                            },
                            (missed > 0).then_some(palette.warning_container),
                            palette,
                        ))
                        .child(counter_item(
                            text.jcan_drop_short,
                            jcan_drop,
                            if jcan_drop > 0 {
                                palette.on_warning_container
                            } else {
                                palette.on_surface_variant
                            },
                            (jcan_drop > 0).then_some(palette.warning_container),
                            palette,
                        ))
                        .when(evicted > 0, |row| {
                            row.child(counter_item(
                                text.evicted_short,
                                evicted,
                                palette.on_surface_variant,
                                None,
                                palette,
                            ))
                        })
                        .when_some(live.bus.device_rx_drops, |row, dev_drops| {
                            row.child(counter_item(
                                text.device_rx_drops,
                                u64::from(dev_drops),
                                if dev_drops > 0 {
                                    palette.on_warning_container
                                } else {
                                    palette.on_surface_variant
                                },
                                (dev_drops > 0).then_some(palette.warning_container),
                                palette,
                            ))
                        }),
                )
            })
    }

    /// Non-blocking recovery and error banners shown directly under the Top App Bar.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_feedback_banners(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mut banners = div().flex().flex_col().gap(px(6.0));
        let mut any = false;

        if self.state.shutdown_timed_out {
            any = true;
            banners = banners.child(md3_banner(
                IconName::TriangleAlert,
                text.shutdown_timeout,
                palette.warning_container,
                palette.on_warning_container,
                palette.warning_border,
                Some(
                    outlined_button("dismiss-timeout", text.dismiss)
                        .xsmall()
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.state.shutdown_timed_out = false;
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            ));
        }

        if let Some(live) = &self.state.live {
            match live.state {
                SessionState::BusOff if self.bridge.has_session() => {
                    any = true;
                    banners = banners.child(md3_banner(
                        IconName::CircleAlert,
                        text.bus_off_guidance,
                        palette.error_container,
                        palette.on_error_container,
                        palette.error,
                        Some(
                            Button::new("banner-restart-bus")
                                .xsmall()
                                .danger()
                                .rounded(ButtonRounded::Size(SHAPES.sm))
                                .icon(IconName::RotateCw)
                                .label(text.restart)
                                .disabled(!live.can_restart() || self.quitting)
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.trigger_restart_bus();
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ),
                    ));
                }
                SessionState::Stopped if self.bridge.has_session() => {
                    any = true;
                    banners = banners.child(md3_banner(
                        IconName::TriangleAlert,
                        text.stopped_guidance,
                        palette.warning_container,
                        palette.on_warning_container,
                        palette.warning_border,
                        Some(
                            Button::new("banner-restart-stopped")
                                .xsmall()
                                .custom(warning_tonal_button_variant(palette, cx))
                                .rounded(ButtonRounded::Size(SHAPES.sm))
                                .icon(IconName::RotateCw)
                                .label(text.restart)
                                .disabled(!live.can_restart() || self.quitting)
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.trigger_restart_bus();
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ),
                    ));
                }
                SessionState::Disconnected if self.bridge.has_session() => {
                    any = true;
                    banners = banners.child(md3_banner(
                        IconName::TriangleAlert,
                        text.disconnected_guidance,
                        palette.warning_container,
                        palette.on_warning_container,
                        palette.warning_border,
                        Some(
                            outlined_button("banner-close-disconnected", text.close_and_setup)
                                .xsmall()
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.bridge.request_close(&mut desktop.state);
                                    desktop.state.set_active_view(ActiveView::Setup);
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ),
                    ));
                }
                SessionState::Failed if self.bridge.has_session() => {
                    any = true;
                    let detail = live.last_event.as_ref().map_or_else(
                        || text.failed_guidance.to_owned(),
                        |event| format!("{} · {}", text.failed_guidance, event.error),
                    );
                    banners = banners.child(md3_banner(
                        IconName::CircleAlert,
                        detail,
                        palette.error_container,
                        palette.on_error_container,
                        palette.error,
                        Some(
                            outlined_button("banner-close-failed", text.close_and_setup)
                                .xsmall()
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.bridge.request_close(&mut desktop.state);
                                    desktop.state.set_active_view(ActiveView::Setup);
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ),
                    ));
                }
                _ => {}
            }

            if let Some(event) = &live.last_event
                && !matches!(live.state, SessionState::Failed)
            {
                any = true;
                banners = banners.child(md3_banner(
                    IconName::CircleAlert,
                    format!("{:?}: {}", event.operation, event.error),
                    palette.error_container,
                    palette.on_error_container,
                    palette.error,
                    Some(
                        outlined_button("dismiss-last-event", text.dismiss)
                            .xsmall()
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    live.last_event = None;
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
                ));
            }
        }

        if let Some(error) = &self.state.last_error {
            any = true;
            let label = text.input_error(error);
            let message = match error {
                InputError::Core(detail) => format!("{label} · {detail}"),
                _ => label.to_owned(),
            };
            banners = banners.child(md3_banner(
                IconName::CircleAlert,
                message,
                palette.error_container,
                palette.on_error_container,
                palette.error,
                Some(
                    outlined_button("dismiss-last-error", text.dismiss)
                        .xsmall()
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.state.last_error = None;
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            ));
        }

        div().when(any, |el| el.px(px(16.0)).pt(px(8.0)).child(banners))
    }
}

fn counter_item(
    label: &'static str,
    value: u64,
    value_fg: gpui::Hsla,
    pill_bg: Option<gpui::Hsla>,
    palette: &Md3Palette,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .when_some(pill_bg, |el, bg| {
            el.px(px(6.0)).py(px(1.0)).rounded(SHAPES.xs).bg(bg)
        })
        .child(
            div()
                .text_color(if pill_bg.is_some() {
                    value_fg
                } else {
                    palette.on_surface_variant
                })
                .child(label),
        )
        .child(
            div()
                .font_semibold()
                .text_color(value_fg)
                .child(value.to_string()),
        )
}
