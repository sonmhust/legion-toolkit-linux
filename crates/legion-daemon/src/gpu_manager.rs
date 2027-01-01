use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use legion_core::{AcquireGpuLeaseResult, GpuAppProfile, GpuLeaseInfo, RuntimeGpuMode};
use serde::Deserialize;

pub const GPU_LOCK_ON_BOOT_SENTINEL: &str = "/etc/legion-linux-toolkit/gpu-lock-on-boot";

#[derive(Debug, Default, Deserialize)]
struct EarlyGpuConfig {
    #[serde(default)]
    runtime_gpu_mode: Option<RuntimeGpuMode>,
}

fn read_configured_runtime_gpu_mode(config_path: &Path) -> RuntimeGpuMode {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return RuntimeGpuMode::IntegratedOnly;
    };
    toml::from_str::<EarlyGpuConfig>(&raw)
        .ok()
        .and_then(|c| c.runtime_gpu_mode)
        .unwrap_or(RuntimeGpuMode::IntegratedOnly)
}

fn join_root(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(unix)]
fn legion_ctl_group_exists() -> bool {
    fs::read_to_string("/etc/group")
        .ok()
        .is_some_and(|s| s.lines().any(|line| line.starts_with("legion-ctl:")))
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) {
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: u32) {}

/// Zero-leak 3-mode runtime GPU manager (`IntegratedOnly`, `Hybrid`, `DedicatedOffload`).
///
/// Intel `i915` nodes (`card1`/`renderD128`) are NEVER touched so `eDP-1` and Thunderbolt 4
/// DisplayPort outputs stay uninterrupted across every mode transition.
#[derive(Debug)]
pub struct GpuManager {
    root: PathBuf,
    proc_root: PathBuf,
    gpu_mode_file: PathBuf,
    allow_external_commands: bool,
    mode: RuntimeGpuMode,
    vfs_locked: bool,
    active_leases: Vec<GpuLeaseInfo>,
    next_lease_seq: u64,
}

impl GpuManager {
    pub fn new(
        root: PathBuf,
        gpu_mode_file: PathBuf,
        allow_external_commands: bool,
        initial_mode: RuntimeGpuMode,
    ) -> Self {
        let proc_root = join_root(&root, "/proc");
        let mut mgr = Self {
            root,
            proc_root,
            gpu_mode_file,
            allow_external_commands,
            mode: initial_mode,
            vfs_locked: false,
            active_leases: Vec::new(),
            next_lease_seq: 1,
        };
        mgr.set_mode(initial_mode);
        mgr
    }

    pub fn with_proc_root(mut self, proc_root: PathBuf) -> Self {
        self.proc_root = proc_root;
        self
    }

    pub fn mode(&self) -> RuntimeGpuMode {
        self.mode
    }

    pub fn vfs_locked(&self) -> bool {
        self.vfs_locked
    }

    pub fn active_leases(&self) -> Vec<GpuLeaseInfo> {
        self.active_leases.clone()
    }

    /// Returns `true` for primary DRM device names like `card1`, `card2` (never connectors like `card2-DP-3`).
    fn is_drm_primary_card_name(name: &str) -> bool {
        name.strip_prefix("card")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    }

    /// Discovers `/dev/nvidia*`, `/dev/nvidia-caps/*`, and ONLY NVIDIA-owned (`vendor == 0x10de`)
    /// `/dev/dri/renderD*` and `/dev/dri/card[0-9]*` nodes.
    fn discover_nvidia_dev_nodes(&self) -> Vec<PathBuf> {
        let mut nodes = Vec::new();
        for entry in sorted_entries(&join_root(&self.root, "/dev")) {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("nvidia") && !entry.is_dir() {
                nodes.push(entry);
            }
        }
        for entry in sorted_entries(&join_root(&self.root, "/dev/nvidia-caps")) {
            if !entry.is_dir() {
                nodes.push(entry);
            }
        }

        for entry in sorted_entries(&join_root(&self.root, "/sys/class/drm")) {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("renderD") && !Self::is_drm_primary_card_name(name) {
                continue;
            }
            let is_nvidia = read_trimmed(&entry.join("device/vendor"))
                .is_some_and(|v| v.eq_ignore_ascii_case("0x10de"));
            if is_nvidia {
                let node = join_root(&self.root, &format!("/dev/dri/{name}"));
                if node.exists() {
                    nodes.push(node);
                }
            }
        }

        nodes.sort();
        nodes.dedup();
        nodes
    }

    /// Discovers dGPU PCI node, sibling audio functions, and parent PCIe root port.
    fn discover_dgpu_pci_nodes(&self) -> (Option<PathBuf>, Vec<PathBuf>) {
        let pci_dir = join_root(&self.root, "/sys/bus/pci/devices");
        let entries = sorted_entries(&pci_dir);
        let dgpu = entries.iter().find(|dir| {
            let vendor_ok = read_trimmed(&dir.join("vendor"))
                .is_some_and(|v| v.eq_ignore_ascii_case("0x10de"));
            let class_ok = read_trimmed(&dir.join("class")).is_some_and(|c| {
                let lower = c.to_ascii_lowercase();
                lower.starts_with("0x0300") || lower.starts_with("0x0302")
            });
            vendor_ok && class_ok
        });

        let Some(dgpu_path) = dgpu.cloned() else {
            return (None, Vec::new());
        };

        let mut all_nodes = vec![dgpu_path.clone()];
        if let Some(slot_name) = dgpu_path.file_name().and_then(|n| n.to_str()) {
            if let Some((prefix, _)) = slot_name.rsplit_once('.') {
                for sib in &entries {
                    if *sib != dgpu_path
                        && sib
                            .file_name()
                            .and_then(|n| n.to_str())
                            .and_then(|n| n.rsplit_once('.'))
                            .is_some_and(|(p, _)| p == prefix)
                    {
                        all_nodes.push(sib.clone());
                    }
                }
            }
        }
        if let Ok(real) = fs::canonicalize(&dgpu_path) {
            if let Some(parent) = real.parent() {
                if parent.join("vendor").exists() && parent.join("power/control").exists() {
                    all_nodes.push(parent.to_path_buf());
                }
            }
        }

        (Some(dgpu_path), all_nodes)
    }

    fn set_dgpu_runtime_pm_auto(&self) {
        let (_dgpu, nodes) = self.discover_dgpu_pci_nodes();
        for node in nodes {
            let ctrl = node.join("power/control");
            if ctrl.exists() && read_trimmed(&ctrl).as_deref() != Some("auto") {
                let _ = fs::write(&ctrl, "auto");
            }
        }
    }

    fn lock_device_nodes(&mut self) {
        for node in self.discover_nvidia_dev_nodes() {
            set_file_mode(&node, 0o600);
            if self.allow_external_commands {
                let _ = Command::new("chown")
                    .arg("root:root")
                    .arg(&node)
                    .status();
            }
        }
        self.vfs_locked = true;
    }

    /// Re-clamps any late-created or drifted `/dev/nvidia*` or NVIDIA `/dev/dri/renderD*`
    /// node back to `0600 root:root` while `vfs_locked` is true (uses `stat()` only —
    /// never opens any device node, so zero dGPU wakeups).
    pub fn enforce_vfs_lock_if_needed(&self) {
        if !self.vfs_locked {
            return;
        }
        for node in self.discover_nvidia_dev_nodes() {
            #[cfg(unix)]
            let needs_relock = {
                use std::os::unix::fs::PermissionsExt;
                fs::metadata(&node)
                    .map(|m| (m.permissions().mode() & 0o777) != 0o600)
                    .unwrap_or(false)
            };
            #[cfg(not(unix))]
            let needs_relock = false;

            if needs_relock {
                set_file_mode(&node, 0o600);
                if self.allow_external_commands {
                    let _ = Command::new("chown")
                        .arg("root:root")
                        .arg(&node)
                        .status();
                }
            }
        }
    }

    fn unlock_device_nodes(&mut self) {
        #[cfg(unix)]
        let has_group = self.allow_external_commands && legion_ctl_group_exists();
        #[cfg(not(unix))]
        let has_group = false;

        let mode = if has_group { 0o660 } else { 0o666 };
        for node in self.discover_nvidia_dev_nodes() {
            set_file_mode(&node, mode);
            if has_group {
                let _ = Command::new("chown")
                    .arg("root:legion-ctl")
                    .arg(&node)
                    .status();
            }
        }
        self.vfs_locked = false;
    }

    fn write_mode_file(&self, mode: RuntimeGpuMode) {
        if let Some(parent) = self.gpu_mode_file.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let body = format!("{}\n", mode.as_slug());
        if fs::write(&self.gpu_mode_file, body).is_ok() {
            set_file_mode(&self.gpu_mode_file, 0o644);
        }
    }

    fn sync_boot_lock_sentinel(&self, mode: RuntimeGpuMode) {
        let sentinel = join_root(&self.root, GPU_LOCK_ON_BOOT_SENTINEL);
        match mode {
            RuntimeGpuMode::IntegratedOnly | RuntimeGpuMode::Hybrid => {
                if let Some(parent) = sentinel.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                if fs::write(&sentinel, "1\n").is_ok() {
                    set_file_mode(&sentinel, 0o644);
                }
            }
            RuntimeGpuMode::DedicatedOffload => {
                let _ = fs::remove_file(&sentinel);
            }
        }
    }

    /// Runs before display managers and `nvidia-powerd` during boot to sync the udev
    /// sentinel, clamp NVIDIA device nodes to `0600 root:root`, and set PCIe runtime PM
    /// to `auto` without touching Intel `i915` nodes.
    pub fn early_boot_lock(
        root: &Path,
        config_path: &Path,
        gpu_mode_file: &Path,
        allow_external_commands: bool,
    ) -> RuntimeGpuMode {
        let mode = read_configured_runtime_gpu_mode(config_path);
        let _mgr = Self::new(
            root.to_path_buf(),
            gpu_mode_file.to_path_buf(),
            allow_external_commands,
            mode,
        );
        if allow_external_commands && mode == RuntimeGpuMode::IntegratedOnly {
            let _ = Command::new("systemctl")
                .args(["stop", "--no-block", "nvidia-powerd.service"])
                .status();
        }
        mode
    }

    fn log_nvidia_holders_if_any(&self) {
        if !self.allow_external_commands {
            return;
        }
        let Ok(entries) = fs::read_dir(join_root(&self.root, "/proc")) else {
            return;
        };
        let mut holders = Vec::new();
        for entry in entries.flatten() {
            let pid_str = entry.file_name().to_string_lossy().to_string();
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                if let Ok(target) = fs::read_link(fd.path()) {
                    if target.to_string_lossy().contains("/dev/nvidia") {
                        let comm = read_trimmed(&entry.path().join("comm"))
                            .unwrap_or_else(|| format!("pid-{pid_str}"));
                        holders.push(format!("{comm}({pid_str})"));
                        break;
                    }
                }
            }
        }
        if !holders.is_empty() {
            eprintln!(
                "legion-daemon: IntegratedOnly requested while processes still hold /dev/nvidia*: {}",
                holders.join(", ")
            );
        }
    }

    pub fn set_mode(&mut self, mode: RuntimeGpuMode) {
        self.mode = mode;
        match mode {
            RuntimeGpuMode::IntegratedOnly => {
                self.active_leases.clear();
                self.lock_device_nodes();
                self.set_dgpu_runtime_pm_auto();
                self.log_nvidia_holders_if_any();
            }
            RuntimeGpuMode::Hybrid => {
                self.set_dgpu_runtime_pm_auto();
                if self.active_leases.is_empty() {
                    self.lock_device_nodes();
                } else {
                    self.unlock_device_nodes();
                }
            }
            RuntimeGpuMode::DedicatedOffload => {
                let (dgpu, _) = self.discover_dgpu_pci_nodes();
                if dgpu.is_none() {
                    let rescan = join_root(&self.root, "/sys/bus/pci/rescan");
                    if rescan.exists() {
                        let _ = fs::write(&rescan, "1");
                    }
                }
                self.unlock_device_nodes();
            }
        }
        self.sync_boot_lock_sentinel(mode);
        self.write_mode_file(mode);
    }

    pub fn acquire_lease(
        &mut self,
        app_id: &str,
        pid: u32,
        configured_apps: &[GpuAppProfile],
    ) -> AcquireGpuLeaseResult {
        match self.mode {
            RuntimeGpuMode::IntegratedOnly => AcquireGpuLeaseResult {
                granted: false,
                mode: self.mode,
                lease: None,
                reason: Some("dGPU is locked in IntegratedOnly mode".to_string()),
            },
            RuntimeGpuMode::Hybrid => {
                let authorized = app_id.starts_with("cli:")
                    || app_id.starts_with("gui:")
                    || configured_apps.iter().any(|app| {
                        app.enabled
                            && (app.app_id == app_id
                                || app.name.eq_ignore_ascii_case(app_id))
                    });
                if !authorized {
                    return AcquireGpuLeaseResult {
                        granted: false,
                        mode: self.mode,
                        lease: None,
                        reason: Some(format!(
                            "Application '{app_id}' is not enabled for per-app dGPU offload"
                        )),
                    };
                }
                let lease = self.create_lease(app_id, pid);
                self.unlock_device_nodes();
                self.set_dgpu_runtime_pm_auto();
                AcquireGpuLeaseResult {
                    granted: true,
                    mode: self.mode,
                    lease: Some(lease),
                    reason: None,
                }
            }
            RuntimeGpuMode::DedicatedOffload => {
                let lease = self.create_lease(app_id, pid);
                self.unlock_device_nodes();
                AcquireGpuLeaseResult {
                    granted: true,
                    mode: self.mode,
                    lease: Some(lease),
                    reason: None,
                }
            }
        }
    }

    fn create_lease(&mut self, app_id: &str, pid: u32) -> GpuLeaseInfo {
        let seq = self.next_lease_seq;
        self.next_lease_seq = self.next_lease_seq.wrapping_add(1);
        let lease = GpuLeaseInfo {
            lease_id: format!("lease-{seq}-{pid}"),
            app_id: app_id.to_string(),
            pid,
            acquired_at_ms: current_timestamp_ms(),
        };
        self.active_leases.push(lease.clone());
        lease
    }

    pub fn release_lease(&mut self, lease_id: &str) -> bool {
        let before = self.active_leases.len();
        self.active_leases.retain(|l| l.lease_id != lease_id);
        let removed = self.active_leases.len() != before;
        if removed && self.mode == RuntimeGpuMode::Hybrid && self.active_leases.is_empty() {
            self.lock_device_nodes();
            self.set_dgpu_runtime_pm_auto();
        }
        removed
    }

    /// Removes leases whose PID no longer exists under `proc_root/<pid>`.
    /// Re-locks device nodes immediately when the last lease exits in `Hybrid` mode.
    pub fn prune_dead_leases(&mut self) -> bool {
        let before = self.active_leases.len();
        let proc_root = self.proc_root.clone();
        self.active_leases
            .retain(|l| l.pid > 0 && proc_root.join(l.pid.to_string()).exists());
        let pruned = self.active_leases.len() != before;
        if pruned && self.mode == RuntimeGpuMode::Hybrid && self.active_leases.is_empty() {
            self.lock_device_nodes();
            self.set_dgpu_runtime_pm_auto();
        }
        pruned
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_gpumgr_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = join_root(root, rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn file_mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn seed_gpu_fixture(root: &Path) {
        write_file(root, "/dev/nvidia0", "");
        write_file(root, "/dev/nvidiactl", "");
        write_file(root, "/dev/nvidia-caps/nvidia-cap2", "");
        set_file_mode(&join_root(root, "/dev/nvidia-caps/nvidia-cap2"), 0o444);
        write_file(root, "/dev/dri/card1", "");
        write_file(root, "/dev/dri/card2", "");
        write_file(root, "/dev/dri/renderD128", "");
        write_file(root, "/dev/dri/renderD129", "");
        // Make Intel iGPU card1/renderD128 mode 0666 so we can prove they are never touched
        set_file_mode(&join_root(root, "/dev/dri/card1"), 0o666);
        set_file_mode(&join_root(root, "/dev/dri/card2"), 0o666);
        set_file_mode(&join_root(root, "/dev/dri/renderD128"), 0o666);
        write_file(root, "/sys/class/drm/card1/device/vendor", "0x8086\n");
        write_file(root, "/sys/class/drm/card2/device/vendor", "0x10de\n");
        write_file(root, "/sys/class/drm/card2-DP-3/device/vendor", "0x10de\n");
        write_file(
            root,
            "/sys/class/drm/renderD128/device/vendor",
            "0x8086\n",
        );
        write_file(
            root,
            "/sys/class/drm/renderD129/device/vendor",
            "0x10de\n",
        );
        // Root port + dGPU + audio sibling
        let rp = join_root(root, "/sys/devices/pci0000:00/0000:00:01.0");
        let dgpu = rp.join("0000:01:00.0");
        let audio = rp.join("0000:01:00.1");
        fs::create_dir_all(&dgpu).unwrap();
        fs::create_dir_all(&audio).unwrap();
        write_file(root, "/sys/devices/pci0000:00/0000:00:01.0/vendor", "0x8086\n");
        write_file(root, "/sys/devices/pci0000:00/0000:00:01.0/power/control", "on\n");
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/vendor",
            "0x10de\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/class",
            "0x030000\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/power/control",
            "on\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/vendor",
            "0x10de\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/class",
            "0x040300\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/power/control",
            "on\n",
        );
        fs::create_dir_all(join_root(root, "/sys/bus/pci/devices")).unwrap();
        std::os::unix::fs::symlink(
            &rp,
            join_root(root, "/sys/bus/pci/devices/0000:00:01.0"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            &dgpu,
            join_root(root, "/sys/bus/pci/devices/0000:01:00.0"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            &audio,
            join_root(root, "/sys/bus/pci/devices/0000:01:00.1"),
        )
        .unwrap();
    }

    #[test]
    fn zero_leak_locking_in_integrated_and_idle_hybrid_plus_lease_lifecycle_and_pruning() {
        let root = temp_root("zero_leak");
        seed_gpu_fixture(&root);
        let mode_file = root.join("run/gpu-mode");
        let apps = vec![GpuAppProfile {
            app_id: "blender".to_string(),
            name: "Blender".to_string(),
            exec_preview: "legion-gpu-run --app blender blender".to_string(),
            desktop_file: None,
            custom_binary: None,
            enabled: true,
        }];

        let mut mgr = GpuManager::new(
            root.clone(),
            mode_file.clone(),
            false,
            RuntimeGpuMode::Hybrid,
        );
        // Idle Hybrid MUST stay VFS-locked!
        assert!(mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidiactl")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia-caps/nvidia-cap2")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card2")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o600);
        // Intel i915 card1 and renderD128 untouched
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card1")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD128")), 0o666);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "hybrid\n");
        assert_eq!(file_mode(&mode_file), 0o644);
        // All 3 PCI nodes set to auto
        assert_eq!(
            read_trimmed(&join_root(&root, "/sys/bus/pci/devices/0000:01:00.0/power/control")).as_deref(),
            Some("auto")
        );
        assert_eq!(
            read_trimmed(&join_root(&root, "/sys/bus/pci/devices/0000:01:00.1/power/control")).as_deref(),
            Some("auto")
        );
        assert_eq!(
            read_trimmed(&join_root(&root, "/sys/bus/pci/devices/0000:00:01.0/power/control")).as_deref(),
            Some("auto")
        );

        // Unauthorized app rejected in Hybrid
        let denied = mgr.acquire_lease("google-chrome", 1001, &apps);
        assert!(!denied.granted);
        assert!(mgr.vfs_locked());

        // Configured app granted -> unlocked
        write_file(&root, "/proc/1002/comm", "blender\n");
        let granted = mgr.acquire_lease("blender", 1002, &apps);
        assert!(granted.granted);
        assert!(!mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia-caps/nvidia-cap2")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card2")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o666);
        let lease_id = granted.lease.unwrap().lease_id;

        // Releasing last lease immediately re-locks VFS
        assert!(mgr.release_lease(&lease_id));
        assert!(mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card2")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o600);

        // Explicit cli: prefix granted, dead PID pruned -> re-locks VFS
        write_file(&root, "/proc/2001/comm", "vkcube\n");
        let cli_lease = mgr.acquire_lease("cli:vkcube", 2001, &apps);
        assert!(cli_lease.granted);
        assert!(!mgr.vfs_locked());
        assert!(!mgr.prune_dead_leases());
        fs::remove_dir_all(join_root(&root, "/proc/2001")).unwrap();
        assert!(mgr.prune_dead_leases());
        assert!(mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);

        // IntegratedOnly rejects ALL leases including cli: and gui:
        mgr.set_mode(RuntimeGpuMode::IntegratedOnly);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "integrated\n");
        assert!(mgr.vfs_locked());
        assert!(!mgr.acquire_lease("cli:vkcube", 3000, &apps).granted);
        assert!(!mgr.acquire_lease("gui:blender", 3000, &apps).granted);
        assert!(!mgr.acquire_lease("blender", 3000, &apps).granted);

        // DedicatedOffload unlocks everything and allows all callers
        mgr.set_mode(RuntimeGpuMode::DedicatedOffload);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "dedicated\n");
        assert!(!mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o666);
        assert!(mgr.acquire_lease("random-app", 4000, &apps).granted);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn enforce_vfs_lock_relocks_late_created_or_drifted_nvidia_nodes() {
        let root = temp_root("vfs_drift");
        let mode_file = root.join("run/gpu-mode");
        write_file(&root, "/dev/nvidiactl", "");
        set_file_mode(&join_root(&root, "/dev/nvidiactl"), 0o666);
        write_file(&root, "/dev/dri/renderD128", "");
        set_file_mode(&join_root(&root, "/dev/dri/renderD128"), 0o666);
        write_file(&root, "/sys/class/drm/renderD128/device/vendor", "0x8086\n");

        let mut mgr = GpuManager::new(
            root.clone(),
            mode_file,
            false,
            RuntimeGpuMode::IntegratedOnly,
        );
        assert!(mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidiactl")), 0o600);

        // Simulate nvidia-modprobe creating late device nodes with 0666 after daemon startup.
        write_file(&root, "/dev/nvidia0", "");
        set_file_mode(&join_root(&root, "/dev/nvidia0"), 0o666);
        write_file(&root, "/dev/nvidia-uvm", "");
        set_file_mode(&join_root(&root, "/dev/nvidia-uvm"), 0o666);
        write_file(&root, "/dev/dri/renderD129", "");
        set_file_mode(&join_root(&root, "/dev/dri/renderD129"), 0o666);
        write_file(&root, "/sys/class/drm/renderD129/device/vendor", "0x10de\n");

        mgr.enforce_vfs_lock_if_needed();

        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia-uvm")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o600);
        // Intel i915 renderD128 must stay untouched!
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD128")), 0o666);

        // When unlocked (DedicatedOffload), enforce_vfs_lock_if_needed must be a no-op.
        mgr.set_mode(RuntimeGpuMode::DedicatedOffload);
        assert!(!mgr.vfs_locked());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o666);
        mgr.enforce_vfs_lock_if_needed();
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o666);

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn early_boot_lock_syncs_sentinel_and_locks_only_nvidia_nodes() {
        let root = temp_root("early_boot_lock");
        seed_gpu_fixture(&root);
        let config_path = root.join("config.toml");
        let mode_file = root.join("run/gpu-mode");
        let sentinel = join_root(&root, GPU_LOCK_ON_BOOT_SENTINEL);

        // IntegratedOnly config locks NVIDIA nodes, writes sentinel, leaves Intel i915 untouched.
        fs::write(&config_path, "runtime_gpu_mode = \"IntegratedOnly\"\n").unwrap();
        let mode = GpuManager::early_boot_lock(&root, &config_path, &mode_file, false);
        assert_eq!(mode, RuntimeGpuMode::IntegratedOnly);
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), "1\n");
        assert_eq!(file_mode(&sentinel), 0o644);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidiactl")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia-caps/nvidia-cap2")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card2")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o600);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/card1")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD128")), 0o666);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "integrated\n");

        // Hybrid config keeps sentinel present and locks NVIDIA nodes while idle.
        fs::write(&config_path, "runtime_gpu_mode = \"Hybrid\"\n").unwrap();
        let mode = GpuManager::early_boot_lock(&root, &config_path, &mode_file, false);
        assert_eq!(mode, RuntimeGpuMode::Hybrid);
        assert!(sentinel.exists());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "hybrid\n");

        // DedicatedOffload config removes sentinel and unlocks NVIDIA nodes.
        fs::write(&config_path, "runtime_gpu_mode = \"DedicatedOffload\"\n").unwrap();
        let mode = GpuManager::early_boot_lock(&root, &config_path, &mode_file, false);
        assert_eq!(mode, RuntimeGpuMode::DedicatedOffload);
        assert!(!sentinel.exists());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o666);
        assert_eq!(file_mode(&join_root(&root, "/dev/dri/renderD129")), 0o666);
        assert_eq!(fs::read_to_string(&mode_file).unwrap(), "dedicated\n");

        // Missing config file fails safe to IntegratedOnly.
        let missing = root.join("nonexistent.toml");
        let mode = GpuManager::early_boot_lock(&root, &missing, &mode_file, false);
        assert_eq!(mode, RuntimeGpuMode::IntegratedOnly);
        assert!(sentinel.exists());
        assert_eq!(file_mode(&join_root(&root, "/dev/nvidia0")), 0o600);

        let _ = fs::remove_dir_all(&root);
    }
}
