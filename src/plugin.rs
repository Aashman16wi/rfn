//! Plugins: programs that are told what happens and can answer with an action.
//!
//! A plugin is a normal program. rfn writes one JSON object per line to its
//! standard input and reads one JSON object per line from its standard
//! output. The program can be written in any language; it does not have to
//! know anything about Rust or about the screen.
//!
//! The protocol is small on purpose:
//!
//! * rfn sends events: `startup`, `folder-change`, `select`, `open`, `key`
//!   and `quit`.
//! * the plugin answers with actions: `notify`, `cd`, `refresh`, `select`,
//!   `run` and `bind`.
//!
//! Every event and every action carries the version of the protocol in
//! `api`, so a plugin can tell when rfn speaks a language it does not know.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::config::PluginConfig;

/// The version of the plugin protocol.
pub const API: u32 = 1;

/// The events a plugin can ask for in its config.
pub const EVENTS: [&str; 6] = ["startup", "folder-change", "select", "open", "key", "quit"];

/// How long a plugin has to close itself after the quit event.
const GOODBYE_TIME: Duration = Duration::from_millis(300);

/// How long a write to a plugin may take. A program that never reads its
/// input must not hold rfn when it is closed.
const WRITE_TIME: Duration = Duration::from_secs(1);

/// One answer from a plugin.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Put a line at the bottom of the window.
    Notify { text: String },
    /// Go to a folder. A path that does not start with `/` is read from the
    /// folder that is open.
    Cd { path: PathBuf },
    /// Read the folder that is open again.
    Refresh,
    /// Put the cursor on this file of the folder that is open.
    Select { name: String },
    /// Run a program in this terminal and wait until it is closed.
    Run {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Send this key to the plugin when it is pressed in the normal mode.
    Bind { key: String },
}

/// What a plugin sent, for the app.
#[derive(Debug)]
pub enum Message {
    Action {
        index: usize,
        action: Action,
    },
    /// The plugin said something rfn cannot read, or did not start.
    Problem {
        plugin: String,
        text: String,
    },
    /// The program is not running any more.
    Exited {
        plugin: String,
        code: Option<i32>,
    },
}

struct Handle {
    /// One line for the plugin. The task that owns its standard input writes
    /// it; sending never waits, so a slow plugin cannot freeze the screen.
    tx: mpsc::UnboundedSender<String>,
    stop: Option<oneshot::Sender<()>>,
    join: JoinHandle<()>,
    /// The events the plugin asked for. Empty means every event.
    events: Vec<String>,
}

/// The running plugins.
pub struct Plugins {
    handles: Vec<Handle>,
    /// The key that a plugin took, and the plugin that took it.
    keys: HashMap<char, usize>,
}

impl Plugins {
    /// Start the plugins of the config.
    ///
    /// A plugin that cannot start is not an error for rfn: the window opens
    /// anyway and the reason is shown as a notice.
    pub fn start(configs: &[PluginConfig]) -> (Self, mpsc::UnboundedReceiver<Message>) {
        let (out, rx) = mpsc::unbounded_channel();
        let mut handles = Vec::new();

        if !configs.is_empty() {
            // A new run starts a new log, so the reason a plugin stopped is
            // not hidden under the lines of yesterday.
            let _ = std::fs::create_dir_all(crate::state::state_dir());
            let _ = std::fs::write(log_path(), b"");
        }

        for config in configs {
            let command = config.command.trim();
            if command.is_empty() {
                let _ = out.send(Message::Problem {
                    plugin: name_of(config),
                    text: "the command is empty".to_string(),
                });
                continue;
            }

            let name = name_of(config);
            for event in &config.events {
                if !EVENTS.contains(&event.as_str()) {
                    let _ = out.send(Message::Problem {
                        plugin: name.clone(),
                        text: format!("rfn does not know the event \"{event}\""),
                    });
                }
            }

            let index = handles.len();
            let (tx, rx) = mpsc::unbounded_channel();
            let (stop, stop_rx) = oneshot::channel();
            let task_name = name.clone();
            let args = config.args.clone();
            let join = tokio::spawn(run_plugin(
                index,
                task_name,
                command.to_string(),
                args,
                rx,
                stop_rx,
                out.clone(),
            ));
            handles.push(Handle {
                tx,
                stop: Some(stop),
                join,
                events: config.events.clone(),
            });
        }

        (
            Self {
                handles,
                keys: HashMap::new(),
            },
            rx,
        )
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    /// Send an event to every plugin that asked for it.
    pub fn emit(&self, event: &str, fields: Value) {
        let line = line(event, fields);
        for handle in &self.handles {
            if wants(handle, event) {
                let _ = handle.tx.send(line.clone());
            }
        }
    }

    /// Send an event to one plugin. A key it bound always arrives, even when
    /// the plugin did not ask for the `key` event in its config.
    pub fn send_to(&self, index: usize, event: &str, fields: Value) {
        if let Some(handle) = self.handles.get(index) {
            let _ = handle.tx.send(line(event, fields));
        }
    }

    pub fn key_owner(&self, key: char) -> Option<usize> {
        self.keys.get(&key).copied()
    }

    /// Give a key to a plugin. Returns the plugin that had the key before.
    pub fn bind(&mut self, index: usize, key: char) -> Option<usize> {
        if index >= self.handles.len() {
            return None;
        }
        self.keys.insert(key, index)
    }

    /// Tell every plugin to stop and wait until the programs are gone.
    ///
    /// A plugin that does not stop by itself is stopped, so closing rfn does
    /// not leave a program of the user running in the background.
    pub async fn shutdown(&mut self) {
        for handle in &mut self.handles {
            if let Some(stop) = handle.stop.take() {
                let _ = stop.send(());
            }
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join.await;
        }
    }
}

fn name_of(config: &PluginConfig) -> String {
    let name = config.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    std::path::Path::new(config.command.trim())
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| config.command.trim().to_string())
}

fn wants(handle: &Handle, event: &str) -> bool {
    handle.events.is_empty() || handle.events.iter().any(|name| name == event)
}

/// The line that goes to the plugin.
fn line(event: &str, fields: Value) -> String {
    let mut object = match fields {
        Value::Object(object) => object,
        _ => Map::new(),
    };
    object.insert("event".to_string(), Value::String(event.to_string()));
    object.insert("api".to_string(), Value::from(API));
    Value::Object(object).to_string()
}

/// The log file of the plugins. The errors of a plugin are written here, so
/// they do not land in the middle of the screen.
pub fn log_path() -> PathBuf {
    crate::state::state_dir().join("plugins.log")
}

/// A `~` at the start of a path is the home folder of the user.
fn expand_tilde(text: &str) -> PathBuf {
    if text == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    if let Some(rest) = text.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(text)
}

/// Run one plugin and pass its answers to the app.
async fn run_plugin(
    index: usize,
    name: String,
    command: String,
    args: Vec<String>,
    mut rx: mpsc::UnboundedReceiver<String>,
    mut stop: oneshot::Receiver<()>,
    out: mpsc::UnboundedSender<Message>,
) {
    let mut child = Command::new(expand_tilde(&command));
    for arg in &args {
        child.arg(expand_tilde(arg));
    }
    child.stdin(Stdio::piped()).stdout(Stdio::piped());
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        Ok(log) => {
            child.stderr(Stdio::from(log));
        }
        Err(_) => {
            child.stderr(Stdio::null());
        }
    }
    // If rfn goes away without saying goodbye, the program goes with it.
    child.kill_on_drop(true);

    let mut child = match child.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = out.send(Message::Problem {
                plugin: name,
                text: format!("the program did not start: {error}"),
            });
            return;
        }
    };

    let Some(mut stdin) = child.stdin.take() else {
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        return;
    };
    let mut lines = BufReader::new(stdout).lines();
    let mut stopping = false;

    loop {
        tokio::select! {
            line = rx.recv() => {
                match line {
                    Some(line) => {
                        let written = tokio::time::timeout(WRITE_TIME, async {
                            stdin.write_all(line.as_bytes()).await?;
                            stdin.write_all(b"\n").await?;
                            stdin.flush().await
                        })
                        .await;
                        if !matches!(written, Ok(Ok(()))) {
                            break;
                        }
                    }
                    None => {
                        stopping = true;
                        break;
                    }
                }
            }
            line = lines.next_line() => {
                match line {
                    Ok(Some(line)) => handle_line(index, &name, &line, &out),
                    Ok(None) => break,
                    Err(error) => {
                        let _ = out.send(Message::Problem {
                            plugin: name.clone(),
                            text: format!("its output could not be read: {error}"),
                        });
                        break;
                    }
                }
            }
            _ = &mut stop => {
                stopping = true;
                break;
            }
        }
    }

    if stopping {
        // The quit event goes out, then the end of the input. A plugin that
        // is not reading its input cannot hold rfn here.
        let quit = line("quit", Value::Object(Map::new()));
        let _ = tokio::time::timeout(WRITE_TIME, async {
            stdin.write_all(quit.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        })
        .await;
        drop(stdin);

        // A plugin that is still there after a moment is stopped.
        if tokio::time::timeout(GOODBYE_TIME, child.wait())
            .await
            .is_err()
        {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        return;
    }

    // The plugin closed its output. It is given a moment to close itself,
    // then it is stopped, so a program that is stuck cannot hold rfn.
    let status = match tokio::time::timeout(GOODBYE_TIME, child.wait()).await {
        Ok(Ok(status)) => status.code(),
        Ok(Err(_)) => None,
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            None
        }
    };
    let _ = out.send(Message::Exited {
        plugin: name,
        code: status,
    });
}

fn handle_line(index: usize, name: &str, line: &str, out: &mpsc::UnboundedSender<Message>) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    match serde_json::from_str::<Action>(line) {
        Ok(action) => {
            let _ = out.send(Message::Action { index, action });
        }
        Err(error) => {
            let _ = out.send(Message::Problem {
                plugin: name.to_string(),
                text: format!("{error}: {line}"),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_is_read_from_its_line() {
        let action: Action = serde_json::from_str(r#"{"action":"notify","text":"hello"}"#).unwrap();
        match action {
            Action::Notify { text } => assert_eq!(text, "hello"),
            other => panic!("wrong action: {other:?}"),
        }
    }

    #[test]
    fn a_run_action_keeps_its_arguments() {
        let action: Action =
            serde_json::from_str(r#"{"action":"run","command":"echo","args":["a","b"]}"#).unwrap();
        match action {
            Action::Run { command, args } => {
                assert_eq!(command, "echo");
                assert_eq!(args, vec!["a".to_string(), "b".to_string()]);
            }
            other => panic!("wrong action: {other:?}"),
        }
    }

    #[test]
    fn a_line_without_an_action_is_refused() {
        assert!(serde_json::from_str::<Action>(r#"{"text":"hello"}"#).is_err());
        assert!(serde_json::from_str::<Action>("not json").is_err());
    }

    #[test]
    fn the_event_line_carries_the_api_and_the_event() {
        let line = line("startup", serde_json::json!({"cwd": "/tmp"}));
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["event"], "startup");
        assert_eq!(value["api"], API);
        assert_eq!(value["cwd"], "/tmp");
    }

    #[test]
    fn a_tilde_is_the_home_folder() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(expand_tilde("~/notes"), home.join("notes"));
        assert_eq!(expand_tilde("/tmp/notes"), PathBuf::from("/tmp/notes"));
    }
}
