//! Live Frames View: Display filter toolbar, recording-independence notice,
//! and virtualized (`gpui::uniform_list`) frame table.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::input::Input;
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _};
use xcan_core::FrameDirection;

use crate::format::{
    format_ascii_preview, format_can_id, format_direction, format_dlc, format_hex_bytes,
    format_timestamp,
};
use crate::model::{ActiveView, FilterIdType};
use crate::theme::Md3Palette;
use crate::ui::Desktop;
use crate::ui::widgets::{choice_chip, flag_pill, outlined_button, status_badge, tonal_button};

impl Desktop {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_live_view(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();

        let Some(live) = &self.state.live else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .bg(palette.surface)
                .child(
                    Icon::new(IconName::SquareTerminal)
                        .large()
                        .text_color(palette.outline),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.on_surface_variant)
                        .child(text.open_setup_prompt),
                )
                .child(
                    tonal_button("live-go-setup", text.go_to_setup, palette, cx)
                        .icon(IconName::Settings2)
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.state.set_active_view(ActiveView::Setup);
                            cx.notify();
                        })),
                );
        };

        let paused = live.display.is_paused();
        let follow = live.display.follow_tail;
        let filter_active = live.display.is_filter_active();
        let shown_count = self.cached_live_indices.len();
        let total_ring = live.display.live_ring_len();
        let id_type_options = [
            (FilterIdType::Any, text.any),
            (FilterIdType::Standard, text.standard),
            (FilterIdType::Extended, text.extended),
        ];

        let toolbar = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .bg(palette.surface_container_low)
            .border_b_1()
            .border_color(palette.outline_variant)
            // Row 1: Filter inputs & view controls
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(128.0))
                                    .child(Input::new(&self.filter_id_input).small()),
                            )
                            .child(
                                div()
                                    .w(px(128.0))
                                    .child(Input::new(&self.filter_mask_input).small()),
                            )
                            .child(div().flex().items_center().gap(px(4.0)).children(
                                id_type_options.into_iter().enumerate().map(
                                    |(idx, (kind, label))| {
                                        let selected = self.forms.filter.id_type == kind;
                                        choice_chip(
                                            ("live-filter-type", idx),
                                            label,
                                            selected,
                                            false,
                                            palette,
                                        )
                                        .on_click(
                                            cx.listener(move |desktop, _, _, cx| {
                                                desktop.forms.filter.id_type = kind;
                                                desktop.apply_filter_from_forms();
                                                cx.notify();
                                            }),
                                        )
                                    },
                                ),
                            ))
                            .child(
                                tonal_button("live-filter-apply", text.apply, palette, cx)
                                    .small()
                                    .on_click(cx.listener(|desktop, _, _, cx| {
                                        desktop.apply_filter_from_forms();
                                        cx.notify();
                                    })),
                            )
                            .when(
                                filter_active
                                    || !self.forms.filter.id.is_empty()
                                    || !self.forms.filter.mask.is_empty()
                                    || self.forms.filter.error.is_some(),
                                |el| {
                                    el.child(
                                        outlined_button("live-filter-reset", text.reset)
                                            .small()
                                            .on_click(cx.listener(|desktop, _, window, cx| {
                                                desktop.reset_filter_inputs(window, cx);
                                                cx.notify();
                                            })),
                                    )
                                },
                            ),
                    )
                    // View actions: Pause/Resume, Auto-Follow, Clear
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if paused {
                                tonal_button("live-pause-toggle", text.resume, palette, cx)
                                    .small()
                                    .icon(IconName::Play)
                                    .on_click(cx.listener(|desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            live.display.set_paused(false);
                                        }
                                        desktop.sync_cached_views();
                                        cx.notify();
                                    }))
                            } else {
                                outlined_button("live-pause-toggle", text.pause)
                                    .small()
                                    .icon(IconName::Pause)
                                    .on_click(cx.listener(|desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            live.display.set_paused(true);
                                        }
                                        desktop.sync_cached_views();
                                        cx.notify();
                                    }))
                            })
                            .child(
                                choice_chip(
                                    "live-follow-toggle",
                                    text.follow,
                                    follow,
                                    false,
                                    palette,
                                )
                                .on_click(cx.listener(
                                    |desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            live.display.follow_tail = !live.display.follow_tail;
                                            if live.display.follow_tail && !live.display.is_paused()
                                            {
                                                desktop.scroll_live_to_tail();
                                            }
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                outlined_button("live-clear", text.clear)
                                    .small()
                                    .icon(IconName::Delete)
                                    .on_click(cx.listener(|desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            live.display.clear();
                                        }
                                        desktop.sync_cached_views();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Row 2: Explicit filter-independence notice + paused/count summary
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_xs()
                            .text_color(palette.on_surface_variant)
                            .child(
                                Icon::new(IconName::Info)
                                    .xsmall()
                                    .text_color(palette.primary),
                            )
                            .child(text.filter_notice),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(paused, |el| {
                                el.child(status_badge(
                                    text.paused,
                                    palette.warning_container,
                                    palette.on_warning_container,
                                    Some(palette.warning_border),
                                    Some(IconName::Pause),
                                ))
                            })
                            .when(filter_active, |el| {
                                el.child(status_badge(
                                    text.filter_active,
                                    palette.primary_container,
                                    palette.on_primary_container,
                                    None,
                                    Some(IconName::Search),
                                ))
                            })
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_xs()
                                    .text_color(palette.on_surface_variant)
                                    .child(format!(
                                        "{shown_count} / {total_ring} {}",
                                        text.frames_shown
                                    )),
                            ),
                    ),
            )
            .when_some(self.forms.filter.error.as_ref(), |el, err| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_xs()
                        .text_color(palette.error)
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .xsmall()
                                .text_color(palette.error),
                        )
                        .child(err.clone()),
                )
            });

        // Table header
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px(px(14.0))
            .py(px(6.0))
            .bg(palette.surface_container_default)
            .border_b_1()
            .border_color(palette.outline_variant)
            .font_family(mono_font.clone())
            .text_xs()
            .font_semibold()
            .text_color(palette.on_surface_variant)
            .child(div().w(px(54.0)).flex_shrink_0().child(text.seq))
            .child(div().w(px(100.0)).flex_shrink_0().child(text.timestamp))
            .child(div().w(px(68.0)).flex_shrink_0().child(text.direction))
            .child(div().w(px(86.0)).flex_shrink_0().child(text.id))
            .child(div().w(px(138.0)).flex_shrink_0().child(text.flags))
            .child(div().w(px(34.0)).flex_shrink_0().child(text.dlc))
            .child(div().flex_1().min_w_0().child(text.data))
            .child(div().w(px(108.0)).flex_shrink_0().child(text.ascii));

        let palette_copy = *palette;
        let list_body = if shown_count == 0 {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(palette.on_surface_variant)
                .child(Icon::new(IconName::Inbox).text_color(palette.outline))
                .child(div().text_sm().child(text.empty_frames))
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    uniform_list(
                        "live-frames-uniform-list",
                        shown_count,
                        cx.processor(move |desktop, range: std::ops::Range<usize>, _window, cx| {
                            let mono = cx.theme().mono_font_family.clone();
                            let text = desktop.state.lang.text();
                            let Some(live) = &desktop.state.live else {
                                return Vec::new();
                            };
                            let mut rows = Vec::with_capacity(range.len());
                            for display_idx in range {
                                let Some(&ring_idx) = desktop.cached_live_indices.get(display_idx)
                                else {
                                    continue;
                                };
                                let Some((seq, entry)) = live.display.live_frame_at(ring_idx)
                                else {
                                    continue;
                                };
                                let frame = &entry.frame;
                                let row_bg = if display_idx % 2 == 0 {
                                    palette_copy.surface
                                } else {
                                    palette_copy.surface_container_lowest
                                };
                                let (dir_surface, dir_text) = match frame.direction {
                                    FrameDirection::Rx => {
                                        (palette_copy.rx_container, palette_copy.on_rx_container)
                                    }
                                    FrameDirection::TxEcho => {
                                        (palette_copy.tx_container, palette_copy.on_tx_container)
                                    }
                                    FrameDirection::Error => (
                                        palette_copy.error_container,
                                        palette_copy.on_error_container,
                                    ),
                                };

                                let mut flags = div()
                                    .w(px(138.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .overflow_hidden();
                                if frame.extended {
                                    flags = flags.child(flag_pill(
                                        text.ext_short,
                                        palette_copy.surface_container_highest,
                                        palette_copy.on_surface_variant,
                                        None,
                                    ));
                                }
                                if frame.fd {
                                    flags = flags.child(flag_pill(
                                        text.fd_short,
                                        palette_copy.fd_container,
                                        palette_copy.on_fd_container,
                                        None,
                                    ));
                                }
                                if frame.brs {
                                    flags = flags.child(flag_pill(
                                        text.brs,
                                        palette_copy.brs_container,
                                        palette_copy.on_brs_container,
                                        None,
                                    ));
                                }
                                if frame.esi {
                                    flags = flags.child(flag_pill(
                                        text.esi,
                                        palette_copy.warning_container,
                                        palette_copy.on_warning_container,
                                        None,
                                    ));
                                }
                                if frame.rtr {
                                    flags = flags.child(flag_pill(
                                        text.rtr,
                                        palette_copy.secondary_container,
                                        palette_copy.on_secondary_container,
                                        None,
                                    ));
                                }
                                if frame.error {
                                    flags = flags.child(flag_pill(
                                        text.err_flag,
                                        palette_copy.error_container,
                                        palette_copy.on_error_container,
                                        Some(palette_copy.error),
                                    ));
                                }
                                if frame.overflow {
                                    flags = flags.child(flag_pill(
                                        text.ovf_short,
                                        palette_copy.warning_container,
                                        palette_copy.on_warning_container,
                                        Some(palette_copy.warning_border),
                                    ));
                                }

                                let data_text = SharedString::from(if frame.rtr {
                                    format!("RTR ({})", frame.data.len())
                                } else {
                                    format_hex_bytes(&frame.data)
                                });

                                rows.push(
                                    div()
                                        .w_full()
                                        .h(px(28.0))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px(px(14.0))
                                        .bg(row_bg)
                                        .border_b_1()
                                        .border_color(palette_copy.outline_variant)
                                        .font_family(mono.clone())
                                        .text_xs()
                                        .text_color(palette_copy.on_surface)
                                        .child(
                                            div()
                                                .w(px(54.0))
                                                .flex_shrink_0()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(seq.to_string()),
                                        )
                                        .child(
                                            div()
                                                .w(px(100.0))
                                                .flex_shrink_0()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(format_timestamp(entry)),
                                        )
                                        .child(div().w(px(68.0)).flex_shrink_0().child(flag_pill(
                                            format_direction(frame.direction),
                                            dir_surface,
                                            dir_text,
                                            None,
                                        )))
                                        .child(
                                            div()
                                                .w(px(86.0))
                                                .flex_shrink_0()
                                                .font_semibold()
                                                .child(format_can_id(frame.id, frame.extended)),
                                        )
                                        .child(flags)
                                        .child(
                                            div()
                                                .w(px(34.0))
                                                .flex_shrink_0()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(format_dlc(frame)),
                                        )
                                        .child(
                                            div()
                                                .id(("frame-data", display_idx))
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .when(frame.data.len() > 8 && !frame.rtr, |el| {
                                                    let data = data_text.clone();
                                                    el.tooltip(move |window, cx| {
                                                        Tooltip::new(data.clone()).build(window, cx)
                                                    })
                                                })
                                                .child(data_text),
                                        )
                                        .child(
                                            div()
                                                .w(px(108.0))
                                                .flex_shrink_0()
                                                .text_ellipsis()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(format_ascii_preview(
                                                    &frame.data,
                                                    frame.rtr,
                                                )),
                                        ),
                                );
                            }
                            rows
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.live_scroll),
                )
                .child(Scrollbar::vertical(&self.live_scroll))
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.surface)
            .child(toolbar)
            .child(header)
            .child(list_body)
    }
}
