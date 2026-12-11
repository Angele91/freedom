//! The UI side of the engine connection. The engine runs as a child process
//! (`freedom --engine`); calls return futures, events arrive on a channel,
//! and nothing here ever blocks the UI thread. If the engine dies it is
//! started again on the next call and an `EngineRestarted` notice is sent.

use freedom::proto::{Envelope, Event, Reply, Request};
use futures::channel::{mpsc, oneshot};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub enum Incoming {
    Event(Event),
    /// The engine process stopped; a new one is running.
    EngineRestarted,
}

struct Conn {
    stdin: ChildStdin,
    child: Child,
}

pub struct Client {
    conn: Mutex<Option<Conn>>,
    next: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>,
    events: mpsc::UnboundedSender<Incoming>,
}

impl Client {
    pub fn start() -> (Arc<Self>, mpsc::UnboundedReceiver<Incoming>) {
        let (tx, rx) = mpsc::unbounded();
        let c = Arc::new(Self { conn: Mutex::new(None), next: AtomicU64::new(1), pending: Default::default(), events: tx });
        c.ensure();
        (c, rx)
    }

    /// Start the engine if it is not running.
    fn ensure(self: &Arc<Self>) {
        let mut conn = self.conn.lock();
        if let Some(c) = conn.as_mut() {
            if matches!(c.child.try_wait(), Ok(None)) {
                return;
            }
            let _ = self.events.unbounded_send(Incoming::EngineRestarted);
        }
        let exe = std::env::current_exe().expect("current exe");
        let Ok(mut child) = Command::new(exe).arg("--engine").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()
        else {
            *conn = None;
            return;
        };
        let stdin = child.stdin.take().expect("engine stdin");
        let stdout = child.stdout.take().expect("engine stdout");
        let (pending, events) = (self.pending.clone(), self.events.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(env) = serde_json::from_str::<Envelope<Event>>(&line).ok().filter(|e| e.id == 0) {
                    let _ = events.unbounded_send(Incoming::Event(env.body));
                } else if let Ok(env) = serde_json::from_str::<Envelope<Reply>>(&line) {
                    if let Some(tx) = pending.lock().remove(&env.id) {
                        let _ = tx.send(env.body);
                    }
                }
            }
            // Engine gone: fail every call still waiting.
            pending.lock().clear();
        });
        *conn = Some(Conn { stdin, child });
    }

    /// Send a request; the reply arrives on the returned future.
    pub fn call(self: &Arc<Self>, req: Request) -> oneshot::Receiver<Reply> {
        let (tx, rx) = oneshot::channel();
        let id = self.next.fetch_add(1, Relaxed);
        self.pending.lock().insert(id, tx);
        let Ok(json) = serde_json::to_string(&Envelope { id, body: req }) else { return rx };
        for _ in 0..2 {
            self.ensure();
            let mut conn = self.conn.lock();
            if let Some(c) = conn.as_mut() {
                if writeln!(c.stdin, "{json}").and_then(|_| c.stdin.flush()).is_ok() {
                    return rx;
                }
                // Broken pipe: drop the connection and retry once.
                let _ = c.child.kill();
            }
        }
        self.pending.lock().remove(&id);
        rx
    }

    /// Fire and forget.
    pub fn send(self: &Arc<Self>, req: Request) {
        drop(self.call(req));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(c) = self.conn.lock().as_mut() {
            let _ = c.child.kill();
        }
    }
}
