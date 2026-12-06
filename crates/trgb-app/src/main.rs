mod instance;

use std::process::ExitCode;

use gpui::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};

use crate::instance::Launch;
use trgb_app::assets::{self, Assets};
use trgb_app::shell::Shell;
use trgb_app::theme::{self, ThemeChoice};

fn main() -> ExitCode {
    let (primary, requests) = match instance::claim() {
        Ok(Launch::Forwarded) => return ExitCode::SUCCESS,
        Ok(Launch::Editor(primary, listener)) => {
            match async_net::unix::UnixListener::try_from(listener) {
                Ok(listener) => (Some(primary), Some(listener)),
                Err(error) => {
                    eprintln!("trgb: window activation listener unavailable: {error}");
                    return ExitCode::FAILURE;
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("trgb: running without single-instance activation: {error}");
            (None, None)
        }
        Err(error) => {
            eprintln!("trgb: {error}");
            return ExitCode::FAILURE;
        }
    };

    let _primary = primary;
    gpui_platform::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(error) = assets::load_fonts(cx) {
                eprintln!("trgb: could not load the bundled Plex fonts: {error}");
            }
            cx.bind_keys(mkit::text_field::default_key_bindings());
            cx.bind_keys(mkit::segmented_control::default_key_bindings());
            cx.bind_keys(mkit::button::default_key_bindings());
            cx.bind_keys(mkit::slider::default_key_bindings());
            cx.bind_keys(mkit::switch::default_key_bindings());
            cx.bind_keys(mkit::checkbox::default_key_bindings());
            cx.bind_keys(mkit::scrubbable_number_field::default_key_bindings());
            let choice = ThemeChoice::from_env();
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1240.0), px(780.0)),
                    cx,
                ))),
                window_min_size: Some(size(px(960.0), px(640.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("trgb".into()),
                    ..Default::default()
                }),
                app_id: Some("trgb".into()),
                ..Default::default()
            };
            let window = match cx.open_window(options, |window, cx| {
                theme::apply(choice, window.appearance(), cx);
                if choice == ThemeChoice::System {
                    window
                        .observe_window_appearance(move |window, cx| {
                            theme::apply(choice, window.appearance(), cx);
                        })
                        .detach();
                }
                cx.new(|cx| Shell::new(window, cx))
            }) {
                Ok(window) => window,
                Err(error) => {
                    eprintln!("trgb: could not open the editor: {error}");
                    cx.quit();
                    return;
                }
            };

            if let Some(requests) = requests {
                cx.spawn(async move |cx| {
                    while let Ok((_, _)) = requests.accept().await {
                        if window
                            .update(cx, |_, window, _| window.activate_window())
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
            cx.activate(true);
        });
    ExitCode::SUCCESS
}
