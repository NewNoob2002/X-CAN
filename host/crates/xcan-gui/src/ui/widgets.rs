//! Shared Material Design 3 UI building blocks consuming only [`Md3Palette`] tokens.

use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonRounded, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _};

use crate::theme::{Md3Palette, SHAPES};

/// Compact semantic status badge with optional icon so meaning is never color-only.
pub fn status_badge(
    label: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    border: Option<Hsla>,
    icon: Option<IconName>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(SHAPES.xs)
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_semibold()
        .when_some(border, |el, b| el.border_1().border_color(b))
        .when_some(icon, |el, name| {
            el.child(Icon::new(name).xsmall().text_color(fg))
        })
        .child(label.into())
}

/// Compact monospace flag pill for CAN frame attributes (FD, BRS, ESI, RTR, ERR, OVF).
pub fn flag_pill(label: &'static str, bg: Hsla, fg: Hsla, border: Option<Hsla>) -> Div {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(SHAPES.xs)
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_semibold()
        .when_some(border, |el, b| el.border_1().border_color(b))
        .child(label)
}

/// Material Design 3 selectable choice chip with non-color-only checkmark indicator.
pub fn choice_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    disabled: bool,
    palette: &Md3Palette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border) = if selected {
        (
            palette.secondary_container,
            palette.on_secondary_container,
            palette.secondary,
        )
    } else {
        (
            palette.surface_container_lowest,
            palette.on_surface_variant,
            palette.outline_variant,
        )
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(SHAPES.sm)
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_sm()
        .when(selected, gpui_component::StyledExt::font_semibold)
        .when(!disabled, |el| {
            el.cursor_pointer().hover(|style| {
                if selected {
                    style.bg(palette.primary_container)
                } else {
                    style.bg(palette.surface_container_high)
                }
            })
        })
        .when(disabled, |el| el.opacity(0.45))
        .when(selected, |el| {
            el.child(Icon::new(IconName::Check).xsmall().text_color(fg))
        })
        .child(label.into())
}

/// MD3 tonal custom button styling (e.g. `secondaryContainer` / `onSecondaryContainer`).
pub fn tonal_button_variant(palette: &Md3Palette, cx: &gpui::App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(palette.secondary_container)
        .foreground(palette.on_secondary_container)
        .hover(palette.primary_container)
        .active(palette.surface_container_highest)
}

/// MD3 error-container tonal button styling for destructive-adjacent recovery actions.
pub fn warning_tonal_button_variant(palette: &Md3Palette, cx: &gpui::App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(palette.warning_container)
        .foreground(palette.on_warning_container)
        .hover(palette.tertiary_container)
        .active(palette.tertiary_container)
}

/// MD3 recording-active button styling.
pub fn recording_button_variant(palette: &Md3Palette, cx: &gpui::App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(palette.recording_container)
        .foreground(palette.on_recording_container)
        .hover(palette.error_container)
        .active(palette.error_container)
}

/// Create an M3 Filled Primary button.
pub fn filled_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .primary()
        .rounded(ButtonRounded::Size(SHAPES.sm))
        .label(label)
}

/// Create an M3 Outlined button.
pub fn outlined_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .outline()
        .rounded(ButtonRounded::Size(SHAPES.sm))
        .label(label)
}

/// Create an M3 Filled Tonal button.
pub fn tonal_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: &Md3Palette,
    cx: &gpui::App,
) -> Button {
    Button::new(id)
        .custom(tonal_button_variant(palette, cx))
        .rounded(ButtonRounded::Size(SHAPES.sm))
        .label(label)
}

/// Calm section heading without wrapping every group in a bordered card.
pub fn section_heading(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    palette: &Md3Palette,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(palette.on_surface)
                .child(title.into()),
        )
        .when_some(subtitle, |el, sub| {
            el.child(
                div()
                    .text_xs()
                    .text_color(palette.on_surface_variant)
                    .child(sub),
            )
        })
}

/// Non-blocking inline feedback banner (info, warning, error).
pub fn md3_banner(
    icon: IconName,
    message: impl Into<SharedString>,
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
    trailing: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(SHAPES.sm)
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .text_sm()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_1()
                .min_w_0()
                .child(Icon::new(icon).small().text_color(fg))
                .child(div().flex_1().min_w_0().child(message.into())),
        )
        .when_some(trailing, gpui::ParentElement::child)
}

/// Subtle 1px horizontal divider using `outline_variant`.
pub fn hairline_h(palette: &Md3Palette) -> Div {
    div().w_full().h(px(1.0)).bg(palette.outline_variant)
}

/// Subtle 1px vertical divider using `outline_variant`.
pub fn hairline_v(palette: &Md3Palette) -> Div {
    div().h_full().w(px(1.0)).bg(palette.outline_variant)
}
