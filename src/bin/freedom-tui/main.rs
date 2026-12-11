//! Freedom in the terminal: the same layout as the window (disks on the
//! left, the treemap in the middle, the nested list on the right), drawn
//! with ratatui and driven by the same engine process.
//!
//! Usage: `freedom-tui [path]`

mod app;
mod conn;
mod draw;

use app::App;
use conn::{Conn, Msg};
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture};
use ratatui::crossterm::execute;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// Spinner frames advance on this tick; input is polled at the same rate.
const TICK: Duration = Duration::from_millis(100);

fn main() -> std::io::Result<()> {
    // The same binary serves as the engine when asked.
    if std::env::args().any(|a| a == "--engine") {
        freedom::engine::run();
        return Ok(());
    }
    let target = std::env::args_os().nth(1).map(PathBuf::from);

    let (tx, rx) = mpsc::channel::<Msg>();
    let conn = Conn::spawn(tx.clone())?;

    // Terminal input and the animation tick arrive on the same channel as
    // engine replies, so the loop below only ever waits in one place.
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            loop {
                let msg = match event::poll(TICK) {
                    Ok(true) => match event::read() {
                        Ok(ev) => Msg::Input(ev),
                        Err(_) => break,
                    },
                    Ok(false) => Msg::Tick,
                    Err(_) => break,
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
        });
    }

    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let mut app = App::new(conn, tx);
    if let Some(t) = target {
        app.open_target(t, false);
    }
    let result = (|| -> std::io::Result<()> {
        terminal.draw(|f| app.draw(f))?;
        while let Ok(msg) = rx.recv() {
            app.handle(msg);
            // Apply everything already queued before drawing again.
            while let Ok(more) = rx.try_recv() {
                app.handle(more);
            }
            if app.quit {
                break;
            }
            terminal.draw(|f| app.draw(f))?;
        }
        Ok(())
    })();
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}
