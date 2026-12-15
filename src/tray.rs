//! The menu bar icon (macOS): a click shows the window, another hides it.
//! A right click opens a menu to start the app at login.

use crate::launchd::Agent;
use gpui::{App, AsyncApp, Global};
use futures::StreamExt;
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Keeps the icon in the menu bar for the life of the app.
struct Tray(#[allow(dead_code)] TrayIcon);
impl Global for Tray {}

/// Pixels per side: 18 points on a Retina screen.
const SIDE: u32 = 36;

pub fn start(cx: &mut App) {
    let icon = Icon::from_rgba(logo(), SIDE, SIDE).expect("icon size");
    // A template image: macOS colors it for a light or dark menu bar.
    let mut builder = TrayIconBuilder::new().with_icon_templated(icon).with_tooltip("Freedom");
    if let Some(menu) = login_menu(cx) {
        builder = builder.with_menu(Box::new(menu)).with_menu_on_left_click(false);
    }
    let tray = match builder.build() {
        Ok(t) => t,
        Err(e) => return log::warn!("no menu bar icon: {e}"),
    };
    cx.set_global(Tray(tray));

    // The click arrives inside an AppKit callback; handle it on GPUI's turn.
    let (tx, mut clicks) = futures::channel::mpsc::unbounded();
    TrayIconEvent::set_event_handler(Some(move |ev| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            let _ = tx.unbounded_send(());
        }
    }));
    cx.spawn(async move |cx: &mut AsyncApp| {
        while clicks.next().await.is_some() {
            cx.update(toggle);
        }
    })
    .detach();
}

/// The right-click menu: one check that adds or removes the launchd agent.
fn login_menu(cx: &mut App) -> Option<Menu> {
    let agent = Agent::current()?;
    let item = CheckMenuItem::new("Start at login", true, agent.installed(), None);
    let menu = Menu::new();
    menu.append(&item).ok()?;
    let (tx, mut picks) = futures::channel::mpsc::unbounded();
    MenuEvent::set_event_handler(Some(Arc::new(move |_| {
        let _ = tx.unbounded_send(());
    })));
    cx.spawn(async move |_: &mut AsyncApp| {
        while picks.next().await.is_some() {
            if let Err(e) = agent.toggle() {
                log::warn!("could not change start at login: {e}");
            }
            // Show what is on disk, also when the change failed.
            item.set_checked(agent.installed());
        }
    })
    .detach();
    Some(menu)
}

fn toggle(cx: &mut App) {
    if cx.active_window().is_some() {
        cx.hide();
    } else {
        crate::show_main(None, cx);
    }
}

/// The app logo for small sizes: the rounded square with the treemap cut
/// out of it, and fewer stripes than `assets/icon.svg` so they stay sharp.
fn logo() -> Vec<u8> {
    // Blocks as left, top, right, bottom, and the stripe period (0: solid).
    const BLOCKS: [(u32, u32, u32, u32, u32); 5] =
        [(6, 6, 18, 30, 0), (20, 6, 30, 17, 2), (20, 19, 25, 30, 2), (27, 19, 30, 25, 0), (27, 27, 30, 30, 0)];
    const RADIUS: f32 = 8.0;
    let mut out = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let cut = BLOCKS.iter().any(|&(l, t, r, b, every)| {
                (l..r).contains(&x) && (t..b).contains(&y) && (every == 0 || (x - l) % every == 0)
            });
            // Distance to the rounded corner, for a smooth edge.
            let c = SIDE as f32 / 2.0;
            let d = |v: u32| ((v as f32 + 0.5 - c).abs() - (c - RADIUS)).max(0.0);
            let edge = (RADIUS + 0.5 - d(x).hypot(d(y))).clamp(0.0, 1.0);
            let alpha = if cut { 0.0 } else { edge };
            out.extend([0, 0, 0, (alpha * 255.0) as u8]);
        }
    }
    out
}
