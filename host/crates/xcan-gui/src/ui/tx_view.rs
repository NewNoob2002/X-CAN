//! Adaptive 2-pane Transmit View:
//! - Left pane: Single-shot CAN/CAN-FD frame composer with inline validation and Filled Send CTA
//! - Right pane: Periodic TX job manager (add/edit form + job list + mandatory start confirmation)

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement, StatefulInteractiveElement as _,
    Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::checkbox::Checkbox;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
};

use crate::format::format_periodic_summary;
use crate::model::ActiveView;
use crate::theme::{Md3Palette, SHAPES};
use crate::tx::{FrameKind, JobStatus, SingleTxStatus};
use crate::ui::Desktop;
use crate::ui::widgets::{
    choice_chip, filled_button, hairline_h, md3_banner, outlined_button, section_heading,
    status_badge, tonal_button,
};

impl Desktop {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_transmit_view(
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
                    Icon::new(IconName::ArrowUp)
                        .large()
                        .text_color(palette.outline),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.on_surface_variant)
                        .child(text.open_tx_prompt),
                )
                .child(
                    tonal_button("tx-go-setup", text.go_to_setup, palette, cx)
                        .icon(IconName::Settings2)
                        .on_click(cx.listener(|desktop, _, _, cx| {
                            desktop.state.set_active_view(ActiveView::Setup);
                            cx.notify();
                        })),
                );
        };

        let can_tx = live.can_transmit() && !self.quitting;
        let single_pending = matches!(live.tx.single, SingleTxStatus::Pending);
        let single_validation = self.forms.single_tx.validate(Some(live));
        let periodic_validation = self.forms.periodic.build();
        let editing_slot = self.forms.periodic.editing;
        let editing_active = editing_slot
            .and_then(|slot| live.tx.job(slot))
            .is_some_and(|job| job.status.is_active());

        let kind_options = [
            (FrameKind::Classic, text.classic_data),
            (FrameKind::Rtr, text.rtr),
            (FrameKind::Fd, text.can_fd),
            (FrameKind::FdBrs, text.can_fd_brs),
        ];

        // Top contextual notices (SocketCAN kernel confirmation, Listen-Only)
        let mut notices = div().flex().flex_col().gap(px(6.0));
        let mut has_notices = false;
        if let Some(sc_notice) = live.socketcan_tx_notice(self.state.lang) {
            has_notices = true;
            notices = notices.child(md3_banner(
                IconName::Info,
                sc_notice,
                palette.primary_container,
                palette.on_primary_container,
                palette.outline_variant,
                None,
            ));
        }
        if live.is_listen_only() {
            has_notices = true;
            notices = notices.child(md3_banner(
                IconName::Eye,
                text.listen_only_send,
                palette.warning_container,
                palette.on_warning_container,
                palette.warning_border,
                None,
            ));
        }

        // Left pane: Single-Shot Composer
        let single_status_badge = {
            let label = match &live.tx.single {
                SingleTxStatus::Error(err) => format!("{} · {err}", text.send_failed),
                status => text.single_status(status).to_owned(),
            };
            let (bg, fg, icon) = match &live.tx.single {
                SingleTxStatus::Idle => (
                    palette.surface_container_highest,
                    palette.on_surface_variant,
                    IconName::Info,
                ),
                SingleTxStatus::Pending => (
                    palette.primary_container,
                    palette.on_primary_container,
                    IconName::LoaderCircle,
                ),
                SingleTxStatus::Confirmed => (
                    palette.success_container,
                    palette.on_success_container,
                    IconName::CircleCheck,
                ),
                SingleTxStatus::Error(_) => (
                    palette.error_container,
                    palette.on_error_container,
                    IconName::CircleAlert,
                ),
            };
            status_badge(label, bg, fg, None, Some(icon))
        };

        let left_pane = div()
            .id("tx-single-scroll")
            .w(px(400.0))
            .flex_shrink_0()
            .h_full()
            .bg(palette.surface_container_low)
            .border_r_1()
            .border_color(palette.outline_variant)
            .overflow_y_scrollbar()
            .p(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(section_heading(text.single_tx, None, palette))
                            .child(single_status_badge),
                    )
                    // ID + Extended
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(field_group(
                                text.id_hex,
                                Input::new(&self.tx_id_input).small(),
                                palette,
                            ))
                            .child(
                                div().pb(px(4.0)).child(
                                    Checkbox::new("tx-single-extended")
                                        .label(text.extended)
                                        .checked(self.forms.single_tx.extended)
                                        .on_change(cx.listener(
                                            |desktop, checked: &bool, _, cx| {
                                                desktop.forms.single_tx.extended = *checked;
                                                cx.notify();
                                            },
                                        )),
                                ),
                            ),
                    )
                    // Frame kind selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(field_label(text.frame_kind_label, palette))
                            .child(
                                div().flex().flex_wrap().gap(px(6.0)).children(
                                    kind_options.into_iter().enumerate().map(
                                        |(idx, (kind, label))| {
                                            choice_chip(
                                                ("tx-single-kind", idx),
                                                label,
                                                self.forms.single_tx.kind == kind,
                                                false,
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |desktop, _, window, cx| {
                                                    desktop.forms.single_tx.kind = kind;
                                                    if kind == FrameKind::Rtr {
                                                        desktop.forms.single_tx.payload.clear();
                                                        desktop.tx_payload_input.update(
                                                            cx,
                                                            |input, cx| {
                                                                input.set_value("", window, cx);
                                                            },
                                                        );
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                        },
                                    ),
                                ),
                            ),
                    )
                    // DLC & Payload
                    .child(field_group(
                        if self.forms.single_tx.kind == FrameKind::Rtr {
                            text.rtr_len_label
                        } else {
                            text.dlc_optional
                        },
                        Input::new(&self.tx_dlc_input).small(),
                        palette,
                    ))
                    .child(field_group(
                        text.payload,
                        Input::new(&self.tx_payload_input)
                            .small()
                            .disabled(self.forms.single_tx.kind == FrameKind::Rtr),
                        palette,
                    ))
                    // Inline validation message
                    .child(match &single_validation {
                        Ok(_) => div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_xs()
                            .text_color(palette.on_success_container)
                            .child(
                                Icon::new(IconName::CircleCheck)
                                    .xsmall()
                                    .text_color(palette.on_success_container),
                            )
                            .child(text.ready_to_send),
                        Err(err) => div()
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
                            .child(text.input_error(err)),
                    })
                    .child(hairline_h(palette))
                    .child(
                        div().flex().justify_end().child(
                            filled_button("tx-send-btn", text.send)
                                .icon(IconName::ArrowUp)
                                .disabled(!can_tx || single_pending || single_validation.is_err())
                                .on_click(cx.listener(|desktop, _, _, cx| {
                                    desktop.submit_single_tx();
                                    cx.notify();
                                })),
                        ),
                    ),
            );

        // Right pane: Periodic TX Job Manager
        let right_pane = div()
            .id("tx-periodic-scroll")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scrollbar()
            .p(px(20.0))
            .child(
                div()
                    .max_w(px(820.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(section_heading(
                                if editing_slot.is_some() {
                                    text.editing_job
                                } else {
                                    text.periodic_tx
                                },
                                None,
                                palette,
                            ))
                            .when(editing_slot.is_some(), |el| {
                                el.child(
                                    outlined_button("tx-periodic-cancel-edit", text.cancel_edit)
                                        .xsmall()
                                        .on_click(cx.listener(|desktop, _, window, cx| {
                                            desktop.forms.periodic.cancel_edit();
                                            desktop.sync_periodic_inputs_from_form(window, cx);
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    // Periodic editor form
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .p(px(14.0))
                            .rounded(SHAPES.md)
                            .bg(palette.surface_container_low)
                            .border_1()
                            .border_color(palette.outline_variant)
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(div().w(px(130.0)).child(field_group(
                                        text.id_hex,
                                        Input::new(&self.per_id_input).small(),
                                        palette,
                                    )))
                                    .child(
                                        div().pb(px(4.0)).child(
                                            Checkbox::new("tx-per-extended")
                                                .label(text.extended)
                                                .checked(self.forms.periodic.extended)
                                                .on_change(cx.listener(
                                                    |desktop, checked: &bool, _, cx| {
                                                        desktop.forms.periodic.extended = *checked;
                                                        cx.notify();
                                                    },
                                                )),
                                        ),
                                    )
                                    .child(div().w(px(110.0)).child(field_group(
                                        text.period_ms,
                                        Input::new(&self.per_period_input).small(),
                                        palette,
                                    )))
                                    .child(
                                        div().w(px(140.0)).child(field_group(
                                            text.count_optional,
                                            Input::new(&self.per_count_input)
                                                .small()
                                                .disabled(editing_active),
                                            palette,
                                        )),
                                    ),
                            )
                            .child(
                                div().flex().flex_wrap().gap(px(6.0)).children(
                                    kind_options.into_iter().enumerate().map(
                                        |(idx, (kind, label))| {
                                            choice_chip(
                                                ("tx-per-kind", idx),
                                                label,
                                                self.forms.periodic.kind == kind,
                                                false,
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |desktop, _, window, cx| {
                                                    desktop.forms.periodic.kind = kind;
                                                    if kind == FrameKind::Rtr {
                                                        desktop.forms.periodic.payload.clear();
                                                        desktop.per_payload_input.update(
                                                            cx,
                                                            |input, cx| {
                                                                input.set_value("", window, cx);
                                                            },
                                                        );
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                        },
                                    ),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap_3()
                                    .child(div().w(px(120.0)).child(field_group(
                                        if self.forms.periodic.kind == FrameKind::Rtr {
                                            text.rtr_len_label
                                        } else {
                                            text.dlc_optional
                                        },
                                        Input::new(&self.per_dlc_input).small(),
                                        palette,
                                    )))
                                    .child(div().flex_1().child(
                                        field_group(
                                            text.payload,
                                            Input::new(&self.per_payload_input).small().disabled(
                                                self.forms.periodic.kind == FrameKind::Rtr,
                                            ),
                                            palette,
                                        ),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(match &periodic_validation {
                                        Ok(_) => div()
                                            .text_xs()
                                            .text_color(palette.on_surface_variant)
                                            .child(if editing_active {
                                                text.count_while_running
                                            } else {
                                                text.ready_to_send
                                            }),
                                        Err(err) => div()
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
                                            .child(text.input_error(err)),
                                    })
                                    .child(
                                        tonal_button(
                                            "tx-periodic-submit",
                                            if editing_slot.is_some() {
                                                text.save_changes
                                            } else {
                                                text.add_job
                                            },
                                            palette,
                                            cx,
                                        )
                                        .small()
                                        .icon(if editing_slot.is_some() {
                                            IconName::Check
                                        } else {
                                            IconName::Plus
                                        })
                                        .disabled(periodic_validation.is_err() || self.quitting)
                                        .on_click(
                                            cx.listener(|desktop, _, window, cx| {
                                                desktop.submit_periodic_form(window, cx);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    // Periodic job list
                    .child(self.render_periodic_jobs_list(palette, &mono_font, can_tx, cx)),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.surface)
            .when(has_notices, |el| {
                el.child(
                    div()
                        .px(px(16.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(palette.outline_variant)
                        .child(notices),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(left_pane)
                    .child(right_pane),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_periodic_jobs_list(
        &self,
        palette: &Md3Palette,
        mono_font: &gpui::SharedString,
        can_tx: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let Some(live) = &self.state.live else {
            return div();
        };

        let jobs = live.tx.jobs();
        if jobs.is_empty() {
            return div()
                .py(px(24.0))
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .text_color(palette.on_surface_variant)
                .child(
                    Icon::new(IconName::Info)
                        .small()
                        .text_color(palette.outline),
                )
                .child(div().flex_1().min_w_0().child(text.no_periodic_jobs));
        }

        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(palette.outline_variant)
            .children(jobs.iter().enumerate().map(|(idx, job)| {
                let slot = job.slot;
                let active = job.status.is_active();
                let is_editing = self.forms.periodic.editing == Some(slot);
                let summary = format_periodic_summary(&job.draft, text);

                let (badge_surface, badge_text, badge_icon) = match &job.status {
                    JobStatus::Running => (
                        palette.success_container,
                        palette.on_success_container,
                        IconName::Play,
                    ),
                    JobStatus::Updating | JobStatus::Stopping => (
                        palette.primary_container,
                        palette.on_primary_container,
                        IconName::LoaderCircle,
                    ),
                    JobStatus::Completed => (
                        palette.secondary_container,
                        palette.on_secondary_container,
                        IconName::CircleCheck,
                    ),
                    JobStatus::Error(_) => (
                        palette.error_container,
                        palette.on_error_container,
                        IconName::CircleAlert,
                    ),
                    JobStatus::Stopped => (
                        palette.surface_container_highest,
                        palette.on_surface_variant,
                        IconName::Square,
                    ),
                };
                let status_label = match &job.status {
                    JobStatus::Error(err) => format!("{} · {err}", text.job_failed),
                    other => text.job_status(other).to_owned(),
                };

                div()
                    .w_full()
                    .py(px(10.0))
                    .px(px(10.0))
                    .bg(if is_editing {
                        palette.secondary_container
                    } else {
                        palette.surface
                    })
                    .border_b_1()
                    .border_color(palette.outline_variant)
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .min_w_0()
                            .child(
                                div()
                                    .font_family(mono_font.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(if is_editing {
                                        palette.on_secondary_container
                                    } else {
                                        palette.on_surface
                                    })
                                    .child(summary),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .child(status_badge(
                                        status_label,
                                        badge_surface,
                                        badge_text,
                                        None,
                                        Some(badge_icon),
                                    ))
                                    .child(
                                        div()
                                            .font_family(mono_font.clone())
                                            .text_xs()
                                            .text_color(palette.on_surface_variant)
                                            .child(format!(
                                                "{}: {}",
                                                text.confirmed_count, job.confirmed
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(if active {
                                outlined_button(("job-stop", idx), text.stop_job)
                                    .xsmall()
                                    .danger()
                                    .icon(IconName::Square)
                                    .disabled(
                                        self.quitting || matches!(job.status, JobStatus::Stopping),
                                    )
                                    .on_click(cx.listener(move |desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            desktop.state.last_error =
                                                desktop.bridge.stop_job(live, slot, false).err();
                                        }
                                        cx.notify();
                                    }))
                            } else {
                                tonal_button(("job-start", idx), text.start_job, palette, cx)
                                    .xsmall()
                                    .icon(IconName::Play)
                                    .disabled(!can_tx)
                                    .on_click(cx.listener(move |desktop, _, _, cx| {
                                        if let Some(live) = &mut desktop.state.live {
                                            desktop.state.last_error =
                                                live.tx.request_start(slot).err();
                                        }
                                        cx.notify();
                                    }))
                            })
                            .child(
                                outlined_button(("job-edit", idx), text.edit_job)
                                    .xsmall()
                                    .disabled(self.quitting)
                                    .on_click(cx.listener(move |desktop, _, window, cx| {
                                        if let Some(job) = desktop
                                            .state
                                            .live
                                            .as_ref()
                                            .and_then(|live| live.tx.job(slot))
                                        {
                                            let draft = job.draft.clone();
                                            desktop.forms.periodic.load_from(slot, &draft);
                                            desktop.sync_periodic_inputs_from_form(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                outlined_button(("job-delete", idx), text.delete_job)
                                    .xsmall()
                                    .danger()
                                    .icon(IconName::Delete)
                                    .disabled(self.quitting)
                                    .on_click(cx.listener(move |desktop, _, window, cx| {
                                        if desktop.forms.periodic.editing == Some(slot) {
                                            desktop.forms.periodic.cancel_edit();
                                            desktop.sync_periodic_inputs_from_form(window, cx);
                                        }
                                        if let Some(live) = &mut desktop.state.live {
                                            desktop.state.last_error =
                                                desktop.bridge.stop_job(live, slot, true).err();
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
            }))
    }
}

fn field_label(label: &'static str, palette: &Md3Palette) -> gpui::Div {
    div()
        .text_xs()
        .font_semibold()
        .text_color(palette.on_surface_variant)
        .child(label)
}

fn field_group(label: &'static str, control: impl IntoElement, palette: &Md3Palette) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .flex_1()
        .min_w_0()
        .child(field_label(label, palette))
        .child(control)
}
