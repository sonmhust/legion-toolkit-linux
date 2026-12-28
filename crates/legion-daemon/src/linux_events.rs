#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{mpsc, watch};

/// Asynchronous OS-level hardware and lifecycle events detected on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxOsEvent {
    PowerSupplyChanged,
    DrmChanged,
    SystemResumed,
}

/// Scans `<root>/sys/class/drm/card*-*/status` and returns `true` if any
/// external display connector (non-eDP/LVDS/DSI) currently reports `"connected"`.
pub fn detect_external_display_connected(root: &Path) -> bool {
    let drm_dir = root.join("sys/class/drm");
    let Ok(entries) = fs::read_dir(drm_dir) else {
        return false;
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("card") || !name_str.contains('-') {
            continue;
        }
        // Extract connector name after "cardN-"
        let Some((_, connector)) = name_str.split_once('-') else {
            continue;
        };
        let lower = connector.to_ascii_lowercase();
        if lower.starts_with("edp-")
            || lower.starts_with("lvds-")
            || lower.starts_with("dsi-")
            || lower == "edp"
            || lower == "lvds"
            || lower == "dsi"
        {
            continue;
        }

        let status_path = entry.path().join("status");
        if let Ok(status) = fs::read_to_string(status_path) {
            if status.trim().eq_ignore_ascii_case("connected") {
                return true;
            }
        }
    }

    false
}

/// Scans `<root>/proc/<pid>/comm` and returns a set of lowercase process names.
pub fn list_running_process_names(root: &Path) -> HashSet<String> {
    let mut names = HashSet::new();
    let proc_dir = root.join("proc");
    let Ok(entries) = fs::read_dir(proc_dir) else {
        return names;
    };

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let pid_str = file_name.to_string_lossy();
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
            let trimmed = comm.trim();
            if !trimmed.is_empty() {
                names.insert(trimmed.to_ascii_lowercase());
            }
        }
    }

    names
}

/// Spawns lightweight OS event monitors (`udevadm monitor` for `power_supply` & `drm`,
/// and `gdbus monitor` for `org.freedesktop.login1` `PrepareForSleep(false)`) using
/// zero external crates. Gracefully exits if a CLI binary or bus is unavailable.
pub fn spawn_linux_event_watchers(
    mut shutdown: watch::Receiver<bool>,
) -> mpsc::UnboundedReceiver<LinuxOsEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(Vec::new()));

    // 1. udevadm monitor for instant power_supply + drm hotplug events
    spawn_line_watcher(
        "udevadm",
        &[
            "monitor",
            "--subsystem-match=power_supply",
            "--subsystem-match=drm",
            "--udev",
        ],
        tx.clone(),
        Arc::clone(&children),
        |line, last_power, last_drm, tx| {
            let now = Instant::now();
            if line.contains("power_supply") {
                let should_emit = last_power
                    .map(|prev| now.duration_since(prev) >= Duration::from_millis(150))
                    .unwrap_or(true);
                if should_emit {
                    *last_power = Some(now);
                    let _ = tx.send(LinuxOsEvent::PowerSupplyChanged);
                }
            } else if line.contains("drm") {
                let should_emit = last_drm
                    .map(|prev| now.duration_since(prev) >= Duration::from_millis(250))
                    .unwrap_or(true);
                if should_emit {
                    *last_drm = Some(now);
                    let _ = tx.send(LinuxOsEvent::DrmChanged);
                }
            }
        },
    );

    // 2. gdbus monitor for systemd-logind PrepareForSleep(false) resume events
    spawn_line_watcher(
        "gdbus",
        &[
            "monitor",
            "--system",
            "--dest",
            "org.freedesktop.login1",
            "--object-path",
            "/org/freedesktop/login1",
        ],
        tx.clone(),
        Arc::clone(&children),
        |line, last_resume, _, tx| {
            if line.contains("PrepareForSleep") && line.contains("false") {
                let now = Instant::now();
                let should_emit = last_resume
                    .map(|prev| now.duration_since(prev) >= Duration::from_secs(1))
                    .unwrap_or(true);
                if should_emit {
                    *last_resume = Some(now);
                    let _ = tx.send(LinuxOsEvent::SystemResumed);
                }
            }
        },
    );

    // 3. Fallback suspend/resume detector: compares CLOCK_REALTIME vs CLOCK_MONOTONIC
    //    every 2s so resume is still detected even if gdbus misses a D-Bus signal.
    let mut clock_shutdown = shutdown.clone();
    tokio::spawn(async move {
        let mut prev_mono = Instant::now();
        let mut prev_wall = SystemTime::now();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    let now_mono = Instant::now();
                    let now_wall = SystemTime::now();
                    let mono_dt = now_mono.saturating_duration_since(prev_mono);
                    if let Ok(wall_dt) = now_wall.duration_since(prev_wall) {
                        if wall_dt > mono_dt.saturating_add(Duration::from_secs(5)) {
                            let _ = tx.send(LinuxOsEvent::SystemResumed);
                        }
                    }
                    prev_mono = now_mono;
                    prev_wall = now_wall;
                }
                res = clock_shutdown.changed() => {
                    if res.is_err() || *clock_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });

    // Ensure spawned monitor child processes are terminated on daemon shutdown.
    tokio::spawn(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }
            if shutdown.changed().await.is_err() {
                break;
            }
        }
        if let Ok(mut guard) = children.lock() {
            for child in guard.iter_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.clear();
        }
    });

    rx
}

fn spawn_line_watcher<F>(
    program: &'static str,
    args: &'static [&'static str],
    tx: mpsc::UnboundedSender<LinuxOsEvent>,
    children: Arc<Mutex<Vec<Child>>>,
    on_line: F,
) where
    F: Fn(&str, &mut Option<Instant>, &mut Option<Instant>, &mpsc::UnboundedSender<LinuxOsEvent>)
        + Send
        + 'static,
{
    // Wrap with `stdbuf -oL` when available so piped stdout from `gdbus monitor`
    // and `udevadm monitor` flushes every line immediately instead of block-buffering 4 KB.
    let mut child_res = Command::new("stdbuf")
        .arg("-oL")
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();

    if child_res.is_err() {
        child_res = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
    }

    let Ok(mut child) = child_res else {
        return;
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };

    if let Ok(mut guard) = children.lock() {
        guard.push(child);
    }

    let _ = std::thread::Builder::new()
        .name(format!("legion-{program}-watch"))
        .spawn(move || {
            let reader = BufReader::new(stdout);
            let mut ts1 = None;
            let mut ts2 = None;
            for line_res in reader.lines() {
                let Ok(line) = line_res else {
                    break;
                };
                if tx.is_closed() {
                    break;
                }
                on_line(&line, &mut ts1, &mut ts2, &tx);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_root(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_events_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_external_display_ignoring_edp() {
        let root = make_temp_root("drm");
        let edp = root.join("sys/class/drm/card1-eDP-1");
        let dp1 = root.join("sys/class/drm/card1-DP-1");
        fs::create_dir_all(&edp).unwrap();
        fs::create_dir_all(&dp1).unwrap();
        fs::write(edp.join("status"), "connected\n").unwrap();
        fs::write(dp1.join("status"), "disconnected\n").unwrap();

        assert!(!detect_external_display_connected(&root));

        fs::write(dp1.join("status"), "connected\n").unwrap();
        assert!(detect_external_display_connected(&root));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lists_running_process_names_from_mock_proc() {
        let root = make_temp_root("proc");
        let p1 = root.join("proc/1234");
        let p2 = root.join("proc/5678");
        let non_pid = root.join("proc/self");
        fs::create_dir_all(&p1).unwrap();
        fs::create_dir_all(&p2).unwrap();
        fs::create_dir_all(&non_pid).unwrap();
        fs::write(p1.join("comm"), "Steam\n").unwrap();
        fs::write(p2.join("comm"), "blender\n").unwrap();
        fs::write(non_pid.join("comm"), "ignored\n").unwrap();

        let names = list_running_process_names(&root);
        assert!(names.contains("steam"));
        assert!(names.contains("blender"));
        assert!(!names.contains("ignored"));

        let _ = fs::remove_dir_all(&root);
    }
}
