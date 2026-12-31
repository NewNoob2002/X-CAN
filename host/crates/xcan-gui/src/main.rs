//! GPUI entry point for the X-CAN desktop analyzer.

use clap::Parser;
use gpui::{
    App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions,
    div,
};
use gpui_component::button::Button;
use gpui_component::{ActiveTheme, Disableable, Root, Selectable, Theme};
use xcan_gui::bridge::SessionBridge;
use xcan_gui::i18n::{Lang, LangArg};
use xcan_gui::model::{GuiState, InputError, REFRESH_INTERVAL, ScanStatus, ThemeMode};

#[derive(Parser)]
#[command(version, about = "X-CAN desktop CAN/CAN FD analyzer")]
struct Cli {
    /// Display language. Auto uses the system locale.
    #[arg(long, value_enum, default_value_t)]
    lang: LangArg,
    /// Select the matching USB adapter after scanning.
    #[arg(long)]
    serial: Option<String>,
}

struct Desktop {
    state: GuiState,
    bridge: SessionBridge,
    quitting: bool,
}

impl Desktop {
    fn open_window(
        state: GuiState,
        cx: &mut App,
    ) -> gpui::Task<gpui::Result<gpui::WindowHandle<Root>>> {
        cx.open_window(WindowOptions::default(), |window, cx| {
            window.set_window_title(state.lang.text().title);
            let desktop = cx.new(|_| Self {
                state,
                bridge: SessionBridge::default(),
                quitting: false,
            });
            let view = desktop.downgrade();
            window.on_window_should_close(cx, move |_, cx| {
                view.update(cx, |desktop, cx| {
                    desktop.quitting = true;
                    desktop.bridge.request_close(&mut desktop.state);
                    cx.notify();
                    false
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

    fn preferences(&self, cx: &Context<Self>) -> impl IntoElement {
        let text = self.state.lang.text();
        div()
            .flex()
            .gap_2()
            .child(
                Button::new("language")
                    .label(match self.state.lang {
                        Lang::En => text.chinese,
                        Lang::Zh => text.english,
                    })
                    .on_click(cx.listener(|desktop, _, window, cx| {
                        desktop.state.lang = match desktop.state.lang {
                            Lang::En => Lang::Zh,
                            Lang::Zh => Lang::En,
                        };
                        window.set_window_title(desktop.state.lang.text().title);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("theme")
                    .label(match self.state.theme {
                        ThemeMode::Light => text.dark,
                        ThemeMode::Dark => text.light,
                    })
                    .on_click(cx.listener(|desktop, _, window, cx| {
                        let (mode, gpui_mode) = match desktop.state.theme {
                            ThemeMode::Light => (ThemeMode::Dark, gpui_component::ThemeMode::Dark),
                            ThemeMode::Dark => (ThemeMode::Light, gpui_component::ThemeMode::Light),
                        };
                        desktop.state.theme = mode;
                        Theme::change(gpui_mode, Some(window), cx);
                        cx.notify();
                    })),
            )
    }
}

impl Render for Desktop {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.state.lang.text();
        let theme = cx.theme();
        let sources = self
            .state
            .setup
            .sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let source = source.clone();
                let selected = self.state.setup.selected.as_ref() == Some(&source);
                Button::new(("source", index))
                    .label(source.to_string())
                    .selected(selected)
                    .on_click(cx.listener(move |desktop, _, _, cx| {
                        desktop.state.setup.selected = Some(source.clone());
                        cx.notify();
                    }))
            });
        let scan_status = &self.state.setup.scan;
        let status = match scan_status {
            ScanStatus::Error(error) => format!("{} · {error}", text.scan_failed),
            ScanStatus::Ready if self.state.setup.sources.is_empty() => text.no_sources.into(),
            status => text.scan_status(status).into(),
        };
        let mut content = div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(div().text_2xl().child(text.title))
            .child(self.preferences(cx))
            .child(div().child(text.setup))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("scan")
                            .label(text.scan)
                            .disabled(matches!(scan_status, ScanStatus::Scanning) || self.quitting)
                            .on_click(cx.listener(|desktop, _, _, cx| {
                                desktop.state.last_error =
                                    desktop.bridge.scan_sources(&mut desktop.state).err();
                                cx.notify();
                            })),
                    )
                    .child(status),
            )
            .child(div().flex().flex_wrap().gap_2().children(sources))
            .child(div().child(if self.bridge.has_session() {
                Button::new("close")
                    .label(text.close)
                    .disabled(
                        self.quitting || self.state.live.as_ref().is_some_and(|live| live.closing),
                    )
                    .on_click(cx.listener(|desktop, _, _, cx| {
                        desktop.bridge.request_close(&mut desktop.state);
                        cx.notify();
                    }))
            } else {
                Button::new("open")
                    .label(text.open)
                    .disabled(self.quitting || self.state.setup.selected.is_none())
                    .on_click(cx.listener(|desktop, _, _, cx| {
                        desktop.state.last_error = desktop.bridge.open(&mut desktop.state).err();
                        cx.notify();
                    }))
            }));
        if let Some(live) = &self.state.live {
            let status = if live.closing {
                text.closing
            } else {
                text.session_state(live.state)
            };
            content = content.child(div().child(format!("{} · {status}", live.source)));
            if let Some(notice) = live.socketcan_tx_notice(self.state.lang) {
                content = content.child(div().child(notice));
            }
            if let Some(event) = &live.last_event {
                content = content.child(div().child(event.error.to_string()));
            }
        }
        if let Some(error) = &self.state.last_error {
            let label = text.input_error(error);
            let message = match error {
                InputError::Core(detail) => format!("{label} · {detail}"),
                _ => label.into(),
            };
            content = content.child(div().child(message));
        }
        if self.state.shutdown_timed_out {
            content = content.child(div().child(text.shutdown_timeout));
        }
        content
    }
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let state = GuiState::new(Lang::resolve(cli.lang), cli.serial);
    let exit_code = std::rc::Rc::new(std::cell::Cell::new(std::process::ExitCode::SUCCESS));
    let run_exit_code = exit_code.clone();
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            Theme::change(gpui_component::ThemeMode::Light, None, cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let open = Desktop::open_window(state, cx);
            cx.spawn(async move |cx| {
                let result = open.await;
                cx.update(|cx| match result {
                    Ok(_) => cx.activate(true),
                    Err(error) => {
                        eprintln!("xcan-gui: {error:#}");
                        run_exit_code.set(std::process::ExitCode::FAILURE);
                        cx.quit();
                    }
                });
            })
            .detach();
        });
    exit_code.get()
}
