//! Root GPUI Desktop shell coordinating Material Design 3 views,
//! virtualized list caches, text inputs, file picker, and bounded shutdown.

pub mod live;
pub mod nav;
pub mod per_id;
pub mod recording;
pub mod setup;
pub mod state;
pub mod topbar;
pub mod tx_view;
pub mod widgets;

use std::path::PathBuf;

use gpui::{
    App, AppContext, Bounds, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, ScrollStrategy, Styled, Subscription, UniformListScrollHandle, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use gpui_component::Root;
use gpui_component::input::{InputEvent, InputState};

use crate::bridge::SessionBridge;
use crate::model::{ActiveView, GuiState, REFRESH_INTERVAL};
use crate::theme::{Md3Palette, sync_gpui_theme};
use crate::ui::state::UiFormState;

pub const DEFAULT_WINDOW_WIDTH: f32 = 1280.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 800.0;
pub const MIN_WINDOW_WIDTH: f32 = 920.0;
pub const MIN_WINDOW_HEIGHT: f32 = 620.0;

pub struct Desktop {
    pub(crate) state: GuiState,
    pub(crate) bridge: SessionBridge,
    pub(crate) forms: UiFormState,
    pub(crate) quitting: bool,

    // Persistent InputState entities
    pub(crate) filter_id_input: Entity<InputState>,
    pub(crate) filter_mask_input: Entity<InputState>,
    pub(crate) tx_id_input: Entity<InputState>,
    pub(crate) tx_dlc_input: Entity<InputState>,
    pub(crate) tx_payload_input: Entity<InputState>,
    pub(crate) per_id_input: Entity<InputState>,
    pub(crate) per_dlc_input: Entity<InputState>,
    pub(crate) per_payload_input: Entity<InputState>,
    pub(crate) per_period_input: Entity<InputState>,
    pub(crate) per_count_input: Entity<InputState>,
    pub(crate) recording_path_input: Entity<InputState>,

    // Virtualized list scroll handles & O(1) index caches
    pub(crate) live_scroll: UniformListScrollHandle,
    pub(crate) per_id_scroll: UniformListScrollHandle,
    pub(crate) cached_live_indices: Vec<usize>,
    pub(crate) cached_per_id_indices: Vec<usize>,
    cached_display: Option<(ActiveView, u64)>,

    _subscriptions: Vec<Subscription>,
}

impl Desktop {
    /// Open the main X-CAN Analyzer window centered at 1280×800 with 920×620 min bounds,
    /// initial MD3 theme sync, automatic source scan, 33ms poll loop, and bounded close.
    pub fn open_window(
        state: GuiState,
        cx: &mut App,
    ) -> gpui::Task<gpui::Result<gpui::WindowHandle<Root>>> {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
                cx,
            ))),
            window_min_size: Some(size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT))),
            ..WindowOptions::default()
        };

        cx.open_window(options, |window, cx| {
            sync_gpui_theme(state.theme, Some(window), cx);
            let desktop = cx.new(|cx| Self::new(state, window, cx));

            let view = desktop.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                view.update(cx, |desktop, cx| {
                    desktop.quitting = true;
                    desktop.bridge.request_close(&mut desktop.state);
                    cx.notify();
                    !desktop.bridge.has_session()
                })
                .unwrap_or(true)
            });

            let view = desktop.downgrade();
            window
                .spawn(cx, async move |cx| {
                    loop {
                        cx.background_executor().timer(REFRESH_INTERVAL).await;
                        let tick = cx.update(|window, cx| {
                            view.update(cx, |desktop, cx| {
                                if desktop.bridge.poll(&mut desktop.state) {
                                    desktop.sync_cached_views();
                                    desktop.sync_window_title(window);
                                    cx.notify();
                                }
                                let done = desktop.quitting && !desktop.bridge.has_session();
                                if done {
                                    window.remove_window();
                                }
                                done
                            })
                        });
                        if !matches!(tick, Ok(Ok(false))) {
                            break;
                        }
                    }
                })
                .detach();

            cx.new(|cx| Root::new(desktop, window, cx))
        })
    }

    #[allow(clippy::too_many_lines)]
    fn new(mut state: GuiState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = state.lang.text();
        let forms = UiFormState::default();

        let filter_id_input = cx.new(|cx| InputState::new(window, cx).placeholder(text.id_hex));
        let filter_mask_input = cx.new(|cx| InputState::new(window, cx).placeholder(text.mask_hex));

        let tx_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.id_hex)
                .default_value(forms.single_tx.id.clone())
        });
        let tx_dlc_input = cx.new(|cx| InputState::new(window, cx).placeholder(text.dlc_optional));
        let tx_payload_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.payload_placeholder)
                .default_value(forms.single_tx.payload.clone())
        });

        let per_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.id_hex)
                .default_value(forms.periodic.id.clone())
        });
        let per_dlc_input = cx.new(|cx| InputState::new(window, cx).placeholder(text.dlc_optional));
        let per_payload_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.payload_placeholder)
                .default_value(forms.periodic.payload.clone())
        });
        let per_period_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.period_ms)
                .default_value(forms.periodic.period_ms.clone())
        });
        let per_count_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(text.count_optional));
        let recording_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(text.recording_path)
                .default_value("capture.csv")
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &filter_id_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.filter.id = input.read(cx).value().to_string();
                    desktop.forms.filter.error = None;
                    cx.notify();
                } else if matches!(event, InputEvent::PressEnter { .. }) {
                    desktop.apply_filter_from_forms();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &filter_mask_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.filter.mask = input.read(cx).value().to_string();
                    desktop.forms.filter.error = None;
                    cx.notify();
                } else if matches!(event, InputEvent::PressEnter { .. }) {
                    desktop.apply_filter_from_forms();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &tx_id_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.single_tx.id = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &tx_dlc_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.single_tx.dlc = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &tx_payload_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.single_tx.payload = input.read(cx).value().to_string();
                    cx.notify();
                } else if matches!(event, InputEvent::PressEnter { .. }) {
                    desktop.submit_single_tx();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &per_id_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.periodic.id = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &per_dlc_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.periodic.dlc = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &per_payload_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.periodic.payload = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &per_period_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.periodic.period_ms = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &per_count_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    desktop.forms.periodic.count = input.read(cx).value().to_string();
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &recording_path_input,
            window,
            |desktop, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if let Some(live) = &mut desktop.state.live {
                        live.recording.path = PathBuf::from(value.trim());
                        live.recording.cancel_overwrite();
                    }
                    cx.notify();
                }
            },
        ));

        let mut bridge = SessionBridge::default();
        // Automatically scan adapters on startup so connected hardware appears immediately.
        state.last_error = bridge.scan_sources(&mut state).err();

        let desktop = Self {
            state,
            bridge,
            forms,
            quitting: false,
            filter_id_input,
            filter_mask_input,
            tx_id_input,
            tx_dlc_input,
            tx_payload_input,
            per_id_input,
            per_dlc_input,
            per_payload_input,
            per_period_input,
            per_count_input,
            recording_path_input,
            live_scroll: UniformListScrollHandle::new(),
            per_id_scroll: UniformListScrollHandle::new(),
            cached_live_indices: Vec::new(),
            cached_per_id_indices: Vec::new(),
            cached_display: None,
            _subscriptions: subscriptions,
        };
        desktop.sync_window_title(window);
        desktop
    }

    pub(crate) fn sync_window_title(&self, window: &mut Window) {
        let base = self.state.lang.text().title;
        let title = match &self.state.live {
            Some(live) if self.bridge.has_session() => format!("{base} — {}", live.source),
            _ => base.to_owned(),
        };
        window.set_window_title(&title);
    }

    pub(crate) fn sync_input_placeholders(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.state.lang.text();
        self.filter_id_input
            .update(cx, |s, cx| s.set_placeholder(text.id_hex, window, cx));
        self.filter_mask_input
            .update(cx, |s, cx| s.set_placeholder(text.mask_hex, window, cx));
        self.tx_id_input
            .update(cx, |s, cx| s.set_placeholder(text.id_hex, window, cx));
        self.tx_dlc_input
            .update(cx, |s, cx| s.set_placeholder(text.dlc_optional, window, cx));
        self.tx_payload_input.update(cx, |s, cx| {
            s.set_placeholder(text.payload_placeholder, window, cx);
        });
        self.per_id_input
            .update(cx, |s, cx| s.set_placeholder(text.id_hex, window, cx));
        self.per_dlc_input
            .update(cx, |s, cx| s.set_placeholder(text.dlc_optional, window, cx));
        self.per_payload_input.update(cx, |s, cx| {
            s.set_placeholder(text.payload_placeholder, window, cx);
        });
        self.per_period_input
            .update(cx, |s, cx| s.set_placeholder(text.period_ms, window, cx));
        self.per_count_input.update(cx, |s, cx| {
            s.set_placeholder(text.count_optional, window, cx);
        });
        self.recording_path_input.update(cx, |s, cx| {
            s.set_placeholder(text.recording_path, window, cx);
        });
    }

    pub(crate) fn open_selected_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.bridge.open(&mut self.state) {
            Ok(()) => {
                self.state.last_error = None;
                self.forms.filter.reset();
                self.filter_id_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.filter_mask_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                if let Some(live) = &self.state.live {
                    let rec_path = live.recording.path.to_string_lossy().into_owned();
                    self.recording_path_input
                        .update(cx, |s, cx| s.set_value(rec_path, window, cx));
                }
                self.forms.periodic.cancel_edit();
                self.forms.recording_dialog_open = false;
                self.forms.confirm_restart_open = false;
                self.state.set_active_view(ActiveView::Live);
                self.cached_display = None;
                self.sync_cached_views();
                self.sync_window_title(window);
            }
            Err(err) => {
                self.state.last_error = Some(err);
            }
        }
    }

    pub(crate) fn trigger_restart_bus(&mut self) {
        let Some(live) = &mut self.state.live else {
            return;
        };
        if live.has_active_periodic_jobs() {
            self.forms.confirm_restart_open = true;
        } else {
            self.state.last_error = self.bridge.restart(live).err();
        }
    }

    pub(crate) fn sync_cached_views(&mut self) {
        let Some(live) = &self.state.live else {
            return;
        };
        let view = self.state.active_view;
        let display = &live.display;
        let cache_key = (view, display.revision());
        if self.cached_display == Some(cache_key) {
            return;
        }
        self.cached_display = Some(cache_key);
        match view {
            ActiveView::Live => {
                self.cached_live_indices = display.visible_live_indices();
                if display.follow_tail && !display.is_paused() {
                    self.scroll_live_to_tail();
                }
            }
            ActiveView::PerId => self.cached_per_id_indices = display.visible_per_id_indices(),
            ActiveView::Setup | ActiveView::Transmit => {}
        }
    }

    pub(crate) fn scroll_live_to_tail(&self) {
        if let Some(last) = self.cached_live_indices.len().checked_sub(1) {
            self.live_scroll
                .scroll_to_item(last, ScrollStrategy::Bottom);
        }
    }

    pub(crate) fn apply_filter_from_forms(&mut self) {
        let text = self.state.lang.text();
        let Some(live) = &mut self.state.live else {
            return;
        };
        match self.forms.apply_filter(live) {
            Ok(()) => self.sync_cached_views(),
            Err(err) => {
                self.forms.filter.error = Some(text.input_error(&err).to_owned());
            }
        }
    }

    pub(crate) fn reset_filter_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(live) = &mut self.state.live {
            self.forms.reset_filter(live);
        } else {
            self.forms.filter.reset();
        }
        self.filter_id_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.filter_mask_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.sync_cached_views();
    }

    pub(crate) fn submit_single_tx(&mut self) {
        let Some(live) = &mut self.state.live else {
            return;
        };
        match self.forms.single_tx.to_draft() {
            Ok(draft) => {
                live.tx.single_draft = draft;
                self.state.last_error = self.bridge.send(live).err();
            }
            Err(err) => {
                self.state.last_error = Some(err);
            }
        }
    }

    pub(crate) fn submit_periodic_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(live) = &mut self.state.live else {
            return;
        };
        let draft = match self.forms.periodic.build() {
            Ok(draft) => draft,
            Err(err) => {
                self.state.last_error = Some(err);
                return;
            }
        };
        if let Some(slot) = self.forms.periodic.editing {
            match self.bridge.edit_job(live, slot, draft) {
                Ok(()) => {
                    self.state.last_error = None;
                    self.forms.periodic.cancel_edit();
                    self.sync_periodic_inputs_from_form(window, cx);
                }
                Err(err) => self.state.last_error = Some(err),
            }
        } else {
            match live.tx.add_job(draft) {
                Ok(_) => self.state.last_error = None,
                Err(err) => self.state.last_error = Some(err),
            }
        }
    }

    pub(crate) fn sync_periodic_inputs_from_form(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = &self.forms.periodic;
        let id = form.id.clone();
        let dlc = form.dlc.clone();
        let payload = form.payload.clone();
        let period = form.period_ms.clone();
        let count = form.count.clone();
        self.per_id_input
            .update(cx, |s, cx| s.set_value(id, window, cx));
        self.per_dlc_input
            .update(cx, |s, cx| s.set_value(dlc, window, cx));
        self.per_payload_input
            .update(cx, |s, cx| s.set_value(payload, window, cx));
        self.per_period_input
            .update(cx, |s, cx| s.set_value(period, window, cx));
        self.per_count_input
            .update(cx, |s, cx| s.set_value(count, window, cx));
    }

    pub(crate) fn open_recording_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(live) = &self.state.live {
            let path = live.recording.path.to_string_lossy().into_owned();
            self.recording_path_input
                .update(cx, |s, cx| s.set_value(path, window, cx));
            self.forms.file_picker_error = false;
            self.forms.recording_dialog_open = true;
        }
    }

    pub(crate) fn start_recording_from_input(&mut self, cx: &Context<Self>) {
        let raw_path = self.recording_path_input.read(cx).value().to_string();
        if let Some(live) = &mut self.state.live {
            live.recording.path = PathBuf::from(raw_path.trim());
            self.state.last_error = self.bridge.start_recording(live).err();
        }
    }

    pub(crate) fn browse_recording_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = PathBuf::from(self.recording_path_input.read(cx).value().trim());
        let dir = current
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = current
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned);

        let receiver = cx.prompt_for_new_path(&dir, suggested.as_deref());
        let view = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let result = receiver.await;
                let _ = cx.update(|window, cx| {
                    let _ = view.update(cx, |desktop, cx| {
                        match result {
                            Ok(Ok(Some(path))) => {
                                desktop.forms.file_picker_error = false;
                                let display = path.to_string_lossy().into_owned();
                                if let Some(live) = &mut desktop.state.live {
                                    live.recording.path = path;
                                    live.recording.cancel_overwrite();
                                }
                                desktop
                                    .recording_path_input
                                    .update(cx, |input, cx| input.set_value(display, window, cx));
                            }
                            Ok(Ok(None)) => {}
                            Ok(Err(_)) | Err(_) => {
                                desktop.forms.file_picker_error = true;
                            }
                        }
                        cx.notify();
                    });
                });
            })
            .detach();
    }

    fn handle_escape(&mut self) -> bool {
        if let Some(live) = &mut self.state.live {
            if matches!(
                live.recording.status,
                crate::model::RecordingStatus::ConfirmOverwrite(_)
            ) {
                live.recording.cancel_overwrite();
                return true;
            }
            if live.tx.start_confirmation().is_some() {
                live.tx.cancel_start();
                return true;
            }
        }
        if self.forms.confirm_restart_open {
            self.forms.confirm_restart_open = false;
            return true;
        }
        if self.forms.recording_dialog_open {
            self.forms.recording_dialog_open = false;
            return true;
        }
        false
    }
}

impl Render for Desktop {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_cached_views();
        let palette = Md3Palette::for_mode(self.state.theme);

        let active_content = match self.state.active_view {
            ActiveView::Setup => self.render_setup_view(&palette, cx).into_any_element(),
            ActiveView::Live => self.render_live_view(&palette, cx).into_any_element(),
            ActiveView::PerId => self.render_per_id_view(&palette, cx).into_any_element(),
            ActiveView::Transmit => self.render_transmit_view(&palette, cx).into_any_element(),
        };

        let modal = self.render_modal_layer(&palette, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .bg(palette.surface)
            .text_color(palette.on_surface)
            .on_key_down(cx.listener(|desktop, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && desktop.handle_escape() {
                    cx.notify();
                }
            }))
            .child(self.render_nav_rail(&palette, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_top_bar(&palette, cx))
                    .child(self.render_feedback_banners(&palette, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .child(active_content),
                    ),
            )
            .children(modal)
    }
}
