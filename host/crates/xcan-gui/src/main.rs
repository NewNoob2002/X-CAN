//! GPUI entry point for the X-CAN desktop analyzer.

use clap::Parser;
use xcan_gui::i18n::{Lang, LangArg};
use xcan_gui::model::GuiState;
use xcan_gui::theme::sync_gpui_theme;
use xcan_gui::ui::Desktop;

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

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let state = GuiState::new(Lang::resolve(cli.lang), cli.serial);
    let initial_theme = state.theme;
    let exit_code = std::rc::Rc::new(std::cell::Cell::new(std::process::ExitCode::SUCCESS));
    let run_exit_code = exit_code.clone();
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            sync_gpui_theme(initial_theme, None, cx);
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
