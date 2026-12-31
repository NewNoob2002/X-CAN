//! Adaptive 2-pane Material Design 3 Setup View:
//! - Left pane (`surfaceContainerLow`): discovered adapters list + Scan control + empty/scanning/error states
//! - Right pane (`surface`): adapter-specific channel timing & mode configuration + Filled primary Open CTA

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
};

use crate::format::{format_bitrate, format_channel_timing, format_sample_point};
use crate::model::{
    DATA_SAMPLE_POINT_PRESETS, JCAN_DATA_BITRATE_PRESETS, NOMINAL_BITRATE_PRESETS,
    SAMPLE_POINT_PRESETS, ScanStatus, Source, XCAN_DATA_BITRATE_PRESETS,
};
use crate::theme::Md3Palette;
use crate::ui::Desktop;
use crate::ui::widgets::{
    choice_chip, filled_button, hairline_h, md3_banner, outlined_button, section_heading,
    status_badge, tonal_button,
};

impl Desktop {
    pub(crate) fn render_setup_view(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();
        let has_session = self.bridge.has_session();
        let scanning = matches!(self.state.setup.scan, ScanStatus::Scanning);
        let config_locked = has_session || self.quitting;

        // Left pane: Discovered adapters
        let left_pane = div()
            .w(px(340.0))
            .flex_shrink_0()
            .h_full()
            .bg(palette.surface_container_low)
            .border_r_1()
            .border_color(palette.outline_variant)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px(px(16.0))
                    .py(px(14.0))
                    .border_b_1()
                    .border_color(palette.outline_variant)
                    .child(section_heading(
                        text.discovered_adapters,
                        Some(
                            match &self.state.setup.scan {
                                ScanStatus::Ready => {
                                    format!("{} · {}", text.ready, self.state.setup.sources.len())
                                }
                                status => text.scan_status(status).to_owned(),
                            }
                            .into(),
                        ),
                        palette,
                    ))
                    .child(
                        tonal_button("setup-scan", text.scan, palette, cx)
                            .small()
                            .icon(IconName::RefreshCw)
                            .disabled(scanning || self.quitting)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.state.last_error =
                                    desktop.bridge.scan_sources(&mut desktop.state).err();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("setup-sources-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(self.render_sources_list(palette, &mono_font, config_locked, cx)),
            );

        // Right pane: Channel configuration
        let right_pane = div()
            .id("setup-config-scroll")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scrollbar()
            .p(px(24.0))
            .child(
                div()
                    .max_w(px(740.0))
                    .flex()
                    .flex_col()
                    .gap(px(20.0))
                    .child(section_heading(text.channel_config, None, palette))
                    .when(has_session, |el| {
                        el.child(md3_banner(
                            IconName::Info,
                            text.session_active_setup_notice,
                            palette.primary_container,
                            palette.on_primary_container,
                            palette.outline_variant,
                            None,
                        ))
                    })
                    .child(self.render_channel_config_body(palette, &mono_font, config_locked, cx)),
            );

        div()
            .size_full()
            .flex()
            .bg(palette.surface)
            .child(left_pane)
            .child(right_pane)
    }

    #[allow(clippy::too_many_lines)]
    fn render_sources_list(
        &self,
        palette: &Md3Palette,
        mono_font: &gpui::SharedString,
        locked: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mut container = div().flex().flex_col();

        if let ScanStatus::Error(err) = &self.state.setup.scan {
            container = container.child(div().p(px(12.0)).child(md3_banner(
                IconName::CircleAlert,
                format!("{} · {err}", text.scan_failed),
                palette.error_container,
                palette.on_error_container,
                palette.error,
                None,
            )));
        }

        if matches!(self.state.setup.scan, ScanStatus::Scanning)
            && self.state.setup.sources.is_empty()
        {
            return container.child(
                div()
                    .p(px(24.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_color(palette.on_surface_variant)
                    .child(Icon::new(IconName::LoaderCircle).text_color(palette.primary))
                    .child(div().text_sm().child(text.scanning)),
            );
        }

        if self.state.setup.sources.is_empty() {
            return container.child(
                div()
                    .p(px(24.0))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .font_semibold()
                            .text_color(palette.on_surface)
                            .child(
                                Icon::new(IconName::Search)
                                    .small()
                                    .text_color(palette.on_surface_variant),
                            )
                            .child(text.no_sources),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.on_surface_variant)
                            .child(text.scan_empty_hint),
                    ),
            );
        }

        container.children(
            self.state
                .setup
                .sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    let selected = self.state.setup.selected.as_ref() == Some(source);
                    let source_clone = source.clone();
                    let (kind_label, kind_icon, identifier) = match source {
                        Source::Xcan(serial) => (text.xcan_usb, IconName::Cpu, serial.as_str()),
                        Source::Jcan(serial) => (text.jcan_usb, IconName::Cpu, serial.as_str()),
                        Source::SocketCan(iface) => {
                            (text.socketcan_label, IconName::Network, iface.as_str())
                        }
                    };
                    let row_bg = if selected {
                        palette.secondary_container
                    } else {
                        palette.surface_container_low
                    };
                    let fg = if selected {
                        palette.on_secondary_container
                    } else {
                        palette.on_surface
                    };

                    div()
                        .id(("setup-source", index))
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .bg(row_bg)
                        .border_b_1()
                        .border_color(palette.outline_variant)
                        .when(selected, |el| el.border_l_4().border_color(palette.primary))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .when(!locked, |el| {
                            el.cursor_pointer()
                                .hover(|s| {
                                    if selected {
                                        s.bg(palette.primary_container)
                                    } else {
                                        s.bg(palette.surface_container_high)
                                    }
                                })
                                .on_click(cx.listener(move |desktop, _, _, cx| {
                                    desktop.state.setup.select_source(source_clone.clone());
                                    desktop.state.last_error = None;
                                    cx.notify();
                                }))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(Icon::new(kind_icon).xsmall().text_color(fg))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(if selected {
                                                    palette.on_secondary_container
                                                } else {
                                                    palette.on_surface_variant
                                                })
                                                .child(kind_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_sm()
                                        .font_semibold()
                                        .text_color(fg)
                                        .child(identifier.to_owned()),
                                ),
                        )
                        .when(selected, |el| {
                            el.child(
                                Icon::new(IconName::Check)
                                    .small()
                                    .text_color(palette.on_secondary_container),
                            )
                        })
                }),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn render_channel_config_body(
        &self,
        palette: &Md3Palette,
        mono_font: &gpui::SharedString,
        locked: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let Some(selected) = self.state.setup.selected.clone() else {
            return div()
                .py(px(32.0))
                .flex()
                .items_center()
                .gap_3()
                .text_color(palette.on_surface_variant)
                .child(
                    Icon::new(IconName::Info)
                        .small()
                        .text_color(palette.outline),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(text.select_adapter_hint),
                );
        };

        let timing_summary = format_channel_timing(&selected, &self.state.setup.usb, text);

        let mut body = div().flex().flex_col().gap(px(18.0));

        match &selected {
            Source::SocketCan(_) => {
                body = body
                    .child(md3_banner(
                        IconName::Info,
                        text.socketcan_channel_settings,
                        palette.primary_container,
                        palette.on_primary_container,
                        palette.outline_variant,
                        None,
                    ))
                    .child(md3_banner(
                        IconName::TriangleAlert,
                        text.socketcan_tx_notice,
                        palette.warning_container,
                        palette.on_warning_container,
                        palette.warning_border,
                        None,
                    ));
            }
            Source::Xcan(_) | Source::Jcan(_) => {
                let is_jcan = matches!(selected, Source::Jcan(_));
                let usb = self.state.setup.usb;
                let data_presets = if is_jcan {
                    JCAN_DATA_BITRATE_PRESETS
                } else {
                    XCAN_DATA_BITRATE_PRESETS
                };

                // Nominal bitrate
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.on_surface_variant)
                                .child(text.nominal_bitrate),
                        )
                        .child(
                            div().flex().flex_wrap().gap(px(6.0)).children(
                                NOMINAL_BITRATE_PRESETS
                                    .iter()
                                    .enumerate()
                                    .map(|(idx, &bps)| {
                                        let active = usb.nominal_bitrate == bps;
                                        choice_chip(
                                            ("nom-bps", idx),
                                            format_bitrate(bps),
                                            active,
                                            locked,
                                            palette,
                                        )
                                        .when(
                                            !locked,
                                            |el| {
                                                el.on_click(cx.listener(
                                                    move |desktop, _, _, cx| {
                                                        desktop.state.setup.usb.nominal_bitrate =
                                                            bps;
                                                        desktop.state.last_error = None;
                                                        cx.notify();
                                                    },
                                                ))
                                            },
                                        )
                                    }),
                            ),
                        ),
                );

                // Data bitrate (adapter-specific)
                body =
                    body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(palette.on_surface_variant)
                                    .child(text.data_bitrate),
                            )
                            .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                data_presets.iter().enumerate().map(|(idx, &opt_bps)| {
                                    let active = usb.data_bitrate == opt_bps;
                                    let label =
                                        opt_bps.map_or_else(|| text.off.to_owned(), format_bitrate);
                                    choice_chip(("data-bps", idx), label, active, locked, palette)
                                        .when(!locked, |el| {
                                            el.on_click(cx.listener(move |desktop, _, _, cx| {
                                                desktop.state.setup.set_data_bitrate(opt_bps);
                                                desktop.state.last_error = None;
                                                cx.notify();
                                            }))
                                        })
                                }),
                            )),
                    );

                // Nominal sample point
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.on_surface_variant)
                                .child(text.sample_point),
                        )
                        .child(div().flex().flex_wrap().gap(px(6.0)).children(
                            SAMPLE_POINT_PRESETS.iter().enumerate().map(|(idx, &sp)| {
                                let active = usb.sample_point == sp;
                                choice_chip(
                                    ("nom-sp", idx),
                                    format_sample_point(sp),
                                    active,
                                    locked,
                                    palette,
                                )
                                .when(!locked, |el| {
                                    el.on_click(cx.listener(move |desktop, _, _, cx| {
                                        desktop.state.setup.usb.sample_point = sp;
                                        desktop.state.last_error = None;
                                        cx.notify();
                                    }))
                                })
                            }),
                        )),
                );

                // Data sample point (enabled when CAN FD data bitrate is selected)
                let fd_enabled = usb.data_bitrate.is_some();
                let dsp_locked = locked || !fd_enabled;
                body =
                    body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(palette.on_surface_variant)
                                    .child(text.data_sample_point),
                            )
                            .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                DATA_SAMPLE_POINT_PRESETS.iter().enumerate().map(
                                    |(idx, &opt_sp)| {
                                        let active = usb.data_sample_point == opt_sp;
                                        let label = opt_sp.map_or_else(
                                            || text.use_nominal.to_owned(),
                                            format_sample_point,
                                        );
                                        choice_chip(
                                            ("data-sp", idx),
                                            label,
                                            active,
                                            dsp_locked,
                                            palette,
                                        )
                                        .when(
                                            !dsp_locked,
                                            |el| {
                                                el.on_click(cx.listener(
                                                    move |desktop, _, _, cx| {
                                                        desktop.state.setup.usb.data_sample_point =
                                                            opt_sp;
                                                        desktop.state.last_error = None;
                                                        cx.notify();
                                                    },
                                                ))
                                            },
                                        )
                                    },
                                ),
                            )),
                    );

                body = body.child(hairline_h(palette));

                // Listen-Only Switch with clear caption
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(palette.on_surface)
                                                .child(text.listen_only),
                                        )
                                        .when(usb.listen_only, |el| {
                                            el.child(status_badge(
                                                text.on,
                                                palette.warning_container,
                                                palette.on_warning_container,
                                                Some(palette.warning_border),
                                                Some(IconName::Eye),
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(palette.on_surface_variant)
                                        .child(text.listen_only_caption),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().child(
                                Switch::new("setup-listen-only")
                                    .checked(usb.listen_only)
                                    .disabled(locked)
                                    .on_change(cx.listener(|desktop, checked: &bool, _, cx| {
                                        desktop.state.setup.usb.listen_only = *checked;
                                        cx.notify();
                                    })),
                            ),
                        ),
                );

                // JCAN termination control (only for JCAN adapters)
                if is_jcan {
                    let term_options = [
                        (None, text.unchanged),
                        (Some(true), text.on),
                        (Some(false), text.off),
                    ];
                    body =
                        body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(section_heading(
                                    text.termination,
                                    Some(text.termination_caption.into()),
                                    palette,
                                ))
                                .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                    term_options.into_iter().enumerate().map(
                                        |(idx, (val, label))| {
                                            let active = usb.jcan_termination == val;
                                            choice_chip(
                                                ("jcan-term", idx),
                                                label,
                                                active,
                                                locked,
                                                palette,
                                            )
                                            .when(
                                                !locked,
                                                |el| {
                                                    el.on_click(cx.listener(
                                                        move |desktop, _, _, cx| {
                                                            desktop
                                                                .state
                                                                .setup
                                                                .usb
                                                                .jcan_termination = val;
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )
                                        },
                                    ),
                                )),
                        );
                }
            }
        }

        // Primary Action Row
        body = body.child(hairline_h(palette)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.on_surface)
                                .child(selected.to_string()),
                        )
                        .child(
                            div()
                                .font_family(mono_font.clone())
                                .text_xs()
                                .text_color(palette.on_surface_variant)
                                .child(timing_summary),
                        ),
                )
                .child(if self.bridge.has_session() {
                    outlined_button("setup-close-channel", text.close)
                        .danger()
                        .icon(IconName::Square)
                        .disabled(
                            self.quitting
                                || self.state.live.as_ref().is_some_and(|live| live.closing),
                        )
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.bridge.request_close(&mut desktop.state);
                            cx.notify();
                        }))
                } else {
                    filled_button("setup-open-channel", text.open)
                        .icon(IconName::Play)
                        .disabled(self.quitting)
                        .on_click(cx.listener(|desktop, _, window, cx| {
                            desktop.open_selected_channel(window, cx);
                            cx.notify();
                        }))
                }),
        );

        body
    }
}
