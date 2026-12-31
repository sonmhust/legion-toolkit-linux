//! Desktop application discovery, zero-leak `.desktop` override management,
//! and detached launching through `/usr/bin/legion-gpu-run`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use legion_core::GpuAppProfile;
use serde::{Deserialize, Serialize};

use crate::ipc_client::is_running_as_root;

pub const MANAGED_MARKER: &str = "# Managed by LegionLinuxToolkit";
pub const GPU_RUN_BIN: &str = "/usr/bin/legion-gpu-run";

const DEFAULT_APP_DIRS: &[&str] = &[
    "/usr/share/applications",
    "/var/lib/flatpak/exports/share/applications",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopAppEntry {
    pub app_id: String,
    pub name: String,
    pub exec_preview: String,
    pub desktop_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncOverridesResult {
    pub written: Vec<String>,
    pub removed: Vec<String>,
}

/// Validates and trims an application ID so it cannot escape the overrides directory.
pub(crate) fn sanitize_app_id(app_id: &str) -> Result<String, String> {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return Err("app_id must not be empty".to_string());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
    {
        return Err(format!("invalid app_id '{trimmed}'"));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn override_filename(app_id: &str) -> Result<String, String> {
    let safe = sanitize_app_id(app_id)?;
    if safe.ends_with(".desktop") {
        Ok(safe)
    } else {
        Ok(format!("{safe}.desktop"))
    }
}

/// Removes freedesktop field codes (`%u`, `%U`, `%f`, `%F`, etc.) and collapses whitespace.
pub(crate) fn strip_desktop_field_codes(exec: &str) -> String {
    let mut out = Vec::new();
    for token in exec.split_whitespace() {
        if matches!(
            token,
            "%f" | "%F"
                | "%u"
                | "%U"
                | "%d"
                | "%D"
                | "%n"
                | "%N"
                | "%i"
                | "%c"
                | "%k"
                | "%v"
                | "%m"
        ) {
            continue;
        }
        let cleaned = token.replace("%%", "%");
        out.push(cleaned);
    }
    out.join(" ")
}

/// Wraps an original `Exec=` command string with `legion-gpu-run`.
pub(crate) fn wrap_exec_line(app_id: &str, orig_exec: &str) -> Result<String, String> {
    let safe_id = sanitize_app_id(app_id)?;
    let trimmed = orig_exec.trim();
    if trimmed.is_empty() {
        return Err(format!("desktop entry '{safe_id}' has an empty Exec= line"));
    }
    if trimmed.starts_with(GPU_RUN_BIN) {
        return Ok(trimmed.to_string());
    }
    let cleaned = strip_desktop_field_codes(trimmed);
    if cleaned.is_empty() {
        return Err(format!(
            "desktop entry '{safe_id}' has no executable after stripping field codes"
        ));
    }
    Ok(format!("{GPU_RUN_BIN} --app-id {safe_id} -- {cleaned}"))
}

/// Parses a `.desktop` file into a `DesktopAppEntry` if it is a visible Application.
pub(crate) fn parse_desktop_entry(content: &str, path: &Path) -> Option<DesktopAppEntry> {
    let app_id = path.file_name()?.to_str()?.to_string();
    if !app_id.ends_with(".desktop") {
        return None;
    }

    let mut in_main_section = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut no_display = false;
    let mut hidden = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_main_section = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_section {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let k = key.trim();
            let v = value.trim();
            match k {
                "Type" => entry_type = Some(v.to_string()),
                "Name" if name.is_none() => name = Some(v.to_string()),
                "Exec" if exec.is_none() => exec = Some(v.to_string()),
                "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
                "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }

    if no_display || hidden {
        return None;
    }
    if let Some(t) = entry_type {
        if t != "Application" {
            return None;
        }
    }
    let name = name.filter(|s| !s.is_empty())?;
    let exec_raw = exec.filter(|s| !s.is_empty())?;
    let exec_preview = strip_desktop_field_codes(&exec_raw);
    if exec_preview.is_empty() {
        return None;
    }

    Some(DesktopAppEntry {
        app_id,
        name,
        exec_preview,
        desktop_file: path.to_string_lossy().to_string(),
    })
}

/// Generates a clean user `.desktop` override that routes `Exec=` through
/// `/usr/bin/legion-gpu-run` and forces `PrefersNonDefaultGPU=false` so the
/// desktop environment never bypasses our lease/VFS gate.
pub(crate) fn generate_override_desktop_content(
    app_id: &str,
    orig_content: &str,
) -> Result<String, String> {
    let safe_id = sanitize_app_id(app_id)?;
    let mut output_lines = Vec::new();
    output_lines.push(MANAGED_MARKER.to_string());

    let mut in_main_section = false;
    let mut in_action_section = false;
    let mut main_seen = false;
    let mut main_prefers_written = false;
    let mut main_exec_wrapped = false;

    for raw_line in orig_content.lines() {
        let trimmed = raw_line.trim();
        if trimmed == MANAGED_MARKER {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_main_section && !main_prefers_written {
                output_lines.push("PrefersNonDefaultGPU=false".to_string());
                main_prefers_written = true;
            }
            in_main_section = trimmed == "[Desktop Entry]";
            in_action_section = trimmed.starts_with("[Desktop Action ");
            if in_main_section {
                main_seen = true;
            }
            output_lines.push(raw_line.to_string());
            continue;
        }

        if in_main_section {
            if let Some((key, _)) = trimmed.split_once('=') {
                let k = key.trim();
                if k == "PrefersNonDefaultGPU" || k == "X-Switcheroo-Control-GPU" {
                    continue;
                }
                if k == "Exec" {
                    let (_, val) = raw_line.split_once('=').unwrap_or(("", ""));
                    let wrapped = wrap_exec_line(&safe_id, val)?;
                    output_lines.push(format!("Exec={wrapped}"));
                    main_exec_wrapped = true;
                    continue;
                }
            }
        } else if in_action_section {
            if let Some((key, val)) = raw_line.split_once('=') {
                if key.trim() == "Exec" {
                    let wrapped = wrap_exec_line(&safe_id, val)?;
                    output_lines.push(format!("Exec={wrapped}"));
                    continue;
                }
            }
        }

        output_lines.push(raw_line.to_string());
    }

    if !main_seen {
        return Err(format!("desktop entry '{safe_id}' is missing [Desktop Entry]"));
    }
    if !main_exec_wrapped {
        return Err(format!("desktop entry '{safe_id}' is missing Exec="));
    }
    if in_main_section && !main_prefers_written {
        output_lines.push("PrefersNonDefaultGPU=false".to_string());
    }

    let mut content = output_lines.join("\n");
    content.push('\n');
    Ok(content)
}

pub(crate) fn list_installed_desktop_apps_from_dirs(dirs: &[&Path]) -> Vec<DesktopAppEntry> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for dir in dirs {
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        for item in read_dir.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let Some(entry) = parse_desktop_entry(&content, &path) else {
                continue;
            };
            if seen.insert(entry.app_id.clone()) {
                entries.push(entry);
            }
        }
    }

    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.app_id.cmp(&b.app_id))
    });
    entries
}

pub(crate) fn sync_gpu_app_desktop_overrides_in_dir(
    apps: &[GpuAppProfile],
    overrides_dir: &Path,
) -> Result<SyncOverridesResult, String> {
    fs::create_dir_all(overrides_dir)
        .map_err(|err| format!("failed to create {}: {err}", overrides_dir.display()))?;

    let mut written = Vec::new();
    let mut removed = Vec::new();

    for app in apps {
        let file_name = override_filename(&app.app_id)?;
        let target_path = overrides_dir.join(&file_name);

        if app.enabled {
            if let Some(desktop_file) = app
                .desktop_file
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let orig = fs::read_to_string(desktop_file)
                    .map_err(|err| format!("failed to read {desktop_file}: {err}"))?;
                let override_content = generate_override_desktop_content(&app.app_id, &orig)?;
                fs::write(&target_path, override_content)
                    .map_err(|err| format!("failed to write {}: {err}", target_path.display()))?;
                written.push(target_path.to_string_lossy().to_string());
            }
        } else if target_path.exists() {
            let existing = fs::read_to_string(&target_path).unwrap_or_default();
            if existing.contains(MANAGED_MARKER) {
                fs::remove_file(&target_path)
                    .map_err(|err| format!("failed to remove {}: {err}", target_path.display()))?;
                removed.push(target_path.to_string_lossy().to_string());
            }
        }
    }

    Ok(SyncOverridesResult { written, removed })
}

fn user_applications_dir() -> Result<PathBuf, String> {
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME") {
        let trimmed = xdg_data.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed).join("applications"));
        }
    }
    let home = std::env::var("HOME")
        .map_err(|_| "HOME environment variable is not set".to_string())?;
    Ok(PathBuf::from(home).join(".local/share/applications"))
}

#[tauri::command]
pub fn list_installed_desktop_apps() -> Vec<DesktopAppEntry> {
    let dirs: Vec<&Path> = DEFAULT_APP_DIRS.iter().map(Path::new).collect();
    list_installed_desktop_apps_from_dirs(&dirs)
}

#[tauri::command]
pub fn sync_gpu_app_desktop_overrides(
    apps: Vec<GpuAppProfile>,
) -> Result<SyncOverridesResult, String> {
    let dir = user_applications_dir()?;
    sync_gpu_app_desktop_overrides_in_dir(&apps, &dir)
}

#[tauri::command]
pub fn launch_with_gpu_wrapper(
    app_id: String,
    binary: String,
    args: Option<Vec<String>>,
) -> Result<(), String> {
    if is_running_as_root() {
        return Err("Refusing to launch desktop app while running as root".to_string());
    }
    let safe_id = sanitize_app_id(&app_id)?;
    let trimmed_bin = binary.trim();
    if trimmed_bin.is_empty() {
        return Err("binary path must not be empty".to_string());
    }
    let extra_args = args.unwrap_or_default();

    Command::new(GPU_RUN_BIN)
        .arg("--app-id")
        .arg(&safe_id)
        .arg("--")
        .arg(trimmed_bin)
        .args(&extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("failed to launch via {GPU_RUN_BIN}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("legion-gui-gpu-apps-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sanitize_app_id_rejects_traversal() {
        assert_eq!(sanitize_app_id("blender.desktop").unwrap(), "blender.desktop");
        assert!(sanitize_app_id("").is_err());
        assert!(sanitize_app_id("../evil.desktop").is_err());
        assert!(sanitize_app_id("sub/evil.desktop").is_err());
        assert!(sanitize_app_id("a\\b.desktop").is_err());
    }

    #[test]
    fn strip_and_wrap_exec_handles_field_codes_and_idempotency() {
        assert_eq!(
            strip_desktop_field_codes("/usr/bin/blender %f %U"),
            "/usr/bin/blender"
        );
        assert_eq!(
            strip_desktop_field_codes("env FOO=1 /usr/bin/app --flag %u"),
            "env FOO=1 /usr/bin/app --flag"
        );
        let wrapped = wrap_exec_line("blender.desktop", "/usr/bin/blender %F").unwrap();
        assert_eq!(
            wrapped,
            "/usr/bin/legion-gpu-run --app-id blender.desktop -- /usr/bin/blender"
        );
        // Wrapping an already-wrapped line is idempotent.
        assert_eq!(wrap_exec_line("blender.desktop", &wrapped).unwrap(), wrapped);
    }

    #[test]
    fn parse_desktop_entry_skips_hidden_and_nodisplay() {
        let visible = "\
[Desktop Entry]
Type=Application
Name=Blender
Exec=/usr/bin/blender %f
Icon=blender
";
        let hidden = "\
[Desktop Entry]
Type=Application
Name=Secret
Exec=/usr/bin/secret
Hidden=true
";
        let nodisplay = "\
[Desktop Entry]
Type=Application
Name=Helper
Exec=/usr/bin/helper
NoDisplay=true
";
        let dir = make_temp_dir("parse");
        let p_vis = dir.join("blender.desktop");
        let entry = parse_desktop_entry(visible, &p_vis).unwrap();
        assert_eq!(entry.app_id, "blender.desktop");
        assert_eq!(entry.name, "Blender");
        assert_eq!(entry.exec_preview, "/usr/bin/blender");
        assert!(parse_desktop_entry(hidden, &dir.join("secret.desktop")).is_none());
        assert!(parse_desktop_entry(nodisplay, &dir.join("helper.desktop")).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_override_wraps_exec_and_disables_switcheroo_preference() {
        let orig = "\
[Desktop Entry]
Type=Application
Name=Blender
Exec=/usr/bin/blender %f
PrefersNonDefaultGPU=true
X-Switcheroo-Control-GPU=true
Icon=blender

[Desktop Action new-window]
Name=New Window
Exec=/usr/bin/blender --window
";
        let out = generate_override_desktop_content("blender.desktop", orig).unwrap();
        assert!(out.starts_with(MANAGED_MARKER));
        assert!(out.contains("Exec=/usr/bin/legion-gpu-run --app-id blender.desktop -- /usr/bin/blender\n"));
        assert!(out.contains("Exec=/usr/bin/legion-gpu-run --app-id blender.desktop -- /usr/bin/blender --window\n"));
        assert!(out.contains("PrefersNonDefaultGPU=false\n"));
        assert!(!out.contains("PrefersNonDefaultGPU=true"));
        assert!(!out.contains("X-Switcheroo-Control-GPU=true"));
        assert!(out.contains("Icon=blender"));

        // Regenerating is idempotent (no duplicate marker or double-wrap).
        let out2 = generate_override_desktop_content("blender.desktop", &out).unwrap();
        assert_eq!(out2.matches(MANAGED_MARKER).count(), 1);
        assert_eq!(out2.matches(GPU_RUN_BIN).count(), 2);
    }

    #[test]
    fn sync_overrides_writes_enabled_and_only_removes_managed() {
        let src_dir = make_temp_dir("sync-src");
        let dst_dir = make_temp_dir("sync-dst");

        let blender_path = src_dir.join("blender.desktop");
        fs::write(
            &blender_path,
            "[Desktop Entry]\nType=Application\nName=Blender\nExec=/usr/bin/blender %U\n",
        )
        .unwrap();

        let user_custom_path = dst_dir.join("manual.desktop");
        fs::write(
            &user_custom_path,
            "[Desktop Entry]\nType=Application\nName=Manual\nExec=/usr/bin/manual\n",
        )
        .unwrap();

        let apps_enable = vec![GpuAppProfile {
            app_id: "blender.desktop".to_string(),
            name: "Blender".to_string(),
            exec_preview: "/usr/bin/blender".to_string(),
            desktop_file: Some(blender_path.to_string_lossy().to_string()),
            custom_binary: None,
            enabled: true,
        }];
        let res1 = sync_gpu_app_desktop_overrides_in_dir(&apps_enable, &dst_dir).unwrap();
        assert_eq!(res1.written.len(), 1);
        assert!(dst_dir.join("blender.desktop").exists());

        let apps_disable = vec![
            GpuAppProfile {
                app_id: "blender.desktop".to_string(),
                name: "Blender".to_string(),
                exec_preview: "/usr/bin/blender".to_string(),
                desktop_file: Some(blender_path.to_string_lossy().to_string()),
                custom_binary: None,
                enabled: false,
            },
            GpuAppProfile {
                app_id: "manual.desktop".to_string(),
                name: "Manual".to_string(),
                exec_preview: "/usr/bin/manual".to_string(),
                desktop_file: None,
                custom_binary: None,
                enabled: false,
            },
        ];
        let res2 = sync_gpu_app_desktop_overrides_in_dir(&apps_disable, &dst_dir).unwrap();
        assert_eq!(res2.removed.len(), 1);
        assert!(!dst_dir.join("blender.desktop").exists());
        // Unmanaged user file must NOT be deleted.
        assert!(user_custom_path.exists());

        let _ = fs::remove_dir_all(&src_dir);
        let _ = fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn list_installed_desktop_apps_scans_dedupes_and_sorts() {
        let d1 = make_temp_dir("list-1");
        let d2 = make_temp_dir("list-2");

        fs::write(
            d1.join("z-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Zeta App\nExec=/usr/bin/zeta %U\n",
        )
        .unwrap();
        fs::write(
            d1.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=/usr/bin/h\nNoDisplay=true\n",
        )
        .unwrap();
        fs::write(
            d2.join("a-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Alpha App\nExec=/usr/bin/alpha\n",
        )
        .unwrap();
        // Duplicate app_id in second dir should be ignored in favor of first dir.
        fs::write(
            d2.join("z-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Zeta Flatpak\nExec=/usr/bin/zeta-fp\n",
        )
        .unwrap();

        let list = list_installed_desktop_apps_from_dirs(&[&d1, &d2]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Alpha App");
        assert_eq!(list[1].name, "Zeta App");
        assert_eq!(list[1].exec_preview, "/usr/bin/zeta");

        let _ = fs::remove_dir_all(&d1);
        let _ = fs::remove_dir_all(&d2);
    }
}
