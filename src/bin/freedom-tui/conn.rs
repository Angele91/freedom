//! Connection to the engine process for the terminal UI. Requests are
//! written without waiting; replies and events come back as messages on
//! the app's channel. A dead engine is started again on the next request.

use freedom::proto::{Envelope, Event, Reply, Request};
use ratatui::crossterm::event::Event as TermEvent;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;

pub enum Msg {
    Input(TermEvent),
    Tick,
    Reply(u64, Reply),
    Event(Event),
    /// The engine process with this id exited.
    EngineDied(u32),
}

pub struct Conn {
    stdin: ChildStdin,
    child: Child,
    /// Tells this engine from the ones it replaced.
    pub id: u32,
    next: u64,
    tx: Sender<Msg>,
}

impl Conn {
    pub fn spawn(tx: Sender<Msg>) -> std::io::Result<Self> {
        let exe = std::env::current_exe()?;
        let mut child = Command::new(exe).arg("--engine").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let stdin = child.stdin.take().expect("engine stdin");
        let stdout = child.stdout.take().expect("engine stdout");
        let out = tx.clone();
        let id = child.id();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let msg = if let Some(env) = serde_json::from_str::<Envelope<Event>>(&line).ok().filter(|e| e.id == 0) {
                    Msg::Event(env.body)
                } else if let Ok(env) = serde_json::from_str::<Envelope<Reply>>(&line) {
                    Msg::Reply(env.id, env.body)
                } else {
                    continue;
                };
                if out.send(msg).is_err() {
                    return;
                }
            }
            let _ = out.send(Msg::EngineDied(id));
        });
        Ok(Self { stdin, child, id, next: 1, tx })
    }

    /// Send a request and return its id; the reply arrives as `Msg::Reply`.
    pub fn call(&mut self, req: Request) -> u64 {
        let id = self.next;
        self.next += 1;
        let Ok(json) = serde_json::to_string(&Envelope { id, body: req }) else { return id };
        if writeln!(self.stdin, "{json}").and_then(|_| self.stdin.flush()).is_err() {
            // Broken pipe: start a fresh engine and try once more.
            if let Ok(fresh) = Conn::spawn(self.tx.clone()) {
                let _ = self.child.kill();
                let next = self.next;
                *self = fresh;
                self.next = next;
                let _ = writeln!(self.stdin, "{json}").and_then(|_| self.stdin.flush());
            }
        }
        id
    }

    /// Replace a dead engine with a fresh one.
    pub fn restart(&mut self) {
        if let Ok(fresh) = Conn::spawn(self.tx.clone()) {
            let _ = self.child.kill();
            let next = self.next;
            *self = fresh;
            self.next = next;
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}
