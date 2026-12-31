use std::io::Read;
use std::path::Path;
use std::process::{Command as ProcessCommand, ExitCode, ExitStatus};

use legion_core::{
    AppConfig, AutomationRunOutcome, BuildBoostResult, CommandOutcome, DeactivateDgpuResult,
    DeviceState, DgpuPowerState, DiagnosticsBundle, ExportConfigResult, GpuAppProfile,
    HardwareProfileResult, HelloInfo, ImportConfigParams, ImportConfigResult, PolicyWarning,
    QuickActionRunOutcome, RunQuickActionParams, RuntimeGpuModeResult, SetBuildBoostParams,
    SetGpuAppsParams, SetRuntimeGpuModeParams, IPC_METHOD_APPLY_POWER_OPTIMIZER,
    IPC_METHOD_DEACTIVATE_DGPU, IPC_METHOD_EXPORT_CONFIG, IPC_METHOD_GET_DIAGNOSTICS,
    IPC_METHOD_GET_HARDWARE_PROFILE, IPC_METHOD_IMPORT_CONFIG, IPC_METHOD_LIST_GPU_APPS,
    IPC_METHOD_REPROBE_HARDWARE, IPC_METHOD_RUN_QUICK_ACTION, IPC_METHOD_SET_BUILD_BOOST,
    IPC_METHOD_SET_GPU_APPS, IPC_METHOD_SET_RUNTIME_GPU_MODE,
};

use crate::cli::{
    gpu_mode_slug, kbd_light_slug, next_cycle_kbd_light, next_cycle_power_mode, power_mode_slug,
    preset_slug, toggle_slug, Command, ConfigCommand, GpuAction, GpuAppsAction, KbdLightAction,
    PowerModeAction, PowerOptimizerAction, PresetAction, QuickActionCommand, RuleCommand,
    ToggleAction, ToggleValue,
};
use crate::client::{CliError, RpcCaller};
use crate::format::{
    dgpu_state_label, format_diagnostics, format_gpu_apps, format_gpu_status,
    format_hardware_profile, format_policy_warning, format_power_optimizer_status, format_presets,
    format_quick_actions, format_rules, format_runtime_gpu_mode_result, format_status,
    format_toggles,
};

fn print_warnings(warnings: &[PolicyWarning]) {
    for warning in warnings {
        eprintln!("warning: {}", format_policy_warning(warning));
    }
}

fn fetch_hello<C: RpcCaller>(client: &mut C) -> Result<HelloInfo, CliError> {
    client.call_typed("hello", serde_json::json!({}))
}

fn fetch_state<C: RpcCaller>(client: &mut C) -> Result<DeviceState, CliError> {
    client.call_typed("get_state", serde_json::json!({}))
}

fn fetch_config<C: RpcCaller>(client: &mut C) -> Result<AppConfig, CliError> {
    client.call_typed("get_config", serde_json::json!({}))
}

fn set_power_mode<C: RpcCaller>(
    client: &mut C,
    mode: legion_core::PowerMode,
) -> Result<CommandOutcome, CliError> {
    client.call_typed("set_power_mode", serde_json::json!({ "mode": mode }))
}

fn format_deactivate_dgpu_result(result: &DeactivateDgpuResult) -> String {
    let state_label = dgpu_state_label(result.dgpu_status.state);
    if result.terminated_pids.is_empty() {
        match result.dgpu_status.state {
            DgpuPowerState::Suspended
            | DgpuPowerState::PoweredOff
            | DgpuPowerState::NotPresent => {
                format!("dGPU powered off / suspended (state: {state_label}).")
            }
            DgpuPowerState::Active => format!(
                "dGPU is still active (no processes terminated; state: {state_label})."
            ),
        }
    } else {
        let pids: Vec<String> = result
            .terminated_pids
            .iter()
            .map(ToString::to_string)
            .collect();
        match result.dgpu_status.state {
            DgpuPowerState::Suspended
            | DgpuPowerState::PoweredOff
            | DgpuPowerState::NotPresent => format!(
                "Terminated dGPU PIDs [{}] — dGPU powered off / suspended (state: {state_label}).",
                pids.join(", ")
            ),
            DgpuPowerState::Active => format!(
                "Terminated dGPU PIDs [{}] (dGPU state: {state_label}).",
                pids.join(", ")
            ),
        }
    }
}

fn execute_status<C: RpcCaller>(json: bool, client: &mut C) -> Result<(), CliError> {
    let state = fetch_state(client)?;
    if json {
        let pretty = serde_json::to_string_pretty(&state)
            .map_err(|err| CliError::Protocol(format!("JSON format error: {err}")))?;
        println!("{pretty}");
    } else {
        print!("{}", format_status(&state));
    }
    Ok(())
}

fn execute_power_mode<C: RpcCaller>(
    action: &PowerModeAction,
    client: &mut C,
) -> Result<(), CliError> {
    match action {
        PowerModeAction::Get => {
            let state = fetch_state(client)?;
            println!("{}", power_mode_slug(state.telemetry.power_mode));
            Ok(())
        }
        PowerModeAction::Set { mode } => {
            let target: legion_core::PowerMode = (*mode).into();
            let outcome = set_power_mode(client, target)?;
            print_warnings(&outcome.warnings);
            println!("{}", power_mode_slug(outcome.state.telemetry.power_mode));
            Ok(())
        }
        PowerModeAction::Cycle => {
            let state = fetch_state(client)?;
            let current = state.telemetry.power_mode;
            let next = next_cycle_power_mode(current);
            match set_power_mode(client, next) {
                Ok(outcome) => {
                    print_warnings(&outcome.warnings);
                    println!("{}", power_mode_slug(outcome.state.telemetry.power_mode));
                    Ok(())
                }
                Err(CliError::Daemon { ref code, .. })
                    if matches!(
                        code.as_str(),
                        "BlockedOnBattery"
                            | "BlockedPerformanceOnBattery"
                            | "BlockedOnLowWattage"
                    ) =>
                {
                    let fallback = next_cycle_power_mode(next);
                    if fallback == current {
                        eprintln!(
                            "note: {} mode blocked ({code}); staying on {}",
                            power_mode_slug(next),
                            power_mode_slug(current)
                        );
                        println!("{}", power_mode_slug(current));
                        return Ok(());
                    }
                    eprintln!(
                        "note: {} mode blocked ({code}); cycling to {}",
                        power_mode_slug(next),
                        power_mode_slug(fallback)
                    );
                    let outcome = set_power_mode(client, fallback)?;
                    print_warnings(&outcome.warnings);
                    println!("{}", power_mode_slug(outcome.state.telemetry.power_mode));
                    Ok(())
                }
                Err(err) => Err(err),
            }
        }
    }
}

fn execute_preset<C: RpcCaller>(action: &PresetAction, client: &mut C) -> Result<(), CliError> {
    match action {
        PresetAction::List => {
            let config = fetch_config(client)?;
            let state = fetch_state(client)?;
            print!("{}", format_presets(&config.presets, state.active_preset));
            Ok(())
        }
        PresetAction::Apply { preset } => {
            let outcome: CommandOutcome = client.call_typed(
                "apply_preset",
                serde_json::json!({ "preset_id": preset }),
            )?;
            print_warnings(&outcome.warnings);
            let active = preset_slug(outcome.state.active_preset.unwrap_or(*preset));
            println!(
                "Applied preset '{active}' (mode: {})",
                power_mode_slug(outcome.state.telemetry.power_mode)
            );
            Ok(())
        }
    }
}

fn execute_toggle<C: RpcCaller>(action: &ToggleAction, client: &mut C) -> Result<(), CliError> {
    match action {
        ToggleAction::List => {
            let hello = fetch_hello(client)?;
            let state = fetch_state(client)?;
            print!("{}", format_toggles(&state.toggles, &hello.capabilities));
            Ok(())
        }
        ToggleAction::Get { name } => {
            let hello = fetch_hello(client)?;
            if !hello.capabilities.supports_toggle(*name) {
                return Err(CliError::Unsupported(format!(
                    "toggle '{}' is not supported by this hardware",
                    toggle_slug(*name)
                )));
            }
            let state = fetch_state(client)?;
            println!("{}", if state.toggles.get(*name) { "on" } else { "off" });
            Ok(())
        }
        ToggleAction::Set { name, value } => {
            let hello = fetch_hello(client)?;
            if !hello.capabilities.supports_toggle(*name) {
                return Err(CliError::Unsupported(format!(
                    "toggle '{}' is not supported by this hardware",
                    toggle_slug(*name)
                )));
            }
            let target_on = match value {
                ToggleValue::On => true,
                ToggleValue::Off => false,
                ToggleValue::Toggle => {
                    let state = fetch_state(client)?;
                    !state.toggles.get(*name)
                }
            };
            let outcome: CommandOutcome = client.call_typed(
                "set_toggle",
                serde_json::json!({ "toggle": name, "on": target_on }),
            )?;
            print_warnings(&outcome.warnings);
            println!(
                "{}: {}",
                toggle_slug(*name),
                if outcome.state.toggles.get(*name) {
                    "on"
                } else {
                    "off"
                }
            );
            Ok(())
        }
    }
}

fn execute_kbd_light<C: RpcCaller>(
    action: &KbdLightAction,
    client: &mut C,
) -> Result<(), CliError> {
    let hello = fetch_hello(client)?;
    if !hello.capabilities.keyboard_backlight {
        return Err(CliError::Unsupported(
            "keyboard backlight is not supported by this hardware".to_string(),
        ));
    }

    match action {
        KbdLightAction::Get => {
            let state = fetch_state(client)?;
            println!("{}", kbd_light_slug(state.keyboard_backlight));
            Ok(())
        }
        KbdLightAction::Set { level } => {
            let target: legion_core::KeyboardBacklight = (*level).into();
            let outcome: CommandOutcome = client.call_typed(
                "set_keyboard_backlight",
                serde_json::json!({ "level": target }),
            )?;
            print_warnings(&outcome.warnings);
            println!("{}", kbd_light_slug(outcome.state.keyboard_backlight));
            Ok(())
        }
        KbdLightAction::Cycle => {
            let state = fetch_state(client)?;
            let next = next_cycle_kbd_light(state.keyboard_backlight);
            let outcome: CommandOutcome = client.call_typed(
                "set_keyboard_backlight",
                serde_json::json!({ "level": next }),
            )?;
            print_warnings(&outcome.warnings);
            println!("{}", kbd_light_slug(outcome.state.keyboard_backlight));
            Ok(())
        }
    }
}

fn fetch_gpu_apps<C: RpcCaller>(client: &mut C) -> Result<Vec<GpuAppProfile>, CliError> {
    client.call_typed(IPC_METHOD_LIST_GPU_APPS, serde_json::json!({}))
}

fn save_gpu_apps<C: RpcCaller>(
    client: &mut C,
    apps: Vec<GpuAppProfile>,
) -> Result<Vec<GpuAppProfile>, CliError> {
    let params = SetGpuAppsParams { apps };
    let params_val = serde_json::to_value(&params)
        .map_err(|err| CliError::Protocol(format!("serialize error: {err}")))?;
    client.call_typed(IPC_METHOD_SET_GPU_APPS, params_val)
}

fn upsert_enable_gpu_app(
    apps: &mut Vec<GpuAppProfile>,
    app_id: String,
    name: Option<String>,
    exec: Option<String>,
) {
    if let Some(existing) = apps.iter_mut().find(|a| a.app_id == app_id) {
        existing.enabled = true;
        if let Some(new_name) = name {
            existing.name = new_name;
        }
        if let Some(new_exec) = exec {
            existing.exec_preview = new_exec.clone();
            existing.custom_binary = Some(new_exec);
        }
    } else {
        let display_name = name.unwrap_or_else(|| app_id.clone());
        let exec_preview = exec.clone().unwrap_or_default();
        apps.push(GpuAppProfile {
            app_id,
            name: display_name,
            exec_preview,
            desktop_file: None,
            custom_binary: exec,
            enabled: true,
        });
    }
}

fn execute_gpu_apps<C: RpcCaller>(action: GpuAppsAction, client: &mut C) -> Result<(), CliError> {
    match action {
        GpuAppsAction::List => {
            let apps = fetch_gpu_apps(client)?;
            print!("{}", format_gpu_apps(&apps));
            Ok(())
        }
        GpuAppsAction::Enable { app_id, name, exec } => {
            let mut apps = fetch_gpu_apps(client)?;
            upsert_enable_gpu_app(&mut apps, app_id.clone(), name, exec);
            save_gpu_apps(client, apps)?;
            println!("Enabled GPU offload for app '{app_id}'.");
            Ok(())
        }
        GpuAppsAction::Disable { app_id } => {
            let mut apps = fetch_gpu_apps(client)?;
            let Some(existing) = apps.iter_mut().find(|a| a.app_id == app_id) else {
                return Err(CliError::ConfigFile(format!(
                    "GPU app profile '{app_id}' not found"
                )));
            };
            existing.enabled = false;
            save_gpu_apps(client, apps)?;
            println!("Disabled GPU offload for app '{app_id}'.");
            Ok(())
        }
    }
}

fn execute_gpu<C: RpcCaller>(action: GpuAction, client: &mut C) -> Result<(), CliError> {
    match action {
        GpuAction::Status => {
            let hello = fetch_hello(client)?;
            let state = fetch_state(client)?;
            print!("{}", format_gpu_status(&state, &hello.capabilities));
            Ok(())
        }
        GpuAction::Mode { mode } => {
            let hello = fetch_hello(client)?;
            if !hello.capabilities.gpu_mode {
                return Err(CliError::Unsupported(
                    "GPU working mode switching is not supported by this hardware".to_string(),
                ));
            }
            let outcome: CommandOutcome =
                client.call_typed("set_gpu_mode", serde_json::json!({ "mode": mode }))?;
            print_warnings(&outcome.warnings);
            println!(
                "GPU mode set to '{}' (reboot required to take effect)",
                gpu_mode_slug(outcome.state.gpu_mode)
            );
            Ok(())
        }
        GpuAction::RuntimeMode { mode } => {
            let params = SetRuntimeGpuModeParams { mode };
            let params_val = serde_json::to_value(&params)
                .map_err(|err| CliError::Protocol(format!("serialize error: {err}")))?;
            let result: RuntimeGpuModeResult =
                client.call_typed(IPC_METHOD_SET_RUNTIME_GPU_MODE, params_val)?;
            print!("{}", format_runtime_gpu_mode_result(&result));
            Ok(())
        }
        GpuAction::Apps { action } => execute_gpu_apps(action, client),
        GpuAction::Deactivate => {
            let result: DeactivateDgpuResult =
                client.call_typed(IPC_METHOD_DEACTIVATE_DGPU, serde_json::json!({}))?;
            println!("{}", format_deactivate_dgpu_result(&result));
            Ok(())
        }
    }
}

fn execute_quick_action<C: RpcCaller>(
    action: QuickActionCommand,
    client: &mut C,
) -> Result<(), CliError> {
    match action {
        QuickActionCommand::List => {
            let config = fetch_config(client)?;
            print!("{}", format_quick_actions(&config.quick_actions));
            Ok(())
        }
        QuickActionCommand::Run { id } => {
            let params = RunQuickActionParams { id };
            let params_val = serde_json::to_value(&params)
                .map_err(|err| CliError::Protocol(format!("serialize error: {err}")))?;
            let outcome: QuickActionRunOutcome =
                client.call_typed(IPC_METHOD_RUN_QUICK_ACTION, params_val)?;
            for w in &outcome.warnings {
                eprintln!("warning: {w}");
            }
            println!(
                "Quick action '{}': applied {} step(s), skipped {} step(s)",
                outcome.quick_action_id, outcome.applied_steps, outcome.skipped_steps
            );
            Ok(())
        }
    }
}

fn execute_rule<C: RpcCaller>(action: RuleCommand, client: &mut C) -> Result<(), CliError> {
    match action {
        RuleCommand::List => {
            let config = fetch_config(client)?;
            print!("{}", format_rules(&config));
            Ok(())
        }
        RuleCommand::Run { id } => {
            let outcome: AutomationRunOutcome = client.call_typed(
                "run_automation_rule",
                serde_json::json!({ "rule_id": id }),
            )?;
            for w in &outcome.warnings {
                eprintln!("warning: {w}");
            }
            println!(
                "Rule '{}': applied {} step(s), skipped {} step(s)",
                outcome.rule_id, outcome.applied_steps, outcome.skipped_steps
            );
            Ok(())
        }
    }
}

fn execute_diagnostics<C: RpcCaller>(json: bool, client: &mut C) -> Result<(), CliError> {
    let bundle: DiagnosticsBundle =
        client.call_typed(IPC_METHOD_GET_DIAGNOSTICS, serde_json::json!({}))?;
    if json {
        let pretty = serde_json::to_string_pretty(&bundle)
            .map_err(|err| CliError::Protocol(format!("JSON format error: {err}")))?;
        println!("{pretty}");
    } else {
        print!("{}", format_diagnostics(&bundle));
    }
    Ok(())
}

fn execute_config<C: RpcCaller>(action: ConfigCommand, client: &mut C) -> Result<(), CliError> {
    match action {
        ConfigCommand::Export => {
            let result: ExportConfigResult =
                client.call_typed(IPC_METHOD_EXPORT_CONFIG, serde_json::json!({}))?;
            print!("{}", result.content);
            if !result.content.ends_with('\n') {
                println!();
            }
            Ok(())
        }
        ConfigCommand::Import { file } => {
            let content = if file == Path::new("-") {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|err| CliError::ConfigFile(format!("failed to read stdin: {err}")))?;
                buf
            } else {
                std::fs::read_to_string(&file).map_err(|err| {
                    CliError::ConfigFile(format!(
                        "failed to read config file '{}': {err}",
                        file.display()
                    ))
                })?
            };

            let params = ImportConfigParams { content };
            let params_val = serde_json::to_value(&params)
                .map_err(|err| CliError::Protocol(format!("serialize error: {err}")))?;
            let _result: ImportConfigResult =
                client.call_typed(IPC_METHOD_IMPORT_CONFIG, params_val)?;
            if file == Path::new("-") {
                println!("Imported configuration from stdin.");
            } else {
                println!("Imported configuration from '{}'.", file.display());
            }
            Ok(())
        }
    }
}

fn execute_power_optimizer<C: RpcCaller>(
    action: PowerOptimizerAction,
    client: &mut C,
) -> Result<(), CliError> {
    match action {
        PowerOptimizerAction::Status => {
            let config = fetch_config(client)?;
            let state = fetch_state(client)?;
            print!("{}", format_power_optimizer_status(&config.power_optimizer, &state));
            Ok(())
        }
        PowerOptimizerAction::Apply => {
            let outcome: CommandOutcome =
                client.call_typed(IPC_METHOD_APPLY_POWER_OPTIMIZER, serde_json::json!({}))?;
            print_warnings(&outcome.warnings);
            println!("Applied power optimizer tuning.");
            Ok(())
        }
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

fn build_boost_command(command: &[String]) -> ProcessCommand {
    #[cfg(unix)]
    {
        let mut cmd = ProcessCommand::new("nice");
        cmd.args(["-n", "19", "ionice", "-c", "3"]);
        cmd.args(command);
        cmd
    }
    #[cfg(not(unix))]
    {
        let mut cmd = ProcessCommand::new(&command[0]);
        if command.len() > 1 {
            cmd.args(&command[1..]);
        }
        cmd
    }
}

fn set_build_boost<C: RpcCaller>(
    client: &mut C,
    active: bool,
    duration_secs: Option<u64>,
) -> Result<BuildBoostResult, CliError> {
    let params = SetBuildBoostParams {
        active,
        duration_secs,
    };
    let params_val = serde_json::to_value(&params)
        .map_err(|err| CliError::Protocol(format!("serialize error: {err}")))?;
    client.call_typed(IPC_METHOD_SET_BUILD_BOOST, params_val)
}

fn execute_boost<C: RpcCaller>(
    duration_secs: Option<u64>,
    command: Vec<String>,
    client: &mut C,
) -> Result<ExitCode, CliError> {
    let start_res = set_build_boost(client, true, duration_secs)?;
    eprintln!(
        "Build boost active (battery max perf: {}%)",
        start_res.battery_max_perf_pct
    );

    let mut cmd = build_boost_command(&command);
    let run_result = cmd.status();

    // Always deactivate build boost on exit, even if spawn fails or command exits non-zero.
    if let Err(err) = set_build_boost(client, false, None) {
        eprintln!("warning: failed to deactivate build boost: {err}");
    }

    match run_result {
        Ok(status) => Ok(ExitCode::from(exit_status_code(status))),
        Err(err) => Err(CliError::ConfigFile(format!(
            "failed to run boosted command '{}': {err}",
            command[0]
        ))),
    }
}

fn execute_hardware_probe<C: RpcCaller>(
    reprobe: bool,
    json: bool,
    client: &mut C,
) -> Result<(), CliError> {
    let method = if reprobe {
        IPC_METHOD_REPROBE_HARDWARE
    } else {
        IPC_METHOD_GET_HARDWARE_PROFILE
    };
    let result: HardwareProfileResult = client.call_typed(method, serde_json::json!({}))?;
    if json {
        let pretty = serde_json::to_string_pretty(&result.profile)
            .map_err(|err| CliError::Protocol(format!("JSON format error: {err}")))?;
        println!("{pretty}");
    } else {
        print!("{}", format_hardware_profile(&result.profile));
    }
    Ok(())
}

pub fn execute<C: RpcCaller>(command: Command, client: &mut C) -> Result<ExitCode, CliError> {
    match command {
        Command::Status { json } => execute_status(json, client).map(|()| ExitCode::SUCCESS),
        Command::PowerMode { action } => {
            execute_power_mode(&action, client).map(|()| ExitCode::SUCCESS)
        }
        Command::Preset { action } => execute_preset(&action, client).map(|()| ExitCode::SUCCESS),
        Command::Toggle { action } => execute_toggle(&action, client).map(|()| ExitCode::SUCCESS),
        Command::KbdLight { action } => {
            execute_kbd_light(&action, client).map(|()| ExitCode::SUCCESS)
        }
        Command::Gpu { action } => execute_gpu(action, client).map(|()| ExitCode::SUCCESS),
        Command::QuickAction { action } => {
            execute_quick_action(action, client).map(|()| ExitCode::SUCCESS)
        }
        Command::Rule { action } => execute_rule(action, client).map(|()| ExitCode::SUCCESS),
        Command::Diagnostics { json } => {
            execute_diagnostics(json, client).map(|()| ExitCode::SUCCESS)
        }
        Command::Config { action } => execute_config(action, client).map(|()| ExitCode::SUCCESS),
        Command::PowerOptimizer { action } => {
            execute_power_optimizer(action, client).map(|()| ExitCode::SUCCESS)
        }
        Command::Boost {
            duration_secs,
            command,
        } => execute_boost(duration_secs, command, client),
        Command::HardwareProbe { reprobe, json } => {
            execute_hardware_probe(reprobe, json, client).map(|()| ExitCode::SUCCESS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    use legion_core::{
        Capabilities, DeviceInfo, DgpuStatus, FanCurve, GpuWorkingMode, HardwareProfile,
        KeyboardBacklight, PowerMode, PowerSource, RuntimeGpuMode, Telemetry, Toggle, ToggleStates,
        PROTOCOL_VERSION,
    };

    struct MockRpc {
        calls: Vec<(String, serde_json::Value)>,
        responses: VecDeque<Result<serde_json::Value, CliError>>,
    }

    impl MockRpc {
        fn new(responses: Vec<Result<serde_json::Value, CliError>>) -> Self {
            Self {
                calls: Vec::new(),
                responses: responses.into(),
            }
        }
    }

    impl RpcCaller for MockRpc {
        fn call(
            &mut self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, CliError> {
            self.calls.push((method.to_string(), params));
            self.responses
                .pop_front()
                .expect("unexpected extra RPC call in test")
        }
    }

    fn state_with_mode(mode: PowerMode, source: PowerSource) -> DeviceState {
        DeviceState {
            telemetry: Telemetry {
                power_mode: mode,
                power_source: source,
                ..Telemetry::default()
            },
            toggles: ToggleStates::default(),
            keyboard_backlight: KeyboardBacklight::Off,
            active_preset: None,
            soft_limits: None,
            manual_override: false,
            thermal_guard_step: 0,
            target_refresh_hz: 60,
            fan_curve: FanCurve::default(),
            gpu_mode: GpuWorkingMode::Hybrid,
            runtime_gpu_mode: RuntimeGpuMode::Hybrid,
            gpu_vfs_locked: true,
            active_gpu_leases: vec![],
            build_boost_active: false,
            dgpu_status: DgpuStatus::default(),
            device_info: DeviceInfo::default(),
            hardware_profile: None,
        }
    }

    #[test]
    fn power_mode_cycle_handles_blocked_on_battery_gracefully() {
        let initial = state_with_mode(PowerMode::Balanced, PowerSource::Battery);
        let after_fallback = state_with_mode(PowerMode::Quiet, PowerSource::Battery);

        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&initial).unwrap()),
            Err(CliError::Daemon {
                code: "BlockedPerformanceOnBattery".to_string(),
                message: "Performance mode is blocked on battery by policy".to_string(),
            }),
            Ok(serde_json::to_value(CommandOutcome {
                state: after_fallback,
                warnings: vec![],
            })
            .unwrap()),
        ]);

        assert_eq!(
            execute(
                Command::PowerMode {
                    action: PowerModeAction::Cycle,
                },
                &mut rpc,
            )
            .expect("cycle on battery should wrap gracefully to quiet"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls.len(), 3);
        assert_eq!(rpc.calls[0].0, "get_state");
        assert_eq!(rpc.calls[1].0, "set_power_mode");
        assert_eq!(rpc.calls[1].1["mode"], "Performance");
        assert_eq!(rpc.calls[2].0, "set_power_mode");
        assert_eq!(rpc.calls[2].1["mode"], "Quiet");
    }

    #[test]
    fn toggle_reports_clean_error_when_unsupported_by_capabilities() {
        let hello = HelloInfo {
            protocol_version: PROTOCOL_VERSION,
            backend: "linux".to_string(),
            capabilities: Capabilities::default(),
        };
        let mut rpc = MockRpc::new(vec![Ok(serde_json::to_value(&hello).unwrap())]);

        let err = execute(
            Command::Toggle {
                action: ToggleAction::Set {
                    name: Toggle::OverDrive,
                    value: ToggleValue::On,
                },
            },
            &mut rpc,
        )
        .unwrap_err();

        assert!(matches!(err, CliError::Unsupported(_)));
        assert!(err.to_string().contains("overdrive"));
        assert_eq!(rpc.calls.len(), 1);
        assert_eq!(rpc.calls[0].0, "hello");
    }

    #[test]
    fn toggle_set_toggle_flips_current_value() {
        let caps = Capabilities {
            fn_lock: true,
            ..Capabilities::default()
        };
        let hello = HelloInfo {
            protocol_version: PROTOCOL_VERSION,
            backend: "linux".to_string(),
            capabilities: caps,
        };
        let mut cur_state = state_with_mode(PowerMode::Balanced, PowerSource::AcFull);
        cur_state.toggles.fn_lock = true;
        let mut next_state = cur_state.clone();
        next_state.toggles.fn_lock = false;

        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&hello).unwrap()),
            Ok(serde_json::to_value(&cur_state).unwrap()),
            Ok(serde_json::to_value(CommandOutcome {
                state: next_state,
                warnings: vec![],
            })
            .unwrap()),
        ]);

        assert_eq!(
            execute(
                Command::Toggle {
                    action: ToggleAction::Set {
                        name: Toggle::FnLock,
                        value: ToggleValue::Toggle,
                    },
                },
                &mut rpc,
            )
            .expect("toggle flip should succeed"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls.len(), 3);
        assert_eq!(rpc.calls[2].0, "set_toggle");
        assert_eq!(rpc.calls[2].1["toggle"], "FnLock");
        assert_eq!(rpc.calls[2].1["on"], false);
    }

    #[test]
    fn quick_action_and_rule_run_send_expected_ipc_payloads() {
        let state = state_with_mode(PowerMode::Quiet, PowerSource::Battery);
        let qa_outcome = QuickActionRunOutcome {
            quick_action_id: "silent-battery".to_string(),
            state: state.clone(),
            applied_steps: 4,
            skipped_steps: 1,
            warnings: vec![],
        };
        let rule_outcome = AutomationRunOutcome {
            rule_id: "ac_connected".to_string(),
            state,
            applied_steps: 3,
            skipped_steps: 0,
            warnings: vec![],
        };

        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&qa_outcome).unwrap()),
            Ok(serde_json::to_value(&rule_outcome).unwrap()),
        ]);

        assert_eq!(
            execute(
                Command::QuickAction {
                    action: QuickActionCommand::Run {
                        id: "silent-battery".to_string(),
                    },
                },
                &mut rpc,
            )
            .expect("quick-action run"),
            ExitCode::SUCCESS
        );

        assert_eq!(
            execute(
                Command::Rule {
                    action: RuleCommand::Run {
                        id: "ac_connected".to_string(),
                    },
                },
                &mut rpc,
            )
            .expect("rule run"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls[0].0, IPC_METHOD_RUN_QUICK_ACTION);
        assert_eq!(rpc.calls[0].1["id"], "silent-battery");
        assert_eq!(rpc.calls[1].0, "run_automation_rule");
        assert_eq!(rpc.calls[1].1["rule_id"], "ac_connected");
    }

    #[test]
    fn deactivate_dgpu_formats_friendly_status_messages() {
        let base_state = state_with_mode(PowerMode::Balanced, PowerSource::Battery);

        let powered_off = DeactivateDgpuResult {
            terminated_pids: vec![],
            dgpu_status: DgpuStatus {
                state: DgpuPowerState::NotPresent,
                ..DgpuStatus::default()
            },
            state: base_state.clone(),
        };
        assert_eq!(
            format_deactivate_dgpu_result(&powered_off),
            "dGPU powered off / suspended (state: Not Present)."
        );

        let suspended = DeactivateDgpuResult {
            terminated_pids: vec![],
            dgpu_status: DgpuStatus {
                state: DgpuPowerState::Suspended,
                ..DgpuStatus::default()
            },
            state: base_state.clone(),
        };
        assert_eq!(
            format_deactivate_dgpu_result(&suspended),
            "dGPU powered off / suspended (state: Suspended (D3cold))."
        );

        let still_active = DeactivateDgpuResult {
            terminated_pids: vec![],
            dgpu_status: DgpuStatus {
                state: DgpuPowerState::Active,
                ..DgpuStatus::default()
            },
            state: base_state.clone(),
        };
        assert_eq!(
            format_deactivate_dgpu_result(&still_active),
            "dGPU is still active (no processes terminated; state: Active)."
        );

        let killed_and_slept = DeactivateDgpuResult {
            terminated_pids: vec![1234, 5678],
            dgpu_status: DgpuStatus {
                state: DgpuPowerState::Suspended,
                ..DgpuStatus::default()
            },
            state: base_state,
        };
        assert_eq!(
            format_deactivate_dgpu_result(&killed_and_slept),
            "Terminated dGPU PIDs [1234, 5678] — dGPU powered off / suspended (state: Suspended (D3cold))."
        );
    }

    #[test]
    fn gpu_runtime_mode_sends_expected_ipc() {
        let state = state_with_mode(PowerMode::Balanced, PowerSource::AcFull);
        let result = RuntimeGpuModeResult {
            mode: RuntimeGpuMode::IntegratedOnly,
            vfs_locked: true,
            dgpu_status: state.dgpu_status.clone(),
            active_leases: vec![],
            state,
        };
        let mut rpc = MockRpc::new(vec![Ok(serde_json::to_value(&result).unwrap())]);

        assert_eq!(
            execute(
                Command::Gpu {
                    action: GpuAction::RuntimeMode {
                        mode: RuntimeGpuMode::IntegratedOnly,
                    },
                },
                &mut rpc,
            )
            .expect("runtime-mode should succeed"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls.len(), 1);
        assert_eq!(rpc.calls[0].0, IPC_METHOD_SET_RUNTIME_GPU_MODE);
        assert_eq!(rpc.calls[0].1["mode"], "IntegratedOnly");
    }

    #[test]
    fn gpu_apps_list_enable_and_disable() {
        let existing = vec![GpuAppProfile {
            app_id: "blender".to_string(),
            name: "Blender".to_string(),
            exec_preview: "/usr/bin/blender".to_string(),
            desktop_file: None,
            custom_binary: None,
            enabled: false,
        }];

        // List (raw array shape)
        let mut rpc = MockRpc::new(vec![Ok(serde_json::to_value(&existing).unwrap())]);
        assert_eq!(
            execute(
                Command::Gpu {
                    action: GpuAction::Apps {
                        action: GpuAppsAction::List,
                    },
                },
                &mut rpc,
            )
            .expect("gpu apps list"),
            ExitCode::SUCCESS
        );
        assert_eq!(rpc.calls[0].0, IPC_METHOD_LIST_GPU_APPS);

        // Enable existing
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&existing).unwrap()),
            Ok(serde_json::to_value(&existing).unwrap()),
        ]);
        assert_eq!(
            execute(
                Command::Gpu {
                    action: GpuAction::Apps {
                        action: GpuAppsAction::Enable {
                            app_id: "blender".to_string(),
                            name: Some("Blender 4".to_string()),
                            exec: Some("/opt/blender/blender".to_string()),
                        },
                    },
                },
                &mut rpc,
            )
            .expect("gpu apps enable existing"),
            ExitCode::SUCCESS
        );
        assert_eq!(rpc.calls[1].0, IPC_METHOD_SET_GPU_APPS);
        assert_eq!(rpc.calls[1].1["apps"][0]["enabled"], true);
        assert_eq!(rpc.calls[1].1["apps"][0]["name"], "Blender 4");
        assert_eq!(
            rpc.calls[1].1["apps"][0]["custom_binary"],
            "/opt/blender/blender"
        );

        // Enable new app
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&existing).unwrap()),
            Ok(serde_json::to_value(&existing).unwrap()),
        ]);
        assert_eq!(
            execute(
                Command::Gpu {
                    action: GpuAction::Apps {
                        action: GpuAppsAction::Enable {
                            app_id: "davinci".to_string(),
                            name: None,
                            exec: Some("/opt/resolve/bin/resolve".to_string()),
                        },
                    },
                },
                &mut rpc,
            )
            .expect("gpu apps enable new"),
            ExitCode::SUCCESS
        );
        assert_eq!(rpc.calls[1].1["apps"].as_array().unwrap().len(), 2);
        assert_eq!(rpc.calls[1].1["apps"][1]["app_id"], "davinci");
        assert_eq!(rpc.calls[1].1["apps"][1]["enabled"], true);

        // Disable missing app errors cleanly
        let mut rpc = MockRpc::new(vec![Ok(serde_json::to_value(&existing).unwrap())]);
        let err = execute(
            Command::Gpu {
                action: GpuAction::Apps {
                    action: GpuAppsAction::Disable {
                        app_id: "nonexistent".to_string(),
                    },
                },
            },
            &mut rpc,
        )
        .unwrap_err();
        assert!(err.to_string().contains("nonexistent"));

        // Disable existing app
        let mut enabled = existing;
        enabled[0].enabled = true;
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&enabled).unwrap()),
            Ok(serde_json::to_value(&enabled).unwrap()),
        ]);
        assert_eq!(
            execute(
                Command::Gpu {
                    action: GpuAction::Apps {
                        action: GpuAppsAction::Disable {
                            app_id: "blender".to_string(),
                        },
                    },
                },
                &mut rpc,
            )
            .expect("gpu apps disable existing"),
            ExitCode::SUCCESS
        );
        assert_eq!(rpc.calls[1].1["apps"][0]["enabled"], false);
    }

    #[test]
    fn power_optimizer_status_and_apply() {
        let cfg = AppConfig::default();
        let state = state_with_mode(PowerMode::Quiet, PowerSource::Battery);
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&cfg).unwrap()),
            Ok(serde_json::to_value(&state).unwrap()),
            Ok(serde_json::to_value(CommandOutcome {
                state: state.clone(),
                warnings: vec![],
            })
            .unwrap()),
        ]);

        assert_eq!(
            execute(
                Command::PowerOptimizer {
                    action: PowerOptimizerAction::Status,
                },
                &mut rpc,
            )
            .expect("power-optimizer status"),
            ExitCode::SUCCESS
        );
        assert_eq!(
            execute(
                Command::PowerOptimizer {
                    action: PowerOptimizerAction::Apply,
                },
                &mut rpc,
            )
            .expect("power-optimizer apply"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls[0].0, "get_config");
        assert_eq!(rpc.calls[1].0, "get_state");
        assert_eq!(rpc.calls[2].0, IPC_METHOD_APPLY_POWER_OPTIMIZER);
    }

    #[test]
    fn boost_always_deactivates_on_success_failure_and_spawn_error() {
        let boost_on = BuildBoostResult {
            active: true,
            battery_max_perf_pct: 65,
            expires_at_ms: Some(123456),
        };
        let boost_off = BuildBoostResult {
            active: false,
            battery_max_perf_pct: 75,
            expires_at_ms: None,
        };

        // 1. Successful command
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&boost_on).unwrap()),
            Ok(serde_json::to_value(&boost_off).unwrap()),
        ]);
        let code = execute(
            Command::Boost {
                duration_secs: Some(120),
                command: vec!["true".to_string()],
            },
            &mut rpc,
        )
        .expect("boost true");
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(rpc.calls.len(), 2);
        assert_eq!(rpc.calls[0].0, IPC_METHOD_SET_BUILD_BOOST);
        assert_eq!(rpc.calls[0].1["active"], true);
        assert_eq!(rpc.calls[0].1["duration_secs"], 120);
        assert_eq!(rpc.calls[1].0, IPC_METHOD_SET_BUILD_BOOST);
        assert_eq!(rpc.calls[1].1["active"], false);

        // 2. Non-zero exit command still deactivates boost and propagates code
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&boost_on).unwrap()),
            Ok(serde_json::to_value(&boost_off).unwrap()),
        ]);
        let code = execute(
            Command::Boost {
                duration_secs: None,
                command: vec!["sh".to_string(), "-c".to_string(), "exit 7".to_string()],
            },
            &mut rpc,
        )
        .expect("boost exit 7");
        assert_eq!(code, ExitCode::from(7));
        assert_eq!(rpc.calls.len(), 2);
        assert_eq!(rpc.calls[1].1["active"], false);

        // 3. Missing command still deactivates boost
        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&boost_on).unwrap()),
            Ok(serde_json::to_value(&boost_off).unwrap()),
        ]);
        let code_or_err = execute(
            Command::Boost {
                duration_secs: None,
                command: vec!["/nonexistent/boosted-cmd-xyz".to_string()],
            },
            &mut rpc,
        );
        // Under Unix, `nice -n 19 ionice -c 3 <missing>` returns non-zero exit code (127).
        // On platforms without `nice`, it returns Err. Either way, boost MUST be turned off.
        if let Ok(c) = code_or_err {
            assert_ne!(c, ExitCode::SUCCESS);
        }
        assert_eq!(rpc.calls.len(), 2);
        assert_eq!(rpc.calls[1].1["active"], false);
    }

    #[test]
    fn hardware_probe_calls_cached_or_reprobe_methods() {
        let profile = HardwareProfile {
            sys_vendor: "LENOVO".to_string(),
            product_name: "82RF".to_string(),
            ..HardwareProfile::default()
        };
        let result = HardwareProfileResult { profile };

        let mut rpc = MockRpc::new(vec![
            Ok(serde_json::to_value(&result).unwrap()),
            Ok(serde_json::to_value(&result).unwrap()),
        ]);

        assert_eq!(
            execute(
                Command::HardwareProbe {
                    reprobe: false,
                    json: false,
                },
                &mut rpc,
            )
            .expect("hardware-probe cached"),
            ExitCode::SUCCESS
        );
        assert_eq!(
            execute(
                Command::HardwareProbe {
                    reprobe: true,
                    json: true,
                },
                &mut rpc,
            )
            .expect("hardware-probe reprobe json"),
            ExitCode::SUCCESS
        );

        assert_eq!(rpc.calls[0].0, IPC_METHOD_GET_HARDWARE_PROFILE);
        assert_eq!(rpc.calls[1].0, IPC_METHOD_REPROBE_HARDWARE);
    }
}
