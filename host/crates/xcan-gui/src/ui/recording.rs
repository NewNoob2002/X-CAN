//! State-driven Material Design 3 Modal Dialogs:
//! 1. Mandatory Overwrite Confirmation Dialog (`RecordingStatus::ConfirmOverwrite`)
//! 2. Mandatory Periodic TX Confirmation Dialog (`TxState::start_confirmation`)
//! 3. Bus Restart Confirmation Dialog (when active periodic TX jobs exist)
//! 4. Capture Recording Controls Dialog (direct path input + native Save picker + format)

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
};
use xcan_core::capture::CaptureFormat;

use crate::format::format_periodic_summary;
use crate::model::RecordingStatus;
use crate::theme::{Md3Palette, SHAPES};
use crate::ui::Desktop;
use crate::ui::widgets::{choice_chip, filled_button, md3_banner, outlined_button, status_badge};

impl Desktop {
    /// Render at most one active Material Design 3 modal dialog driven directly by `GuiState`.
    /// Never stacks modals; mandatory safety confirmations take precedence.
    pub(crate) fn render_modal_layer(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        // 1. Mandatory Overwrite Confirmation Dialog
        if let Some(live) = &self.state.live
            && let RecordingStatus::ConfirmOverwrite(config) = &live.recording.status
        {
            return Some(
                self.render_overwrite_confirm_dialog(
                    &config.path.to_string_lossy(),
                    config.format,
                    palette,
                    cx,
                )
                .into_any_element(),
            );
        }

        // 2. Mandatory Periodic TX Confirmation Dialog
        if let Some(live) = &self.state.live
            && let Some(slot) = live.tx.start_confirmation()
            && let Some(job) = live.tx.job(slot)
        {
            let summary = format_periodic_summary(&job.draft, self.state.lang.text());
            return Some(
                self.render_periodic_confirm_dialog(slot, summary, palette, cx)
                    .into_any_element(),
            );
        }

        // 3. Restart Bus Confirmation Dialog (when active periodic jobs will be cancelled)
        if self.forms.confirm_restart_open && self.state.live.is_some() {
            return Some(
                self.render_restart_confirm_dialog(palette, cx)
                    .into_any_element(),
            );
        }

        // 4. Recording Controls Dialog
        if self.forms.recording_dialog_open && self.state.live.is_some() {
            return Some(self.render_recording_dialog(palette, cx).into_any_element());
        }

        None
    }

    fn render_overwrite_confirm_dialog(
        &self,
        path_display: &str,
        format: CaptureFormat,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();

        dialog_scrim(
            palette,
            dialog_card(
                palette,
                IconName::TriangleAlert,
                palette.error,
                text.confirm_overwrite_title,
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.on_surface_variant)
                            .child(text.confirm_overwrite_detail),
                    )
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(SHAPES.sm)
                            .bg(palette.surface_container_low)
                            .border_1()
                            .border_color(palette.outline_variant)
                            .font_family(mono_font)
                            .text_xs()
                            .text_color(palette.on_surface)
                            .child(format!("{path_display}  [{}]", text.format(format))),
                    ),
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        outlined_button("overwrite-cancel", text.cancel)
                            .small()
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    live.recording.cancel_overwrite();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("overwrite-confirm")
                            .small()
                            .danger()
                            .rounded(ButtonRounded::Size(SHAPES.sm))
                            .icon(IconName::TriangleAlert)
                            .label(text.overwrite)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    desktop.state.last_error =
                                        desktop.bridge.confirm_overwrite(live).err();
                                }
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    fn render_periodic_confirm_dialog(
        &self,
        slot: crate::tx::JobSlot,
        summary: String,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();

        dialog_scrim(
            palette,
            dialog_card(
                palette,
                IconName::TriangleAlert,
                palette.tertiary,
                text.confirm_periodic_title,
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.on_surface_variant)
                            .child(text.confirm_periodic_detail),
                    )
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(SHAPES.sm)
                            .bg(palette.surface_container_low)
                            .border_1()
                            .border_color(palette.outline_variant)
                            .font_family(mono_font)
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.on_surface)
                            .child(summary),
                    ),
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        outlined_button("periodic-confirm-cancel", text.cancel)
                            .small()
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    live.tx.cancel_start();
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        filled_button("periodic-confirm-ok", text.confirm)
                            .small()
                            .icon(IconName::Play)
                            .on_click(cx.listener(move |desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    desktop.state.last_error =
                                        desktop.bridge.confirm_start(live, slot).err();
                                }
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    fn render_restart_confirm_dialog(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();

        dialog_scrim(
            palette,
            dialog_card(
                palette,
                IconName::RotateCw,
                palette.tertiary,
                text.confirm_restart_title,
                div()
                    .text_sm()
                    .text_color(palette.on_surface_variant)
                    .child(text.confirm_restart),
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        outlined_button("restart-confirm-cancel", text.cancel)
                            .small()
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.forms.confirm_restart_open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("restart-confirm-ok")
                            .small()
                            .danger()
                            .rounded(ButtonRounded::Size(SHAPES.sm))
                            .icon(IconName::RotateCw)
                            .label(text.restart)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.forms.confirm_restart_open = false;
                                if let Some(live) = &mut desktop.state.live {
                                    desktop.state.last_error = desktop.bridge.restart(live).err();
                                }
                                cx.notify();
                            })),
                    ),
            ),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn render_recording_dialog(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let mono_font = cx.theme().mono_font_family.clone();
        let Some(live) = &self.state.live else {
            return div();
        };

        let is_active = matches!(live.recording.status, RecordingStatus::Active);
        let is_busy = matches!(
            live.recording.status,
            RecordingStatus::Starting | RecordingStatus::Flushing
        );
        let locked = is_active || is_busy || self.quitting;

        let (badge_surface, badge_text, badge_icon) = match &live.recording.status {
            RecordingStatus::Active => (
                palette.recording_container,
                palette.on_recording_container,
                IconName::HardDrive,
            ),
            RecordingStatus::Starting | RecordingStatus::Flushing => (
                palette.primary_container,
                palette.on_primary_container,
                IconName::LoaderCircle,
            ),
            RecordingStatus::Finished => (
                palette.success_container,
                palette.on_success_container,
                IconName::CircleCheck,
            ),
            RecordingStatus::Error(_) => (
                palette.error_container,
                palette.on_error_container,
                IconName::CircleAlert,
            ),
            RecordingStatus::Idle | RecordingStatus::ConfirmOverwrite(_) => (
                palette.surface_container_highest,
                palette.on_surface_variant,
                IconName::Info,
            ),
        };
        let status_label = match &live.recording.status {
            RecordingStatus::Error(err) => format!("{} · {err}", text.recording_failed),
            other => text.recording_status(other).to_owned(),
        };

        let formats = [
            (CaptureFormat::Csv, text.csv),
            (CaptureFormat::Jsonl, text.jsonl),
            (CaptureFormat::Candump, text.candump),
        ];

        dialog_scrim(
            palette,
            dialog_card(
                palette,
                IconName::HardDrive,
                if is_active {
                    palette.recording
                } else {
                    palette.primary
                },
                text.recording_title,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    // Status + flushed frames count
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(status_badge(
                                status_label,
                                badge_surface,
                                badge_text,
                                None,
                                Some(badge_icon),
                            ))
                            .when_some(live.recording.flushed_frames, |el, count| {
                                el.child(
                                    div()
                                        .font_family(mono_font.clone())
                                        .text_xs()
                                        .text_color(palette.on_surface_variant)
                                        .child(format!("{}: {count}", text.flushed_frames)),
                                )
                            }),
                    )
                    // File path input + Browse button
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(palette.on_surface_variant)
                                    .child(text.recording_path),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.recording_path_input)
                                                .small()
                                                .disabled(locked),
                                        ),
                                    )
                                    .child(
                                        outlined_button("rec-browse", text.browse)
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .disabled(locked)
                                            .on_click(cx.listener(|desktop, _, window, cx| {
                                                desktop.browse_recording_path(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    // Capture format selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(palette.on_surface_variant)
                                    .child(text.recording_format),
                            )
                            .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                formats.into_iter().enumerate().map(|(idx, (fmt, label))| {
                                    let selected = live.recording.format == fmt;
                                    choice_chip(("rec-fmt", idx), label, selected, locked, palette)
                                        .when(!locked, |el| {
                                            el.on_click(cx.listener(
                                                move |desktop, _, window, cx| {
                                                    let current = desktop
                                                        .recording_path_input
                                                        .read(cx)
                                                        .value();
                                                    if let Some(live) = &mut desktop.state.live {
                                                        super::state::UiFormState::set_recording_format(
                                                            live, &current, fmt,
                                                        );
                                                        let path_str = live
                                                            .recording
                                                            .path
                                                            .to_string_lossy()
                                                            .into_owned();
                                                        desktop.recording_path_input.update(
                                                            cx,
                                                            |input, cx| {
                                                                input.set_value(
                                                                    path_str, window, cx,
                                                                );
                                                            },
                                                        );
                                                    }
                                                    cx.notify();
                                                },
                                            ))
                                        })
                                }),
                            )),
                    )
                    // Recording drops warning if any
                    .when(live.totals.recording_drops > 0, |el| {
                        el.child(md3_banner(
                            IconName::TriangleAlert,
                            format!("{}: {}", text.recording_drops, live.totals.recording_drops),
                            palette.warning_container,
                            palette.on_warning_container,
                            palette.warning_border,
                            None,
                        ))
                    })
                    .when(self.forms.file_picker_error, |el| {
                        el.child(md3_banner(
                            IconName::Info,
                            text.save_dialog_failed,
                            palette.warning_container,
                            palette.on_warning_container,
                            palette.warning_border,
                            None,
                        ))
                    })
                    // Filter-independence reminder
                    .child(md3_banner(
                        IconName::Info,
                        text.filter_notice,
                        palette.primary_container,
                        palette.on_primary_container,
                        palette.outline_variant,
                        None,
                    )),
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        outlined_button("rec-dialog-close", text.close_dialog)
                            .small()
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.forms.recording_dialog_open = false;
                                desktop.forms.file_picker_error = false;
                                cx.notify();
                            })),
                    )
                    .child(if is_active {
                        Button::new("rec-stop-btn")
                            .small()
                            .danger()
                            .rounded(ButtonRounded::Size(SHAPES.sm))
                            .icon(IconName::Square)
                            .label(text.stop_recording)
                            .disabled(is_busy || self.quitting)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                if let Some(live) = &mut desktop.state.live {
                                    desktop.state.last_error =
                                        desktop.bridge.stop_recording(live).err();
                                }
                                cx.notify();
                            }))
                    } else {
                        filled_button("rec-start-btn", text.start_recording)
                            .small()
                            .icon(IconName::Play)
                            .disabled(is_busy || self.quitting)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.start_recording_from_input(cx);
                                cx.notify();
                            }))
                    }),
            ),
        )
    }
}

fn dialog_scrim(palette: &Md3Palette, dialog: impl IntoElement) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .bg(palette.scrim)
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .occlude()
        .child(dialog)
}

fn dialog_card(
    palette: &Md3Palette,
    icon: IconName,
    icon_color: gpui::Hsla,
    title: impl Into<SharedString>,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> gpui::Div {
    div()
        .w(px(500.0))
        .max_w_full()
        .rounded(SHAPES.lg)
        .bg(palette.surface_container_high)
        .border_1()
        .border_color(palette.outline_variant)
        .p(px(22.0))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(Icon::new(icon).text_color(icon_color))
                .child(
                    div()
                        .text_base()
                        .font_semibold()
                        .text_color(palette.on_surface)
                        .child(title.into()),
                ),
        )
        .child(body)
        .child(footer)
}
