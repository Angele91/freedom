mod client;
#[cfg(target_os = "macos")]
mod launchd;
mod monitor;
mod theme;
#[cfg(target_os = "macos")]
mod tray;
mod ui;

use client::Client;
use futures::StreamExt;
use gpui::{App, AsyncApp, Bounds, Global, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

/// The engine connection, shared by the window and the space monitor.
pub struct Engine(pub Arc<Client>);
impl Global for Engine {}

fn load_fonts(cx: &App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-ExtraLight.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Light.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf")),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("could not load fonts: {e:#}");
    }
}

fn main_window(cx: &mut App) -> Option<gpui::WindowHandle<ui::FreedomApp>> {
    cx.windows().into_iter().find_map(|w| w.downcast::<ui::FreedomApp>())
}

/// Open the main window, or bring the existing one forward, and optionally
/// open `target` in it.
fn show_main(target: Option<PathBuf>, cx: &mut App) {
    if let Some(handle) = main_window(cx) {
        let _ = handle.update(cx, |app, window, cx| {
            window.activate_window();
            if let Some(t) = target {
                app.review(t, cx);
            }
        });
        cx.activate(true);
        return;
    }
    let engine = cx.global::<Engine>().0.clone();
    let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(600.))),
            titlebar: Some(TitlebarOptions { title: Some("Freedom".into()), ..Default::default() }),
            app_id: Some("dev.freedom.app".into()),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| {
                let mut app = ui::FreedomApp::new(window, cx, engine);
                if let Some(t) = target {
                    app.review(t, cx);
                }
                app
            })
        },
    )
    .detach_and_log_err(cx);
    cx.activate(true);
}

fn main() {
    // The same binary is the engine: `freedom --engine` serves requests on
    // stdin/stdout, so scanning and deleting never share a process with
    // the UI.
    if std::env::args().any(|a| a == "--engine") {
        freedom::engine::run();
        return;
    }
    env_logger::init();
    let (engine, mut incoming) = Client::start();
    let app = gpui_platform::application();
    // Clicking the dock icon with no window open brings the window back.
    app.on_reopen(|cx| show_main(None, cx));
    app.run(move |cx: &mut App| {
        load_fonts(cx);
        cx.set_global(Engine(engine));
        cx.set_app_identity("dev.freedom.app", "Freedom");
        cx.bind_keys([
            KeyBinding::new("escape", ui::Back, None),
            KeyBinding::new("backspace", ui::Back, None),
            KeyBinding::new("cmd-q", ui::Quit, None),
            KeyBinding::new("delete", ui::TrashSelected, None),
            KeyBinding::new("cmd-backspace", ui::TrashSelected, None),
            KeyBinding::new("shift-delete", ui::DeleteSelected, None),
            KeyBinding::new("cmd-alt-backspace", ui::DeleteSelected, None),
            KeyBinding::new("cmd-[", ui::NavBack, None),
            KeyBinding::new("cmd-]", ui::NavForward, None),
            KeyBinding::new("cmd-left", ui::NavBack, None),
            KeyBinding::new("cmd-right", ui::NavForward, None),
        ]);
        cx.on_action(|_: &ui::Quit, cx| cx.quit());
        // Closing the window keeps the app (and the low-space monitor)
        // running; cmd-q quits.
        cx.on_window_closed(|_, _| {}).detach();
        cx.on_system_notification_response(|response, cx| {
            if response.tag.as_ref() == monitor::TAG {
                show_main(freedom::artifacts::home_dir(), cx);
            }
        });
        // Engine events go to the window as they arrive.
        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(msg) = incoming.next().await {
                cx.update(|cx| {
                    if let Some(h) = main_window(cx) {
                        let _ = h.update(cx, |app, _, cx| app.on_incoming(msg, cx));
                    }
                });
            }
        })
        .detach();
        monitor::start(cx);
        #[cfg(target_os = "macos")]
        tray::start(cx);
        let arg = std::env::args_os().nth(1);
        #[cfg(target_os = "macos")]
        if arg.as_ref().is_some_and(|a| a == launchd::BACKGROUND) {
            return;
        }
        // `freedom <path>` opens that folder right away.
        show_main(arg.map(PathBuf::from), cx);
    });
}
