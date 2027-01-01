//! UI-thread stall watchdog for diagnosing `AppHangB1` freezes.
//!
//! Call [`UiHeartbeat::beat`] on the UI event loop and [`UiHeartbeat::set_waiting`]
//! before potentially slow steps. A background thread logs the last label, what is
//! waiting, and elapsed stall time whenever the UI thread does not beat within
//! `stall_threshold` (default 2 s in production).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct HeartbeatState {
    started: Instant,
    last_beat_ms: AtomicU64,
    stop: AtomicBool,
    last_label: Mutex<&'static str>,
    waiting: Mutex<String>,
}

impl HeartbeatState {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

pub struct UiHeartbeat {
    state: Arc<HeartbeatState>,
    worker: Option<JoinHandle<()>>,
}

impl UiHeartbeat {
    pub fn start(stall_threshold: Duration, log_path: PathBuf) -> Self {
        let state = Arc::new(HeartbeatState {
            started: Instant::now(),
            last_beat_ms: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            last_label: Mutex::new("startup"),
            waiting: Mutex::new(String::new()),
        });
        let worker_state = Arc::clone(&state);
        let threshold_ms = stall_threshold.as_millis().max(10) as u64;
        let poll_interval =
            (stall_threshold / 2).clamp(Duration::from_millis(5), Duration::from_millis(250));

        let worker = thread::Builder::new()
            .name("aries-ui-heartbeat".into())
            .spawn(move || {
                let mut logged_for_beat: Option<u64> = None;
                while !worker_state.stop.load(Ordering::Relaxed) {
                    thread::sleep(poll_interval);
                    if worker_state.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let last = worker_state.last_beat_ms.load(Ordering::Relaxed);
                    let now = worker_state.now_ms();
                    let gap = now.saturating_sub(last);
                    if gap >= threshold_ms && logged_for_beat != Some(last) {
                        logged_for_beat = Some(last);
                        let label = *worker_state
                            .last_label
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let waiting = worker_state
                            .waiting
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        append_stall_log(&log_path, gap, label, &waiting);
                    }
                }
            })
            .ok();

        Self { state, worker }
    }

    pub fn beat(&self, label: &'static str) {
        let now = self.state.now_ms();
        *self
            .state
            .last_label
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = label;
        self.state.last_beat_ms.store(now, Ordering::Relaxed);
    }

    pub fn set_waiting(&self, what: &str) {
        let mut slot = self.state.waiting.lock().unwrap_or_else(|e| e.into_inner());
        slot.clear();
        slot.push_str(what);
    }

    pub fn clear_waiting(&self) {
        self.state
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

impl Drop for UiHeartbeat {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn append_stall_log(path: &PathBuf, gap_ms: u64, label: &str, waiting: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "ui_stall_ms={gap_ms} last_event=\"{label}\" waiting=\"{waiting}\""
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_heartbeat_logs_stall_over_threshold() {
        let tmp = std::env::temp_dir().join("aries_hb_test.log");
        let _ = fs::remove_file(&tmp);
        let hb = UiHeartbeat::start(Duration::from_millis(40), tmp.clone());
        hb.beat("active_confirm_lock");
        hb.set_waiting("invoke_begin_allow_timer");
        thread::sleep(Duration::from_millis(120));
        drop(hb);
        let text = fs::read_to_string(&tmp).expect("stall log written");
        let _ = fs::remove_file(&tmp);
        assert!(text.contains("active_confirm_lock"));
        assert!(text.contains("invoke_begin_allow_timer"));
    }
}
