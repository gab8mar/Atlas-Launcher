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
            let mut cmd = Command::new(&executable);

            if let Some(args) = &arguments {
                cmd.args(split_command_args(args));
            }
            if let Some(dir) = &working_dir {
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
                Err(e) => Ok(LaunchResult {
                    success: false,
                    game_id: None,
                    message: format!("No se pudo lanzar '{}': {}", executable, e),
                    process_id: None,
                }),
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
}
