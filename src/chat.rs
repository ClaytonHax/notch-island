//! Talks to Claude through the Claude Code CLI (`claude -p`), which uses the user's own
//! signed-in Claude subscription. Streams the answer back word by word, plus usage limits.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

pub enum ChatEv {
    Status(String),
    Delta(String),
    Usage { five: f64, week: f64, five_reset: f64 },
    Session(String),
    Done,
    Error(String),
}

const SYSTEM: &str = "You are answering inside a small Dynamic Island panel at the top of the user's Mac screen. \
Be concise and direct: short paragraphs, no headings, no tables, minimal markdown. \
If a screenshot path is given, read it with the Read tool first and answer about what's on screen.";

fn home() -> PathBuf { PathBuf::from(std::env::var("HOME").unwrap_or_default()) }

/// Finds the `claude` binary even when launched from Finder (minimal PATH).
pub fn claude_bin() -> Option<PathBuf> {
    let h = home();
    let candidates = [
        h.join(".local/bin/claude"),
        h.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
        h.join(".npm-global/bin/claude"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

fn work_dir() -> PathBuf {
    let d = home().join("Library/Application Support/DynamicIsland/chat");
    let _ = std::fs::create_dir_all(&d);
    d
}

struct Tagged { tx: Sender<(u64, ChatEv)>, gen: u64 }
impl Tagged {
    fn send(&self, e: ChatEv) -> Result<(), ()> { self.tx.send((self.gen, e)).map_err(|_| ()) }
}

#[derive(Clone, Default)]
pub struct Runner { child: Arc<Mutex<Option<Child>>>, gen: Arc<AtomicU64> }

impl Runner {
    pub fn current(&self) -> u64 { self.gen.load(Ordering::SeqCst) }

    pub fn cancel(&self) {
        if let Some(mut c) = self.child.lock().unwrap().take() { let _ = c.kill(); let _ = c.wait(); }
    }

    /// Events are tagged with a generation number so a cancelled request can't confuse a new one.
    pub fn ask(&self, txg: Sender<(u64, ChatEv)>, message: String, image: Option<String>, model: String, resume: Option<String>) {
        self.cancel();
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let tx = Tagged { tx: txg, gen };
        let Some(bin) = claude_bin() else {
            let _ = tx.send(ChatEv::Error("Couldn't find Claude Code. Install it from claude.com/claude-code and sign in.".into()));
            return;
        };
        let mut prompt = message.trim().to_string();
        if prompt.is_empty() { prompt = "What's on my screen? Help me with it.".into(); }
        if let Some(p) = &image {
            prompt.push_str(&format!("\n\n[A screenshot of my screen right now is at {p} — read it before answering.]"));
        }
        let mut cmd = Command::new(bin);
        cmd.current_dir(work_dir())
            .args(["-p", &prompt, "--output-format", "stream-json", "--verbose", "--include-partial-messages",
                   "--model", &model, "--allowedTools", "Read", "--append-system-prompt", SYSTEM, "--strict-mcp-config"])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if let Some(id) = &resume { cmd.args(["--resume", id]); }
        // make sure node/homebrew tools resolve when we were launched from Finder
        let path = format!("{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin", home().display());
        cmd.env("PATH", path);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => { let _ = tx.send(ChatEv::Error(format!("Couldn't start Claude Code: {e}"))); return; }
        };
        let stdout = child.stdout.take().unwrap();
        *self.child.lock().unwrap() = Some(child);
        let slot = self.child.clone();

        let _ = tx.send(ChatEv::Status(if image.is_some() { "Looking at your screen…".into() } else { "Thinking…".into() }));
        thread::spawn(move || {
            let mut got_text = false;
            let mut finished = false;
            for line in BufReader::new(stdout).lines().flatten() {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                match v["type"].as_str().unwrap_or("") {
                    "system" if v["subtype"] == "init" => {
                        if let Some(id) = v["session_id"].as_str() { let _ = tx.send(ChatEv::Session(id.to_string())); }
                    }
                    "stream_event" => {
                        let e = &v["event"];
                        match e["type"].as_str().unwrap_or("") {
                            "message_start" if got_text => { let _ = tx.send(ChatEv::Delta("\n\n".into())); }
                            "content_block_start" => {
                                let b = &e["content_block"];
                                if b["type"] == "tool_use" {
                                    let name = b["name"].as_str().unwrap_or("");
                                    let s = if name == "Read" { "Looking at your screen…".to_string() } else { format!("Using {name}…") };
                                    let _ = tx.send(ChatEv::Status(s));
                                } else if b["type"] == "thinking" {
                                    let _ = tx.send(ChatEv::Status("Thinking…".into()));
                                }
                            }
                            "content_block_delta" => {
                                if let Some(t) = e["delta"]["text"].as_str() {
                                    if !t.is_empty() { got_text = true; let _ = tx.send(ChatEv::Delta(t.to_string())); }
                                }
                            }
                            _ => {}
                        }
                    }
                    "rate_limit_event" => {
                        let w = &v["rate_limit_info"]["unifiedWindows"];
                        let five = w["five_hour"]["utilization"].as_f64();
                        let week = w["seven_day"]["utilization"].as_f64();
                        if five.is_some() || week.is_some() {
                            let _ = tx.send(ChatEv::Usage {
                                five: five.unwrap_or(-1.0), week: week.unwrap_or(-1.0),
                                five_reset: w["five_hour"]["resetsAt"].as_f64().unwrap_or(0.0),
                            });
                        }
                    }
                    "result" => {
                        finished = true;
                        if v["is_error"].as_bool().unwrap_or(false) || v["subtype"] != "success" {
                            let msg = v["result"].as_str().unwrap_or("Something went wrong.").to_string();
                            let _ = tx.send(ChatEv::Error(msg));
                        } else {
                            if !got_text { if let Some(r) = v["result"].as_str() { let _ = tx.send(ChatEv::Delta(r.to_string())); } }
                            let _ = tx.send(ChatEv::Done);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(mut c) = slot.lock().unwrap().take() { let _ = c.wait(); }
            if !finished { let _ = tx.send(ChatEv::Done); }
        });
    }
}

/// Cheapest possible request (~600 tokens on Haiku, no tools) just to read current usage limits.
pub fn ping_usage(txg: Sender<(u64, ChatEv)>, waker: crate::pacer::Waker) {
    let Some(bin) = claude_bin() else { return };
    thread::spawn(move || {
        let path = format!("{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin", home().display());
        let Ok(out) = Command::new(bin).current_dir(work_dir()).env("PATH", path)
            .args(["-p", ".", "--model", "haiku", "--system-prompt", "Reply with a single period.", "--tools", "",
                   "--strict-mcp-config", "--no-session-persistence", "--setting-sources", "", "--output-format", "stream-json", "--verbose"])
            .stdin(Stdio::null()).stderr(Stdio::null()).output() else { return };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if v["type"] == "rate_limit_event" {
                let w = &v["rate_limit_info"]["unifiedWindows"];
                let _ = txg.send((u64::MAX, ChatEv::Usage {
                    five: w["five_hour"]["utilization"].as_f64().unwrap_or(-1.0),
                    week: w["seven_day"]["utilization"].as_f64().unwrap_or(-1.0),
                    five_reset: w["five_hour"]["resetsAt"].as_f64().unwrap_or(0.0),
                }));
                waker.wake();
            }
        }
    });
}
