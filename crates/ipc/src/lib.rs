//! `maple-ipc` — line-delimited JSON pub/sub bus over a Unix socket.
//!
//! The supervisor runs [`BusServer`]; every module connects with [`Client`],
//! subscribes to topic prefixes and publishes state changes. One provider
//! (e.g. `provider-hyprland`) publishes `hyprland.*` events and every UI
//! module consumes them, so nobody shells out to `hyprctl` on its own.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub topic: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

impl Message {
    pub fn new(topic: impl Into<String>, payload: serde_json::Value) -> Self {
        Message { topic: topic.into(), payload }
    }

    pub fn to_line(&self) -> String {
        let mut s = serde_json::to_string(self).unwrap_or_default();
        s.push('\n');
        s
    }

    /// True when this topic carries STATE that a late subscriber needs.
    ///
    /// The bus retains the last message of every topic and replays it to a
    /// client that subscribes later, which is what lets a module that starts
    /// after the providers still know the current workspaces, volume, etc.
    ///
    /// Commands must NOT be retained: replaying a `settings.toggle` from ten
    /// minutes ago closed the settings panel the instant it opened, because
    /// the panel subscribes to `settings.` and the stale toggle arrived as its
    /// first event. Anything that asks for an ACTION is therefore excluded.
    pub fn is_retainable(&self) -> bool {
        const COMMAND_SUFFIXES: [&str; 4] = [".toggle", ".open", ".close", ".reload"];
        if COMMAND_SUFFIXES.iter().any(|s| self.topic.ends_with(s)) {
            return false;
        }
        // `*.event` / `*_event` topics are one-shot notifications (a window
        // opened, a workspace was created): replaying them would re-trigger
        // side effects.
        !(self.topic.ends_with(".event") || self.topic.ends_with("_event"))
    }
}

/// Default bus socket path: `$XDG_RUNTIME_DIR/maple-shell/bus.sock`.
pub fn default_socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("maple-shell/bus.sock")
}

/// Server side of the bus. Runs in its own thread inside the supervisor.
pub struct BusServer {
    path: PathBuf,
    clients: Arc<Mutex<HashMap<u64, ClientHandle>>>,
    next_id: Arc<Mutex<u64>>,
    running: Arc<AtomicBool>,
    /// Last message per topic. Replayed to clients when they subscribe, so a
    /// module that starts after a provider still receives the current state
    /// instead of waiting for the next change.
    retained: Arc<Mutex<HashMap<String, Message>>>,
}

struct ClientHandle {
    stream: UnixStream,
    subscriptions: Vec<String>,
}

impl BusServer {
    pub fn bind(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path)
            .with_context(|| format!("binding bus socket {}", path.display()))?;
        listener.set_nonblocking(false)?;

        let server = BusServer {
            path: path.to_path_buf(),
            clients: Arc::new(Mutex::new(HashMap::new())),
            next_id: Arc::new(Mutex::new(1)),
            running: Arc::new(AtomicBool::new(true)),
            retained: Arc::new(Mutex::new(HashMap::new())),
        };

        let clients = server.clients.clone();
        let next_id = server.next_id.clone();
        let running = server.running.clone();
        let retained = server.retained.clone();
        thread::Builder::new()
            .name("maple-bus".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if !running.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let id = {
                        let mut n = next_id.lock().unwrap();
                        let id = *n;
                        *n += 1;
                        id
                    };
                    let Ok(write_stream) = stream.try_clone() else { continue };
                    clients.lock().unwrap().insert(
                        id,
                        ClientHandle { stream: write_stream, subscriptions: Vec::new() },
                    );
                    let clients = clients.clone();
                    let retained = retained.clone();
                    thread::Builder::new()
                        .name(format!("maple-bus-conn-{id}"))
                        .spawn(move || {
                            let reader = BufReader::new(stream);
                            for line in reader.lines() {
                                let Ok(line) = line else { break };
                                if line.trim().is_empty() {
                                    continue;
                                }
                                let Ok(msg) = serde_json::from_str::<Message>(&line) else {
                                    continue;
                                };
                                if msg.topic == "$subscribe" {
                                    let topics: Vec<String> = msg
                                        .payload
                                        .as_array()
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(|v| v.as_str().map(String::from))
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    // Replay the retained state for the new
                                    // subscriptions before going live.
                                    let replay: Vec<Message> = {
                                        let store = retained.lock().unwrap();
                                        store
                                            .values()
                                            .filter(|m| {
                                                topics.iter().any(|p| m.topic.starts_with(p.as_str()))
                                            })
                                            .cloned()
                                            .collect()
                                    };
                                    {
                                        let mut guard = clients.lock().unwrap();
                                        if let Some(c) = guard.get_mut(&id) {
                                            for m in &replay {
                                                let _ = c.stream.write_all(m.to_line().as_bytes());
                                            }
                                            c.subscriptions = topics;
                                        }
                                    }
                                    continue;
                                }
                                if msg.is_retainable() {
                                    retained
                                        .lock()
                                        .unwrap()
                                        .insert(msg.topic.clone(), msg.clone());
                                }
                                broadcast(&clients, &msg);
                            }
                            clients.lock().unwrap().remove(&id);
                        })
                        .ok();
                }
            })
            .ok();

        Ok(server)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn shutdown(&self) {
        self.running.store(false, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.path);
    }
}

fn broadcast(clients: &Arc<Mutex<HashMap<u64, ClientHandle>>>, msg: &Message) {
    let line = msg.to_line();
    let mut guard = clients.lock().unwrap();
    let mut dead = Vec::new();
    for (id, client) in guard.iter_mut() {
        let matches = client
            .subscriptions
            .iter()
            .any(|prefix| msg.topic.starts_with(prefix.as_str()));
        if !matches {
            continue;
        }
        if client.stream.write_all(line.as_bytes()).is_err() {
            dead.push(*id);
        }
    }
    for id in dead {
        guard.remove(&id);
    }
}

/// Client side of the bus.
pub struct Client {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .with_context(|| format!("connecting to bus {}", path.display()))?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Client { stream, reader })
    }

    pub fn connect_default() -> Result<Self> {
        Self::connect(&default_socket_path())
    }

    /// Subscribe to one or more topic prefixes (e.g. `"hyprland."`, `"theme."`).
    pub fn subscribe(&mut self, topics: &[&str]) -> Result<()> {
        let msg = Message::new(
            "$subscribe",
            serde_json::json!(topics.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
        );
        self.stream.write_all(msg.to_line().as_bytes())?;
        self.stream.flush()?;
        Ok(())
    }

    pub fn publish(&mut self, msg: &Message) -> Result<()> {
        self.stream.write_all(msg.to_line().as_bytes())?;
        self.stream.flush()?;
        Ok(())
    }

    /// Blocking read of the next message.
    pub fn recv(&mut self) -> Result<Message> {
        let mut line = String::new();
        let n = self.reader.read_line(&mut line)?;
        if n == 0 {
            anyhow::bail!("bus closed");
        }
        Ok(serde_json::from_str(line.trim())?)
    }

    /// Non-blocking-ish read with a timeout, useful for UI loops.
    pub fn recv_timeout(&mut self, timeout: std::time::Duration) -> Result<Option<Message>> {
        self.stream.set_read_timeout(Some(timeout))?;
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => anyhow::bail!("bus closed"),
            Ok(_) => Ok(Some(serde_json::from_str(line.trim())?)),
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_not_retained() {
        // A stale `settings.toggle` replayed to a freshly opened panel closed
        // it immediately. State topics are still retained.
        assert!(!Message::new("settings.toggle", serde_json::json!({})).is_retainable());
        assert!(!Message::new("sidebar.open", serde_json::json!({})).is_retainable());
        assert!(!Message::new("hyprland.window_event", serde_json::json!({})).is_retainable());
        assert!(Message::new("hyprland.workspaces", serde_json::json!([])).is_retainable());
        assert!(Message::new("audio.state", serde_json::json!({})).is_retainable());
    }

    #[test]
    fn publish_and_receive() {
        let dir = std::env::temp_dir().join(format!("maple-ipc-test-{}", std::process::id()));
        let path = dir.join("bus.sock");
        let server = BusServer::bind(&path).unwrap();
        let mut sub = Client::connect(&path).unwrap();
        sub.subscribe(&["hyprland."]).unwrap();
        let mut pubc = Client::connect(&path).unwrap();
        pubc.publish(&Message::new("hyprland.workspaces", serde_json::json!({"active": 1})))
            .unwrap();
        let msg = sub.recv_timeout(std::time::Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!(msg.topic, "hyprland.workspaces");
        server.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
