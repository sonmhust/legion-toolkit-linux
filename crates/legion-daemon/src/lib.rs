//! Background hardware control daemon library for LegionLinuxToolkit.
//!
//! Provides the Linux sysfs/hwmon/RAPL hardware backend, optional mock backend,
//! TOML configuration persistence, OS event listeners, JSON-line IPC server,
//! and stateful policy/automation runtime.

pub mod config_store;
pub mod gpu_manager;
pub mod hardware_probe;
pub mod ipc_server;
pub mod linux_backend;
#[cfg(target_os = "linux")]
pub mod linux_events;
#[cfg(any(feature = "mock", target_os = "windows"))]
pub mod mock_backend;
pub mod power_optimizer;
pub mod runtime;
pub(crate) mod sysfs;
