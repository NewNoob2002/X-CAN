//! Per-ID View: Virtualized deterministic `(id, extended)` table with
//! non-color-only changed-byte highlights (`IdRow::changed_bytes` bitmask).

use gpui::{
    Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _};

use crate::format::{format_can_id, format_dlc, format_period};
use crate::model::ActiveView;
use crate::theme::{Md3Palette, SHAPES};
use crate::ui::Desktop;
use crate::ui::widgets::{flag_pill, outlined_button, status_badge, tonal_button};

impl Desktop {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_per_id_view(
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
                    Icon::new(IconName::LayoutDashboard)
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
                    tonal_button("perid-go-setup", text.go_to_setup, palette, cx)
                        .icon(IconName::Settings2)
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.state.set_active_view(ActiveView::Setup);
                            cx.notify();
                        })),
                );
        };

        let paused = live.display.is_paused();
        let filter_active = live.display.is_filter_active();
        let shown_count = self.cached_per_id_indices.len();
        let total_ids = live.display.visible_ids().len();

        let toolbar = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(16.0))
            .py(px(10.0))
            .bg(palette.surface_container_low)
            .border_b_1()
            .border_color(palette.outline_variant)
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
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(palette.on_surface)
                                    .child(text.per_id),
                            )
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_xs()
                                    .text_color(palette.on_surface_variant)
                                    .child(format!(
                                        "{shown_count} / {total_ids} {}",
                                        text.ids_shown
                                    )),
                            )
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
                                .child(
                                    outlined_button("perid-clear-filter", text.clear_filter)
                                        .xsmall()
                                        .on_click(cx.listener(|desktop, _, window, cx| {
                                            desktop.reset_filter_inputs(window, cx);
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(if paused {
                                tonal_button("perid-pause-toggle", text.resume, palette, cx)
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
                                outlined_button("perid-pause-toggle", text.pause)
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
                                outlined_button("perid-clear", text.clear)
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
            // Legend for non-color-only changed-byte highlighting
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(palette.on_surface_variant)
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(SHAPES.xs)
                            .bg(palette.changed_byte_container)
                            .text_color(palette.on_changed_byte_container)
                            .border_1()
                            .border_b_2()
                            .border_color(palette.changed_byte_border)
                            .font_bold()
                            .child("Δ"),
                    )
                    .child(text.changed_byte_legend),
            );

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
            .child(div().w(px(108.0)).flex_shrink_0().child(text.id))
            .child(div().w(px(140.0)).flex_shrink_0().child(text.type_flags))
            .child(div().w(px(84.0)).flex_shrink_0().child(text.count))
            .child(div().w(px(96.0)).flex_shrink_0().child(text.period))
            .child(div().w(px(44.0)).flex_shrink_0().child(text.dlc))
            .child(div().flex_1().min_w(px(200.0)).child(text.data));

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
                        "per-id-uniform-list",
                        shown_count,
                        cx.processor(move |desktop, range: std::ops::Range<usize>, _window, cx| {
                            let mono = cx.theme().mono_font_family.clone();
                            let text = desktop.state.lang.text();
                            let Some(live) = &desktop.state.live else {
                                return Vec::new();
                            };
                            let mut rows = Vec::with_capacity(range.len());
                            for display_idx in range {
                                let Some(&id_idx) = desktop.cached_per_id_indices.get(display_idx)
                                else {
                                    continue;
                                };
                                let Some(row) = live.display.per_id_at(id_idx) else {
                                    continue;
                                };
                                let frame = &row.last_frame;
                                let row_bg = if display_idx % 2 == 0 {
                                    palette_copy.surface
                                } else {
                                    palette_copy.surface_container_lowest
                                };

                                let mut badges = div()
                                    .w(px(140.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(flag_pill(
                                        if row.extended {
                                            text.ext_short
                                        } else {
                                            text.std_short
                                        },
                                        palette_copy.surface_container_highest,
                                        palette_copy.on_surface_variant,
                                        None,
                                    ));
                                if frame.fd {
                                    badges = badges.child(flag_pill(
                                        text.fd_short,
                                        palette_copy.fd_container,
                                        palette_copy.on_fd_container,
                                        None,
                                    ));
                                }
                                if frame.brs {
                                    badges = badges.child(flag_pill(
                                        text.brs,
                                        palette_copy.brs_container,
                                        palette_copy.on_brs_container,
                                        None,
                                    ));
                                }
                                if frame.rtr {
                                    badges = badges.child(flag_pill(
                                        text.rtr,
                                        palette_copy.secondary_container,
                                        palette_copy.on_secondary_container,
                                        None,
                                    ));
                                }

                                // Per-byte hex display with non-color-only changed-byte emphasis
                                let data_cell = if frame.rtr {
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .text_color(palette_copy.on_surface_variant)
                                        .child(format!("RTR ({})", frame.data.len()))
                                } else if frame.data.is_empty() {
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .text_color(palette_copy.on_surface_variant)
                                        .child("—")
                                } else {
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .overflow_hidden()
                                        .children(frame.data.iter().enumerate().map(
                                            |(byte_idx, &byte)| {
                                                let changed = byte_idx < 64
                                                    && (row.changed_bytes & (1u64 << byte_idx))
                                                        != 0;
                                                if changed {
                                                    div()
                                                        .px(px(4.0))
                                                        .py(px(1.0))
                                                        .rounded(SHAPES.xs)
                                                        .bg(palette_copy.changed_byte_container)
                                                        .text_color(
                                                            palette_copy.on_changed_byte_container,
                                                        )
                                                        .border_1()
                                                        .border_b_2()
                                                        .border_color(
                                                            palette_copy.changed_byte_border,
                                                        )
                                                        .font_bold()
                                                        .child(format!("{byte:02X}"))
                                                } else {
                                                    div()
                                                        .px(px(3.0))
                                                        .py(px(1.0))
                                                        .text_color(palette_copy.on_surface)
                                                        .child(format!("{byte:02X}"))
                                                }
                                            },
                                        ))
                                };

                                rows.push(
                                    div()
                                        .w_full()
                                        .h(px(32.0))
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
                                                .w(px(108.0))
                                                .flex_shrink_0()
                                                .font_semibold()
                                                .child(format_can_id(row.id, row.extended)),
                                        )
                                        .child(badges)
                                        .child(
                                            div()
                                                .w(px(84.0))
                                                .flex_shrink_0()
                                                .child(row.count.to_string()),
                                        )
                                        .child(
                                            div()
                                                .w(px(96.0))
                                                .flex_shrink_0()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(format_period(row.period)),
                                        )
                                        .child(
                                            div()
                                                .w(px(44.0))
                                                .flex_shrink_0()
                                                .text_color(palette_copy.on_surface_variant)
                                                .child(format_dlc(frame)),
                                        )
                                        .child(data_cell),
                                );
                            }
                            rows
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.per_id_scroll),
                )
                .child(Scrollbar::vertical(&self.per_id_scroll))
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
