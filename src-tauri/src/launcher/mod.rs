use std::path::{Path, PathBuf};
use std::process::Command;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct LaunchResult {
    pub success: bool,
    pub game_id: Option<i64>,
    pub message: String,
    pub process_id: Option<u32>,
}

pub struct LauncherManager;

fn resolve_working_dir(executable: &str, working_dir: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = working_dir.map(str::trim).filter(|d| !d.is_empty()) {
        let path = Path::new(dir);
        if path.is_dir() {
            return Some(path.to_path_buf());
        }
    }

    Path::new(executable)
        .parent()
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .map(Path::to_path_buf)
}

#[cfg(windows)]
fn launch_via_shell(
    executable: &str,
    arguments: Option<&str>,
    working_dir: Option<&Path>,
) -> Result<LaunchResult, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let script = r#"
$ErrorActionPreference = 'Stop'
$params = @{ FilePath = $env:ATLAS_LAUNCH_EXE; PassThru = $true }
if ($env:ATLAS_LAUNCH_DIR) { $params.WorkingDirectory = $env:ATLAS_LAUNCH_DIR }
if ($env:ATLAS_LAUNCH_ARGS) { $params.ArgumentList = $env:ATLAS_LAUNCH_ARGS }
$proc = Start-Process @params
if ($proc) { Write-Output $proc.Id }
"#;

    let mut cmd = Command::new("powershell");
    cmd.creation_flags(CREATE_NO_WINDOW)
        .env("ATLAS_LAUNCH_EXE", executable)
        .env(
            "ATLAS_LAUNCH_DIR",
            working_dir.map(|p| p.as_os_str()).unwrap_or_default(),
        )
        .env("ATLAS_LAUNCH_ARGS", arguments.unwrap_or(""))
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ]);

    let output = cmd
        .output()
        .map_err(|e| format!("No se pudo invocar Shell para '{}': {}", executable, e))?;

    if output.status.success() {
        let pid = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
            .ok();
        Ok(LaunchResult {
            success: true,
            game_id: None,
            message: format!("Lanzado: {}", executable),
            process_id: pid,
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("código de salida {}", output.status)
        } else {
            stderr
        };
        Ok(LaunchResult {
            success: false,
            game_id: None,
            message: format!("No se pudo lanzar '{}': {}", executable, detail),
            process_id: None,
        })
    }
}

fn split_command_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }

    if has_token {
        args.push(current);
    }

    args
}

impl LauncherManager {
    pub fn new() -> Self {
        Self
    }

    /// Lanza un ejecutable nativo con argumentos opcionales.
    pub async fn launch_native(
        &self,
        executable: &str,
        arguments: Option<&str>,
        working_dir: Option<&str>,
    ) -> Result<LaunchResult, String> {
        let executable = executable.to_string();
        let arguments = arguments.map(|s| s.to_string());
        let working_dir = working_dir.map(|s| s.to_string());

        tokio::task::spawn_blocking(move || {
            let effective_dir = resolve_working_dir(&executable, working_dir.as_deref());
            let mut cmd = Command::new(&executable);

            if let Some(args) = &arguments {
                cmd.args(split_command_args(args));
            }
            if let Some(ref dir) = effective_dir {
                cmd.current_dir(dir);
            }

            match cmd.spawn() {
                Ok(child) => {
                    let pid = child.id();
                    std::mem::forget(child);
                    Ok(LaunchResult {
                        success: true,
                        game_id: None,
                        message: format!("Lanzado: {}", executable),
                        process_id: Some(pid),
                    })
                }
                Err(e) => {
                    #[cfg(windows)]
                    {
                        let os_err = e.raw_os_error();
                        if os_err == Some(5) {
                            let exe_path = Path::new(&executable);
                            let exe_name = exe_path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_lowercase())
                                .unwrap_or_default();
                            if exe_name != "gamelaunchhelper.exe" {
                                if let Some(parent) = exe_path.parent() {
                                    let helper = parent.join("gamelaunchhelper.exe");
                                    if helper.is_file() {
                                        let mut helper_cmd = Command::new(&helper);
                                        helper_cmd.current_dir(parent);
                                        if let Ok(child) = helper_cmd.spawn() {
                                            let pid = child.id();
                                            std::mem::forget(child);
                                            return Ok(LaunchResult {
                                                success: true,
                                                game_id: None,
                                                message: format!("Lanzado: {}", helper.display()),
                                                process_id: Some(pid),
                                            });
                                        }
                                    }
                                }
                            }
                        }

                        if matches!(os_err, Some(740) | Some(193) | Some(5)) {
                            if let Ok(res) = launch_via_shell(
                                &executable,
                                arguments.as_deref(),
                                effective_dir.as_deref(),
                            ) {
                                return Ok(res);
                            }
                        }
                    }

                    Ok(LaunchResult {
                        success: false,
                        game_id: None,
                        message: format!("No se pudo lanzar '{}': {}", executable, e),
                        process_id: None,
                    })
                }
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Lanza una ROM/ISO con un emulador.
    pub async fn launch_emulated(
        &self,
        emulator_path: &str,
        rom_iso_path: &str,
        emulator_args: Option<&str>,
    ) -> Result<LaunchResult, String> {
        let emulator_path = emulator_path.to_string();
        let rom_iso_path = rom_iso_path.to_string();
        let emulator_args = emulator_args.map(|s| s.to_string());

        tokio::task::spawn_blocking(move || {
            let emu_path_obj = std::path::Path::new(&emulator_path);
            let mut cmd = Command::new(&emulator_path);

            if let Some(parent) = emu_path_obj.parent() {
                if parent.exists() {
                    cmd.current_dir(parent);
                }
            }

            let exe_name = emu_path_obj
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();

            let custom_args: Vec<String> = emulator_args
                .as_deref()
                .map(split_command_args)
                .unwrap_or_default();

            match exe_name.as_str() {
                "pcsx2-qt.exe" => {
                    if custom_args.is_empty() {
                        cmd.arg("-batch");
                    } else {
                        cmd.args(&custom_args);
                    }
                    if custom_args.last().map(String::as_str) != Some("--") {
                        cmd.arg("--");
                    }
                }
                "pcsx2.exe" => {
                    if custom_args.is_empty() {
                        cmd.arg("--nogui");
                    } else {
                        cmd.args(&custom_args);
                    }
                }
                "dolphin.exe" => {
                    if custom_args.is_empty() {
                        cmd.args(["-b", "-e"]);
                    } else {
                        cmd.args(&custom_args);
                    }
                }
                "rpcs3.exe" => {
                    if custom_args.is_empty() {
                        cmd.arg("--no-gui");
                    } else {
                        cmd.args(&custom_args);
                    }
                }
                _ => {
                    if !custom_args.is_empty() {
                        cmd.args(&custom_args);
                    }
                }
            }

            cmd.arg(&rom_iso_path);

            match cmd.spawn() {
                Ok(child) => {
                    let pid = child.id();
                    std::mem::forget(child);
                    Ok(LaunchResult {
                        success: true,
                        game_id: None,
                        message: format!("Lanzado emulador: {}", emulator_path),
                        process_id: Some(pid),
                    })
                }
                Err(e) => Ok(LaunchResult {
                    success: false,
                    game_id: None,
                    message: format!("No se pudo lanzar el emulador '{}': {}", emulator_path, e),
                    process_id: None,
                }),
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Lanza un URI (steam://, com.epicgames.launcher://, https://...).
    pub async fn launch_uri(&self, uri: &str) -> Result<LaunchResult, String> {
        let uri = uri.to_string();

        tokio::task::spawn_blocking(move || {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x08000000;

                if let Ok(child) = Command::new("explorer.exe").arg(&uri).spawn() {
                    let pid = child.id();
                    std::mem::forget(child);
                    return Ok(LaunchResult {
                        success: true,
                        game_id: None,
                        message: format!("URI lanzado: {}", uri),
                        process_id: Some(pid),
                    });
                }

                let mut cmd = Command::new("cmd");
                cmd.creation_flags(CREATE_NO_WINDOW);
                cmd.args(["/C", "start", "", &uri]);

                match cmd.spawn() {
                    Ok(child) => {
                        let pid = child.id();
                        std::mem::forget(child);
                        Ok(LaunchResult {
                            success: true,
                            game_id: None,
                            message: format!("URI lanzado: {}", uri),
                            process_id: Some(pid),
                        })
                    }
                    Err(e) => Ok(LaunchResult {
                        success: false,
                        game_id: None,
                        message: format!("No se pudo lanzar el URI '{}': {}", uri, e),
                        process_id: None,
                    }),
                }
            }

            #[cfg(not(windows))]
            {
                Err(format!(
                    "Los esquemas URI ({}) solo están soportados en Windows por ahora",
                    uri
                ))
            }
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

impl Default for LauncherManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_command_args() {
        assert_eq!(
            split_command_args("--path \"E:\\Zommunity\""),
            vec!["--path".to_string(), "E:\\Zommunity".to_string()]
        );
        assert_eq!(
            split_command_args("--launch-product=league_of_legends --launch-patchline=live"),
            vec![
                "--launch-product=league_of_legends".to_string(),
                "--launch-patchline=live".to_string()
            ]
        );
    }

    #[test]
    fn resolves_working_dir_explicit_fallback_and_missing() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let cargo_toml = manifest_dir.join("Cargo.toml");
        let manifest_str = manifest_dir.to_string_lossy().to_string();
        let cargo_toml_str = cargo_toml.to_string_lossy().to_string();

        // Explicit existing dir wins
        assert_eq!(
            resolve_working_dir(&cargo_toml_str, Some(&manifest_str)),
            Some(manifest_dir.clone())
        );

        // Falls back to executable's parent when working_dir is None or empty
        assert_eq!(
            resolve_working_dir(&cargo_toml_str, None),
            Some(manifest_dir.clone())
        );
        assert_eq!(
            resolve_working_dir(&cargo_toml_str, Some("   ")),
            Some(manifest_dir.clone())
        );

        // Non-existent explicit dir falls back to executable's parent
        assert_eq!(
            resolve_working_dir(&cargo_toml_str, Some("Z:\\__nonexistent_atlas_dir__")),
            Some(manifest_dir)
        );

        // Non-existent executable and working dir returns None
        assert_eq!(
            resolve_working_dir(
                "Z:\\__nonexistent_atlas_dir__\\game.exe",
                Some("Z:\\__also_missing__")
            ),
            None
        );
    }
}
