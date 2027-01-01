#[allow(dead_code)]
#[path = "../client.rs"]
mod client;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

use legion_core::{
    AcquireGpuLeaseParams, AcquireGpuLeaseResult, ReleaseGpuLeaseParams, RuntimeGpuMode,
    DEFAULT_GPU_MODE_FILE, IPC_METHOD_ACQUIRE_GPU_LEASE, IPC_METHOD_RELEASE_GPU_LEASE,
};

use crate::client::{resolve_socket_target, IpcClient, RpcCaller};

pub const ENV_GPU_MODE_FILE: &str = "LEGION_GPU_MODE_FILE";
pub const VULKAN_ICD_DIR: &str = "/usr/share/vulkan/icd.d";

pub const ENV_NV_PRIME_RENDER_OFFLOAD: &str = "__NV_PRIME_RENDER_OFFLOAD";
pub const ENV_GLX_VENDOR_LIBRARY_NAME: &str = "__GLX_VENDOR_LIBRARY_NAME";
pub const ENV_EGL_VENDOR_LIBRARY_FILENAMES: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
pub const ENV_VK_LAYER_NV_OPTIMUS: &str = "__VK_LAYER_NV_optimus";
pub const ENV_DRI_PRIME: &str = "DRI_PRIME";
pub const ENV_VK_ICD_FILENAMES: &str = "VK_ICD_FILENAMES";
const MESA_EGL_VENDOR_JSON: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";

pub const DRI_PRIME_DGPU_VALUE: &str = "pci-0000_01_00_0";

const USAGE: &str = "\
Usage: legion-gpu-run [--app-id <ID>] [--socket <PATH>] [--] <COMMAND> [ARGS...]

Launch a command respecting LegionLinuxToolkit's zero-leak runtime GPU mode:
  - integrated: Never contacts the dGPU; strips offload vars and pins Vulkan to Intel ICD.
  - hybrid:     Requests an on-demand dGPU lease from legion-toolkit-daemon; falls back to
                Intel iGPU if denied or unreachable, and releases the lease on exit.
  - dedicated:  Requests a dGPU lease and offloads to NVIDIA when granted.

Options:
  --app-id <ID>     Application ID sent when requesting a GPU lease (defaults to cli:<basename>)
  --socket <PATH>   Override daemon IPC socket path
  -h, --help        Show this help message
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuRunArgs {
    pub app_id: Option<String>,
    pub socket: Option<String>,
    pub command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvPlan {
    pub remove: Vec<&'static str>,
    pub set: Vec<(&'static str, String)>,
}

pub fn parse_args<I, S>(args: I) -> Result<Option<GpuRunArgs>, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut iter = args.into_iter().map(Into::into);
    let mut app_id = None;
    let mut socket = None;
    let mut command = Vec::new();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--" => {
                command.extend(iter);
                break;
            }
            "--app-id" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for --app-id".to_string())?;
                if val.trim().is_empty() {
                    return Err("--app-id must not be empty".to_string());
                }
                app_id = Some(val);
            }
            "--socket" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "missing value for --socket".to_string())?;
                if val.trim().is_empty() {
                    return Err("--socket must not be empty".to_string());
                }
                socket = Some(val);
            }
            s if s.starts_with("--app-id=") => {
                let val = s["--app-id=".len()..].to_string();
                if val.trim().is_empty() {
                    return Err("--app-id must not be empty".to_string());
                }
                app_id = Some(val);
            }
            s if s.starts_with("--socket=") => {
                let val = s["--socket=".len()..].to_string();
                if val.trim().is_empty() {
                    return Err("--socket must not be empty".to_string());
                }
                socket = Some(val);
            }
            s if s.starts_with('-') => {
                return Err(format!("unknown option '{s}'"));
            }
            _ => {
                command.push(arg);
                command.extend(iter);
                break;
            }
        }
    }

    if command.is_empty() {
        return Err("missing <COMMAND> to execute".to_string());
    }

    Ok(Some(GpuRunArgs {
        app_id,
        socket,
        command,
    }))
}

pub fn derive_app_id(explicit: Option<&str>, command: &str) -> String {
    if let Some(id) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return id.to_string();
    }
    let base = Path::new(command)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("app");
    format!("cli:{base}")
}

pub fn resolve_gpu_mode_file(env_override: Option<&str>) -> PathBuf {
    if let Some(val) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(val);
    }
    PathBuf::from(DEFAULT_GPU_MODE_FILE)
}

/// Parses a runtime GPU mode file string. Unknown/empty contents safely default to
/// `IntegratedOnly` so a corrupt file can never wake the dGPU.
pub fn parse_runtime_gpu_mode(raw: &str) -> RuntimeGpuMode {
    RuntimeGpuMode::from_slug(raw).unwrap_or(RuntimeGpuMode::IntegratedOnly)
}

/// Reads the runtime GPU mode file, defaulting safely to `IntegratedOnly` if missing or unreadable.
pub fn read_runtime_gpu_mode(path: &Path) -> RuntimeGpuMode {
    match std::fs::read_to_string(path) {
        Ok(content) => parse_runtime_gpu_mode(&content),
        Err(_) => RuntimeGpuMode::IntegratedOnly,
    }
}

/// Dynamically discovers Intel Vulkan ICD JSON manifests under `dir` (sorted deterministically).
pub fn discover_intel_vulkan_icds_in(dir: &Path) -> Vec<PathBuf> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("intel_icd") && name_str.ends_with(".json") {
            let path = entry.path();
            if path.is_file() {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn join_icd_paths(paths: &[PathBuf]) -> String {
    let sep = if cfg!(unix) { ":" } else { ";" };
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(sep)
}

/// Builds a strict zero-leak Intel iGPU environment plan.
pub fn build_igpu_env_plan(intel_icds: &[PathBuf]) -> EnvPlan {
    let mut remove = vec![
        ENV_NV_PRIME_RENDER_OFFLOAD,
        ENV_GLX_VENDOR_LIBRARY_NAME,
        ENV_VK_LAYER_NV_OPTIMUS,
        ENV_DRI_PRIME,
    ];
    let mut set = vec![(ENV_NV_PRIME_RENDER_OFFLOAD, "0".to_string())];

    if Path::new(MESA_EGL_VENDOR_JSON).is_file() {
        set.push((
            ENV_EGL_VENDOR_LIBRARY_FILENAMES,
            MESA_EGL_VENDOR_JSON.to_string(),
        ));
    } else {
        remove.push(ENV_EGL_VENDOR_LIBRARY_FILENAMES);
    }

    if intel_icds.is_empty() {
        remove.push(ENV_VK_ICD_FILENAMES);
    } else {
        set.push((ENV_VK_ICD_FILENAMES, join_icd_paths(intel_icds)));
    }

    EnvPlan { remove, set }
}

/// Builds the NVIDIA PRIME render offload environment plan (only used after lease grant).
pub fn build_dgpu_offload_env_plan() -> EnvPlan {
    EnvPlan {
        remove: vec![ENV_EGL_VENDOR_LIBRARY_FILENAMES],
        set: vec![
            (ENV_NV_PRIME_RENDER_OFFLOAD, "1".to_string()),
            (ENV_GLX_VENDOR_LIBRARY_NAME, "nvidia".to_string()),
            (ENV_VK_LAYER_NV_OPTIMUS, "NVIDIA_only".to_string()),
            (ENV_DRI_PRIME, DRI_PRIME_DGPU_VALUE.to_string()),
        ],
    }
}

/// Selects the child environment plan based on runtime GPU mode and lease outcome.
pub fn plan_execution_env(
    mode: RuntimeGpuMode,
    lease_granted: bool,
    intel_icds: &[PathBuf],
) -> EnvPlan {
    match (mode, lease_granted) {
        (RuntimeGpuMode::Hybrid | RuntimeGpuMode::DedicatedOffload, true) => {
            build_dgpu_offload_env_plan()
        }
        _ => build_igpu_env_plan(intel_icds),
    }
}

pub fn apply_env_plan(cmd: &mut Command, plan: &EnvPlan) {
    for key in &plan.remove {
        cmd.env_remove(key);
    }
    for (key, value) in &plan.set {
        cmd.env(key, value);
    }
}

fn exit_status_code(status: ExitStatus) -> u8 {
    if let Some(code) = status.code() {
        return code.clamp(0, 255) as u8;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return (128 + sig).clamp(1, 255) as u8;
        }
    }
    1
}

struct LeaseGuard<C: RpcCaller> {
    client: C,
    lease_id: Option<String>,
}

impl<C: RpcCaller> LeaseGuard<C> {
    fn release(&mut self) {
        if let Some(lease_id) = self.lease_id.take() {
            let params = ReleaseGpuLeaseParams { lease_id };
            if let Ok(params_val) = serde_json::to_value(&params) {
                if let Err(err) = self.client.call(IPC_METHOD_RELEASE_GPU_LEASE, params_val) {
                    eprintln!("legion-gpu-run: warning: failed to release GPU lease: {err}");
                }
            }
        }
    }
}

impl<C: RpcCaller> Drop for LeaseGuard<C> {
    fn drop(&mut self) {
        self.release();
    }
}

fn run_command_with_env<C, F>(
    mode: RuntimeGpuMode,
    app_id: &str,
    command_args: &[String],
    intel_icds: &[PathBuf],
    client_factory: F,
) -> Result<u8, String>
where
    C: RpcCaller,
    F: FnOnce() -> C,
{
    let mut lease_guard: Option<LeaseGuard<C>> = None;
    let mut lease_granted = false;

    if matches!(
        mode,
        RuntimeGpuMode::Hybrid | RuntimeGpuMode::DedicatedOffload
    ) {
        let mut rpc = client_factory();
        let params = AcquireGpuLeaseParams {
            app_id: app_id.to_string(),
            pid: std::process::id(),
        };
        let params_val =
            serde_json::to_value(&params).map_err(|err| format!("serialize error: {err}"))?;
        match rpc.call_typed::<AcquireGpuLeaseResult>(IPC_METHOD_ACQUIRE_GPU_LEASE, params_val) {
            Ok(resp) if resp.granted => {
                lease_granted = true;
                let lease_id = resp.lease.map(|l| l.lease_id);
                if lease_id.is_some() {
                    lease_guard = Some(LeaseGuard {
                        client: rpc,
                        lease_id,
                    });
                }
            }
            Ok(resp) => {
                let reason = resp
                    .reason
                    .unwrap_or_else(|| "lease denied by daemon policy".to_string());
                eprintln!("legion-gpu-run: dGPU lease denied for '{app_id}' ({reason}); running on Intel iGPU");
            }
            Err(err) => {
                eprintln!(
                    "legion-gpu-run: cannot acquire dGPU lease ({err}); falling back to Intel iGPU"
                );
            }
        }
    }

    let plan = plan_execution_env(mode, lease_granted, intel_icds);
    let mut cmd = Command::new(&command_args[0]);
    if command_args.len() > 1 {
        cmd.args(&command_args[1..]);
    }
    apply_env_plan(&mut cmd, &plan);

    let spawn_result = cmd.status();
    if let Some(mut guard) = lease_guard {
        guard.release();
    }

    match spawn_result {
        Ok(status) => Ok(exit_status_code(status)),
        Err(err) => Err(format!("failed to execute '{}': {err}", command_args[0])),
    }
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("legion-gpu-run: {err}\n");
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let mode_file = resolve_gpu_mode_file(std::env::var(ENV_GPU_MODE_FILE).ok().as_deref());
    let mode = read_runtime_gpu_mode(&mode_file);
    let intel_icds = discover_intel_vulkan_icds_in(Path::new(VULKAN_ICD_DIR));
    let app_id = derive_app_id(args.app_id.as_deref(), &args.command[0]);
    let socket = args.socket.clone();

    match run_command_with_env(mode, &app_id, &args.command, &intel_icds, || {
        IpcClient::new(resolve_socket_target(socket.as_deref()))
    }) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("legion-gpu-run: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use legion_core::GpuLeaseInfo;

    use crate::client::CliError;

    struct MockRpc {
        calls: Rc<RefCell<Vec<(String, serde_json::Value)>>>,
        responses: VecDeque<Result<serde_json::Value, CliError>>,
    }

    impl RpcCaller for MockRpc {
        fn call(
            &mut self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, CliError> {
            self.calls.borrow_mut().push((method.to_string(), params));
            self.responses
                .pop_front()
                .expect("unexpected extra RPC call in test")
        }
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "legion-gpu-run-{prefix}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parse_args_handles_options_separator_and_child_flags() {
        let args = parse_args(["--app-id", "blender", "--socket", "/tmp/x.sock", "blender", "--help"])
            .unwrap()
            .unwrap();
        assert_eq!(args.app_id.as_deref(), Some("blender"));
        assert_eq!(args.socket.as_deref(), Some("/tmp/x.sock"));
        assert_eq!(args.command, vec!["blender", "--help"]);

        let args = parse_args(["--app-id=steam", "--", "steam", "-silent"])
            .unwrap()
            .unwrap();
        assert_eq!(args.app_id.as_deref(), Some("steam"));
        assert_eq!(args.socket, None);
        assert_eq!(args.command, vec!["steam", "-silent"]);

        assert_eq!(parse_args(["--help"]).unwrap(), None);
        assert!(parse_args([] as [&str; 0]).is_err());
        assert!(parse_args(["--app-id"]).is_err());
        assert!(parse_args(["--unknown", "echo"]).is_err());
    }

    #[test]
    fn derive_app_id_uses_explicit_or_cli_basename() {
        assert_eq!(derive_app_id(Some("blender"), "/usr/bin/blender"), "blender");
        assert_eq!(derive_app_id(None, "/usr/bin/glxinfo"), "cli:glxinfo");
        assert_eq!(derive_app_id(Some("  "), "vkcube"), "cli:vkcube");
    }

    #[test]
    fn mode_file_parsing_defaults_safely_to_integrated() {
        assert_eq!(
            parse_runtime_gpu_mode("integrated\n"),
            RuntimeGpuMode::IntegratedOnly
        );
        assert_eq!(parse_runtime_gpu_mode("hybrid\n"), RuntimeGpuMode::Hybrid);
        assert_eq!(
            parse_runtime_gpu_mode("dedicated\n"),
            RuntimeGpuMode::DedicatedOffload
        );
        assert_eq!(
            parse_runtime_gpu_mode("corrupt-value"),
            RuntimeGpuMode::IntegratedOnly
        );
        assert_eq!(parse_runtime_gpu_mode(""), RuntimeGpuMode::IntegratedOnly);

        let missing = PathBuf::from("/nonexistent/legion-linux-toolkit/gpu-mode");
        assert_eq!(read_runtime_gpu_mode(&missing), RuntimeGpuMode::IntegratedOnly);
    }

    #[test]
    fn discover_intel_vulkan_icds_filters_and_sorts() {
        let dir = temp_dir("icd");
        std::fs::write(dir.join("intel_icd.x86_64.json"), "{}").unwrap();
        std::fs::write(dir.join("intel_icd.i686.json"), "{}").unwrap();
        std::fs::write(dir.join("nvidia_icd.json"), "{}").unwrap();
        std::fs::write(dir.join("radeon_icd.x86_64.json"), "{}").unwrap();
        std::fs::write(dir.join("intel_icd_notes.txt"), "ignore").unwrap();

        let icds = discover_intel_vulkan_icds_in(&dir);
        assert_eq!(
            icds,
            vec![
                dir.join("intel_icd.i686.json"),
                dir.join("intel_icd.x86_64.json"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_plan_integrated_strips_offload_and_pins_intel_icd() {
        let icds = vec![PathBuf::from("/usr/share/vulkan/icd.d/intel_icd.x86_64.json")];
        let plan = plan_execution_env(RuntimeGpuMode::IntegratedOnly, true, &icds);
        assert!(plan.remove.contains(&ENV_NV_PRIME_RENDER_OFFLOAD));
        assert!(plan.remove.contains(&ENV_GLX_VENDOR_LIBRARY_NAME));
        assert!(plan.remove.contains(&ENV_VK_LAYER_NV_OPTIMUS));
        assert!(plan.remove.contains(&ENV_DRI_PRIME));
        assert!(plan
            .set
            .contains(&(ENV_NV_PRIME_RENDER_OFFLOAD, "0".to_string())));
        assert!(plan.set.contains(&(
            ENV_VK_ICD_FILENAMES,
            "/usr/share/vulkan/icd.d/intel_icd.x86_64.json".to_string()
        )));

        // When no Intel ICD exists, VK_ICD_FILENAMES is stripped to avoid leaking NVIDIA ICD.
        let plan_empty = plan_execution_env(RuntimeGpuMode::IntegratedOnly, false, &[]);
        assert!(plan_empty.remove.contains(&ENV_VK_ICD_FILENAMES));
        assert!(plan_empty
            .set
            .contains(&(ENV_NV_PRIME_RENDER_OFFLOAD, "0".to_string())));
    }

    #[test]
    fn env_plan_hybrid_and_dedicated_respect_lease_grant() {
        let icds = vec![PathBuf::from("/usr/share/vulkan/icd.d/intel_icd.x86_64.json")];

        for mode in [RuntimeGpuMode::Hybrid, RuntimeGpuMode::DedicatedOffload] {
            let granted = plan_execution_env(mode, true, &icds);
            assert_eq!(granted.remove, vec![ENV_EGL_VENDOR_LIBRARY_FILENAMES]);
            assert!(granted
                .set
                .contains(&(ENV_NV_PRIME_RENDER_OFFLOAD, "1".to_string())));
            assert!(granted
                .set
                .contains(&(ENV_GLX_VENDOR_LIBRARY_NAME, "nvidia".to_string())));
            assert!(granted
                .set
                .contains(&(ENV_VK_LAYER_NV_OPTIMUS, "NVIDIA_only".to_string())));
            assert!(granted
                .set
                .contains(&(ENV_DRI_PRIME, DRI_PRIME_DGPU_VALUE.to_string())));

            let denied = plan_execution_env(mode, false, &icds);
            assert!(denied
                .set
                .contains(&(ENV_NV_PRIME_RENDER_OFFLOAD, "0".to_string())));
            assert!(denied.remove.contains(&ENV_GLX_VENDOR_LIBRARY_NAME));
            assert!(denied.remove.contains(&ENV_VK_LAYER_NV_OPTIMUS));
            assert!(denied.remove.contains(&ENV_DRI_PRIME));
            assert!(denied.set.contains(&(
                ENV_VK_ICD_FILENAMES,
                "/usr/share/vulkan/icd.d/intel_icd.x86_64.json".to_string()
            )));
        }
    }

    #[test]
    fn integrated_mode_never_contacts_daemon() {
        let mut contacted = false;
        let cmd = vec!["true".to_string()];
        let code = run_command_with_env(
            RuntimeGpuMode::IntegratedOnly,
            "blender",
            &cmd,
            &[],
            || {
                contacted = true;
                MockRpc {
                    calls: Rc::new(RefCell::new(Vec::new())),
                    responses: VecDeque::new(),
                }
            },
        )
        .expect("true should succeed");
        assert_eq!(code, 0);
        assert!(!contacted, "integrated mode must NEVER contact daemon");
    }

    #[test]
    fn hybrid_granted_acquires_and_releases_lease() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let acquire_resp = AcquireGpuLeaseResult {
            granted: true,
            mode: RuntimeGpuMode::Hybrid,
            lease: Some(GpuLeaseInfo {
                lease_id: "lease-42".to_string(),
                app_id: "cli:true".to_string(),
                pid: 123,
                acquired_at_ms: 999,
            }),
            reason: None,
        };
        let calls_clone = Rc::clone(&calls);
        let cmd = vec!["true".to_string()];
        let code = run_command_with_env(
            RuntimeGpuMode::Hybrid,
            "cli:true",
            &cmd,
            &[],
            move || MockRpc {
                calls: calls_clone,
                responses: VecDeque::from([
                    Ok(serde_json::to_value(acquire_resp).unwrap()),
                    Ok(serde_json::json!({ "released": true })),
                ]),
            },
        )
        .expect("hybrid run should succeed");
        assert_eq!(code, 0);

        let recorded = calls.borrow();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, IPC_METHOD_ACQUIRE_GPU_LEASE);
        assert_eq!(recorded[0].1["app_id"], "cli:true");
        assert_eq!(recorded[1].0, IPC_METHOD_RELEASE_GPU_LEASE);
        assert_eq!(recorded[1].1["lease_id"], "lease-42");
    }

    #[test]
    fn hybrid_denied_and_unreachable_fall_back_without_release() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let deny_resp = AcquireGpuLeaseResult {
            granted: false,
            mode: RuntimeGpuMode::Hybrid,
            lease: None,
            reason: Some("app not enabled".to_string()),
        };
        let calls_clone = Rc::clone(&calls);
        let cmd = vec!["true".to_string()];
        let code = run_command_with_env(RuntimeGpuMode::Hybrid, "firefox", &cmd, &[], move || {
            MockRpc {
                calls: calls_clone,
                responses: VecDeque::from([Ok(serde_json::to_value(deny_resp).unwrap())]),
            }
        })
        .expect("fallback should succeed");
        assert_eq!(code, 0);
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(calls.borrow()[0].0, IPC_METHOD_ACQUIRE_GPU_LEASE);

        let calls2 = Rc::new(RefCell::new(Vec::new()));
        let calls2_clone = Rc::clone(&calls2);
        let code2 = run_command_with_env(RuntimeGpuMode::Hybrid, "firefox", &cmd, &[], move || {
            MockRpc {
                calls: calls2_clone,
                responses: VecDeque::from([Err(CliError::Connection {
                    target: "/run/missing.sock".to_string(),
                    source: std::io::Error::new(std::io::ErrorKind::NotFound, "missing"),
                })]),
            }
        })
        .expect("unreachable fallback should succeed");
        assert_eq!(code2, 0);
        assert_eq!(calls2.borrow().len(), 1);
    }

    #[test]
    fn hybrid_releases_lease_even_when_spawn_fails() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let acquire_resp = AcquireGpuLeaseResult {
            granted: true,
            mode: RuntimeGpuMode::DedicatedOffload,
            lease: Some(GpuLeaseInfo {
                lease_id: "lease-fail".to_string(),
                app_id: "cli:missing".to_string(),
                pid: 1,
                acquired_at_ms: 1,
            }),
            reason: None,
        };
        let calls_clone = Rc::clone(&calls);
        let cmd = vec!["/nonexistent/legion-gpu-run-binary-xyz".to_string()];
        let err = run_command_with_env(
            RuntimeGpuMode::DedicatedOffload,
            "cli:missing",
            &cmd,
            &[],
            move || MockRpc {
                calls: calls_clone,
                responses: VecDeque::from([
                    Ok(serde_json::to_value(acquire_resp).unwrap()),
                    Ok(serde_json::json!({ "released": true })),
                ]),
            },
        )
        .unwrap_err();
        assert!(err.contains("failed to execute"));

        let recorded = calls.borrow();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, IPC_METHOD_ACQUIRE_GPU_LEASE);
        assert_eq!(recorded[1].0, IPC_METHOD_RELEASE_GPU_LEASE);
        assert_eq!(recorded[1].1["lease_id"], "lease-fail");
    }
}
