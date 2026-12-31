//! Material Design 3 Left Navigation Rail (`surfaceContainerLow`).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _};

use crate::i18n::Lang;
use crate::model::{ActiveView, SessionState, ThemeMode};
use crate::theme::{Md3Palette, SHAPES, sync_gpui_theme};
use crate::ui::Desktop;

impl Desktop {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_nav_rail(
        &self,
        palette: &Md3Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let text = self.state.lang.text();
        let is_running = self
            .state
            .live
            .as_ref()
            .is_some_and(|live| live.state == SessionState::Running);
        let is_listen_only = self
            .state
            .live
            .as_ref()
            .is_some_and(crate::model::LiveState::is_listen_only);

        let nav_items = [
            (
                ActiveView::Setup,
                IconName::Settings2,
                text.nav_setup,
                false,
                false,
            ),
            (
                ActiveView::Live,
                IconName::SquareTerminal,
                text.nav_live,
                is_running,
                false,
            ),
            (
                ActiveView::PerId,
                IconName::LayoutDashboard,
                text.nav_per_id,
                false,
                false,
            ),
            (
                ActiveView::Transmit,
                IconName::ArrowUp,
                text.nav_transmit,
                false,
                is_listen_only,
            ),
        ];

        div()
            .w(px(86.0))
            .flex_shrink_0()
            .h_full()
            .bg(palette.surface_container_low)
            .border_r_1()
            .border_color(palette.outline_variant)
            .flex()
            .flex_col()
            .justify_between()
            .py(px(12.0))
            .px(px(6.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.0))
                    // Compact brand mark
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .mb(px(6.0))
                            .rounded(SHAPES.sm)
                            .bg(palette.primary_container)
                            .text_color(palette.on_primary_container)
                            .text_xs()
                            .font_bold()
                            .child("X-CAN"),
                    )
                    // Primary navigation destinations
                    .children(nav_items.into_iter().enumerate().map(
                        |(idx, (view, icon, label, show_live_dot, show_lock))| {
                            let active = self.state.active_view == view;
                            let pill_bg = if active {
                                palette.secondary_container
                            } else {
                                palette.surface_container_low
                            };
                            let icon_fg = if active {
                                palette.on_secondary_container
                            } else {
                                palette.on_surface_variant
                            };
                            let label_fg = if active {
                                palette.on_surface
                            } else {
                                palette.on_surface_variant
                            };

                            div()
                                .id(("nav-dest", idx))
                                .w_full()
                                .py(px(4.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(3.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |desktop, _, _, cx| {
                                    desktop.state.set_active_view(view);
                                    desktop.sync_cached_views();
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .relative()
                                        .w(px(56.0))
                                        .h(px(32.0))
                                        .rounded(SHAPES.full)
                                        .bg(pill_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(!active, |el| {
                                            el.hover(|s| s.bg(palette.surface_container_high))
                                        })
                                        .child(Icon::new(icon).small().text_color(icon_fg))
                                        .when(show_live_dot, |el| {
                                            el.child(
                                                div()
                                                    .absolute()
                                                    .top(px(5.0))
                                                    .right(px(8.0))
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded(SHAPES.full)
                                                    .bg(palette.primary),
                                            )
                                        })
                                        .when(show_lock, |el| {
                                            el.child(
                                                div().absolute().top(px(4.0)).right(px(6.0)).child(
                                                    Icon::new(IconName::Eye)
                                                        .xsmall()
                                                        .text_color(palette.on_warning_container),
                                                ),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(label_fg)
                                        .when(active, gpui_component::StyledExt::font_semibold)
                                        .child(label),
                                )
                        },
                    )),
            )
            // Bottom utility controls: Language & Theme live switches
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(palette.outline_variant)
                    .child(
                        div()
                            .id("nav-lang-toggle")
                            .w_full()
                            .py(px(6.0))
                            .px(px(4.0))
                            .rounded(SHAPES.sm)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .text_color(palette.on_surface_variant)
                            .hover(|s| {
                                s.bg(palette.surface_container_high)
                                    .text_color(palette.on_surface)
                            })
                            .on_click(cx.listener(|desktop, _, window, cx| {
                                desktop.state.lang = match desktop.state.lang {
                                    Lang::En => Lang::Zh,
                                    Lang::Zh => Lang::En,
                                };
                                desktop.sync_window_title(window);
                                desktop.sync_input_placeholders(window, cx);
                                cx.notify();
                            }))
                            .child(
                                Icon::new(IconName::Globe)
                                    .small()
                                    .text_color(palette.on_surface_variant),
                            )
                            .child(div().text_xs().child(text.lang_toggle_label)),
                    )
                    .child(
                        div()
                            .id("nav-theme-toggle")
                            .w_full()
                            .py(px(6.0))
                            .px(px(4.0))
                            .rounded(SHAPES.sm)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .text_color(palette.on_surface_variant)
                            .hover(|s| {
                                s.bg(palette.surface_container_high)
                                    .text_color(palette.on_surface)
                            })
                            .on_click(cx.listener(|desktop, _, window, cx| {
                                let next = match desktop.state.theme {
                                    ThemeMode::Light => ThemeMode::Dark,
                                    ThemeMode::Dark => ThemeMode::Light,
                                };
                                desktop.state.theme = next;
                                sync_gpui_theme(next, Some(window), cx);
                                cx.notify();
                            }))
                            .child(
                                Icon::new(match self.state.theme {
                                    ThemeMode::Light => IconName::Moon,
                                    ThemeMode::Dark => IconName::Sun,
                                })
                                .small()
                                .text_color(palette.on_surface_variant),
                            )
                            .child(div().text_xs().child(match self.state.theme {
                                ThemeMode::Light => text.dark,
                                ThemeMode::Dark => text.light,
                            })),
                    ),
            )
    }
}
