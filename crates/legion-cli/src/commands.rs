use std::io::Read;
use std::path::Path;

use legion_core::{
    AppConfig, AutomationRunOutcome, CommandOutcome, DeactivateDgpuResult, DeviceState,
    DgpuPowerState, DiagnosticsBundle, ExportConfigResult, HelloInfo, ImportConfigParams,
    ImportConfigResult, PolicyWarning, QuickActionRunOutcome, RunQuickActionParams,
    IPC_METHOD_DEACTIVATE_DGPU, IPC_METHOD_EXPORT_CONFIG, IPC_METHOD_GET_DIAGNOSTICS,
    IPC_METHOD_IMPORT_CONFIG, IPC_METHOD_RUN_QUICK_ACTION,
};

use crate::cli::{
    gpu_mode_slug, kbd_light_slug, next_cycle_kbd_light, next_cycle_power_mode, power_mode_slug,
    preset_slug, toggle_slug, Command, ConfigCommand, GpuAction, KbdLightAction, PowerModeAction,
    PresetAction, QuickActionCommand, RuleCommand, ToggleAction, ToggleValue,
};
use crate::client::{CliError, RpcCaller};
use crate::format::{
    dgpu_state_label, format_diagnostics, format_gpu_status, format_policy_warning, format_presets,
    format_quick_actions, format_rules, format_status, format_toggles,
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
            .map(|pid| pid.to_string())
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

pub fn execute<C: RpcCaller>(command: Command, client: &mut C) -> Result<(), CliError> {
    match command {
        Command::Status { json } => {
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
        Command::PowerMode { action } => match action {
            PowerModeAction::Get => {
                let state = fetch_state(client)?;
                println!("{}", power_mode_slug(state.telemetry.power_mode));
                Ok(())
            }
            PowerModeAction::Set { mode } => {
                let target: legion_core::PowerMode = mode.into();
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
        },
        Command::Preset { action } => match action {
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
                let active = outcome
                    .state
                    .active_preset
                    .map(preset_slug)
                    .unwrap_or_else(|| preset_slug(preset));
                println!(
                    "Applied preset '{active}' (mode: {})",
                    power_mode_slug(outcome.state.telemetry.power_mode)
                );
                Ok(())
            }
        },
        Command::Toggle { action } => match action {
            ToggleAction::List => {
                let hello = fetch_hello(client)?;
                let state = fetch_state(client)?;
                print!("{}", format_toggles(&state.toggles, &hello.capabilities));
                Ok(())
            }
            ToggleAction::Get { name } => {
                let hello = fetch_hello(client)?;
                if !hello.capabilities.supports_toggle(name) {
                    return Err(CliError::Unsupported(format!(
                        "toggle '{}' is not supported by this hardware",
                        toggle_slug(name)
                    )));
                }
                let state = fetch_state(client)?;
                println!("{}", if state.toggles.get(name) { "on" } else { "off" });
                Ok(())
            }
            ToggleAction::Set { name, value } => {
                let hello = fetch_hello(client)?;
                if !hello.capabilities.supports_toggle(name) {
                    return Err(CliError::Unsupported(format!(
                        "toggle '{}' is not supported by this hardware",
                        toggle_slug(name)
                    )));
                }
                let target_on = match value {
                    ToggleValue::On => true,
                    ToggleValue::Off => false,
                    ToggleValue::Toggle => {
                        let state = fetch_state(client)?;
                        !state.toggles.get(name)
                    }
                };
                let outcome: CommandOutcome = client.call_typed(
                    "set_toggle",
                    serde_json::json!({ "toggle": name, "on": target_on }),
                )?;
                print_warnings(&outcome.warnings);
                println!(
                    "{}: {}",
                    toggle_slug(name),
                    if outcome.state.toggles.get(name) {
                        "on"
                    } else {
                        "off"
                    }
                );
                Ok(())
            }
        },
        Command::KbdLight { action } => match action {
            KbdLightAction::Get => {
                let hello = fetch_hello(client)?;
                if !hello.capabilities.keyboard_backlight {
                    return Err(CliError::Unsupported(
                        "keyboard backlight is not supported by this hardware".to_string(),
                    ));
                }
                let state = fetch_state(client)?;
                println!("{}", kbd_light_slug(state.keyboard_backlight));
                Ok(())
            }
            KbdLightAction::Set { level } => {
                let hello = fetch_hello(client)?;
                if !hello.capabilities.keyboard_backlight {
                    return Err(CliError::Unsupported(
                        "keyboard backlight is not supported by this hardware".to_string(),
                    ));
                }
                let target: legion_core::KeyboardBacklight = level.into();
                let outcome: CommandOutcome = client.call_typed(
                    "set_keyboard_backlight",
                    serde_json::json!({ "level": target }),
                )?;
                print_warnings(&outcome.warnings);
                println!("{}", kbd_light_slug(outcome.state.keyboard_backlight));
                Ok(())
            }
            KbdLightAction::Cycle => {
                let hello = fetch_hello(client)?;
                if !hello.capabilities.keyboard_backlight {
                    return Err(CliError::Unsupported(
                        "keyboard backlight is not supported by this hardware".to_string(),
                    ));
                }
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
        },
        Command::Gpu { action } => match action {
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
            GpuAction::Deactivate => {
                let result: DeactivateDgpuResult =
                    client.call_typed(IPC_METHOD_DEACTIVATE_DGPU, serde_json::json!({}))?;
                println!("{}", format_deactivate_dgpu_result(&result));
                Ok(())
            }
        },
        Command::QuickAction { action } => match action {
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
        },
        Command::Rule { action } => match action {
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
        },
        Command::Diagnostics { json } => {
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
        Command::Config { action } => match action {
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
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    use legion_core::{
        Capabilities, DeviceInfo, DgpuStatus, FanCurve, GpuWorkingMode, KeyboardBacklight,
        PowerMode, PowerSource, Telemetry, Toggle, ToggleStates, PROTOCOL_VERSION,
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
            dgpu_status: DgpuStatus::default(),
            device_info: DeviceInfo::default(),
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

        execute(
            Command::PowerMode {
                action: PowerModeAction::Cycle,
            },
            &mut rpc,
        )
        .expect("cycle on battery should wrap gracefully to quiet");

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

        execute(
            Command::Toggle {
                action: ToggleAction::Set {
                    name: Toggle::FnLock,
                    value: ToggleValue::Toggle,
                },
            },
            &mut rpc,
        )
        .expect("toggle flip should succeed");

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

        execute(
            Command::QuickAction {
                action: QuickActionCommand::Run {
                    id: "silent-battery".to_string(),
                },
            },
            &mut rpc,
        )
        .expect("quick-action run");

        execute(
            Command::Rule {
                action: RuleCommand::Run {
                    id: "ac_connected".to_string(),
                },
            },
            &mut rpc,
        )
        .expect("rule run");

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
}
