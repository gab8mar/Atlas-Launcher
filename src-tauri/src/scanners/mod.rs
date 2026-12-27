use std::collections::HashSet;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

/// Resultado resumido de un escaneo de biblioteca
#[derive(Debug, Serialize, Deserialize)]
pub struct ScanResult {
    pub games_found: usize,
    pub emulators_found: usize,
    pub platforms_scanned: Vec<String>,
    pub errors: Vec<String>,
}

/// Resultado completo del escaneo (resumen + juegos detectados)
pub struct ScanOutcome {
    pub result: ScanResult,
    pub games: Vec<DetectedGame>,
}

/// Información de un juego detectado
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct DetectedGame {
    pub name: String,
    pub platform: String,
    pub executable_path: Option<String>,
    pub arguments: Option<String>,
    pub rom_iso_path: Option<String>,
    pub saga: Option<String>,
    pub console: Option<String>,
    pub release_year: Option<i32>,
    pub cover_path: Option<String>,
}

impl DetectedGame {
    fn new(name: String, platform: &str) -> Self {
        Self {
            name,
            platform: platform.to_string(),
            executable_path: None,
            arguments: None,
            rom_iso_path: None,
            saga: None,
            console: Some("PC".to_string()),
            release_year: None,
            cover_path: None,
        }
    }
}

/// Devuelve las unidades de disco disponibles en Windows (C:\, D:\, E:\, ...).
fn available_drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        ('C'..='Z')
            .map(|letter| PathBuf::from(format!("{}:\\", letter)))
            .filter(|root| root.exists())
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/* -------------------------------------------------------------------------- */
/*                                  STEAM                                     */
/* -------------------------------------------------------------------------- */

pub struct SteamScanner;

impl SteamScanner {
    pub fn new() -> Self {
        Self
    }

    pub fn scan(&self) -> Result<Vec<DetectedGame>, String> {
        let mut games = Vec::new();
        let mut visited: HashSet<PathBuf> = HashSet::new();

        for steamapps in steamapps_directories() {
            if !visited.insert(steamapps.clone()) {
                continue;
            }
            let entries = match std::fs::read_dir(&steamapps) {
                Ok(e) => e,
                Err(_) => continue,
            };

            for entry in entries.flatten() {
                let path = entry.path();
                let is_acf = path
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("acf"))
                    .unwrap_or(false);
                if !is_acf {
                    continue;
                }

                if let Some(game) = self.parse_acf(&path, &steamapps) {
                    games.push(game);
                }
            }
        }

        Ok(games)
    }

    fn parse_acf(&self, path: &Path, steamapps: &Path) -> Option<DetectedGame> {
        let content = std::fs::read_to_string(path).ok()?;
        let appid = extract_acf_value(&content, "appid")?;
        let name = extract_acf_value(&content, "name")?;
        let installdir = extract_acf_value(&content, "installdir")?;

        // Ignorar redistribuibles / herramientas que no son juegos
        let lower = name.to_lowercase();
        if lower.contains("steamworks common redistributables")
            || lower.contains("steam linux runtime")
            || lower.contains("proton")
        {
            return None;
        }

        let install_path = steamapps.join("common").join(&installdir);

        let mut game = DetectedGame::new(name, "steam");
        // Lanzar mediante el protocolo oficial de Steam evita problemas de DRM/overlay.
        game.executable_path = Some(format!("steam://rungameid/{}", appid));
        game.console = Some("PC".to_string());

        // Si Steam ya tiene la carátula oficial en su caché local (librarycache), vincularla directamente
        let steam_roots = steamapps_directories();
        for root in steam_roots {
            // El root puede ser C:\...\Steam o C:\...\Steam\steamapps
            let steam_dir = if root.ends_with("steamapps") {
                root.parent().unwrap_or(&root).to_path_buf()
            } else {
                root
            };
            let cache_candidates = [
                steam_dir.join("appcache").join("librarycache").join(&appid).join("library_600x900.jpg"),
                steam_dir.join("appcache").join("librarycache").join(&appid).join("header.jpg"),
                steam_dir.join("appcache").join("librarycache").join(format!("{}_library_600x900.jpg", appid)),
                steam_dir.join("appcache").join("librarycache").join(format!("{}_header.jpg", appid)),
            ];
            for candidate in cache_candidates {
                if candidate.exists() {
                    game.cover_path = Some(candidate.to_string_lossy().to_string());
                    break;
                }
            }
            if game.cover_path.is_some() {
                break;
            }
        }

        // Si no está en caché local, usar la CDN pública oficial de Steam (library_600x900)
        if game.cover_path.is_none() {
            game.cover_path = Some(format!(
                "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_600x900.jpg",
                appid
            ));
        }

        let _ = install_path;

        Some(game)
    }
}

/// Devuelve las carpetas `steamapps` de Steam y de todas sus bibliotecas.
fn steamapps_directories() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::RegKey;

        if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam") {
            if let Ok(path) = key.get_value::<String, _>("SteamPath") {
                roots.push(PathBuf::from(path.replace('/', "\\")));
            }
        }
        if let Ok(key) =
            RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey("SOFTWARE\\WOW6432Node\\Valve\\Steam")
        {
            if let Ok(path) = key.get_value::<String, _>("InstallPath") {
                roots.push(PathBuf::from(path));
            }
        }
    }

    roots.push(PathBuf::from("C:\\Program Files (x86)\\Steam"));
    roots.push(PathBuf::from("C:\\Program Files\\Steam"));

    let mut steamapps: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for root in roots {
        let main = root.join("steamapps");
        if !main.exists() {
            continue;
        }

        for vdf in [
            main.join("libraryfolders.vdf"),
            root.join("config").join("libraryfolders.vdf"),
        ] {
            if let Ok(content) = std::fs::read_to_string(&vdf) {
                for library in extract_vdf_paths(&content) {
                    let library_path = PathBuf::from(library);
                    let library_steamapps = library_path.join("steamapps");
                    if library_steamapps.exists() && seen.insert(library_steamapps.clone()) {
                        steamapps.push(library_steamapps);
                    }
                }
            }
        }

        if seen.insert(main.clone()) {
            steamapps.push(main);
        }
    }

    steamapps
}

fn extract_vdf_paths(content: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut rest = content;

    while let Some(index) = rest.find("\"path\"") {
        rest = &rest[index + 6..];
        if let Some(open) = rest.find('"') {
            let after_open = &rest[open + 1..];
            if let Some(close) = after_open.find('"') {
                let value = &after_open[..close];
                paths.push(value.replace("\\\\", "\\"));
                rest = &after_open[close + 1..];
                continue;
            }
        }
        break;
    }

    paths
}

fn extract_acf_value(content: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{}\"", key);
    let start = content.find(&pattern)?;
    let after_key = &content[start + pattern.len()..];
    let value_start = after_key.find('"')? + 1;
    let value_end = after_key[value_start..].find('"')?;
    Some(after_key[value_start..value_start + value_end].to_string())
}

/* -------------------------------------------------------------------------- */
/*                                   EPIC                                     */
/* -------------------------------------------------------------------------- */

pub struct EpicScanner;

impl EpicScanner {
    pub fn new() -> Self {
        Self
    }

    pub fn scan(&self) -> Result<Vec<DetectedGame>, String> {
        let mut games = Vec::new();
        let manifests = PathBuf::from("C:\\ProgramData\\Epic\\EpicGamesLauncher\\Data\\Manifests");

        if !manifests.exists() {
            return Ok(games);
        }

        let entries = match std::fs::read_dir(&manifests) {
            Ok(e) => e,
            Err(e) => return Err(format!("No se pudo leer manifiestos de Epic: {}", e)),
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("item"))
                .unwrap_or(false)
            {
                continue;
            }

            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };
            let value: serde_json::Value = match serde_json::from_str(&content) {
                Ok(v) => v,
                Err(_) => continue,
            };

            let name = match value.get("DisplayName").and_then(|v| v.as_str()) {
                Some(n) if !n.trim().is_empty() => n.to_string(),
                _ => continue,
            };

            let install_location = value
                .get("InstallLocation")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let launch_exe = value
                .get("LaunchExecutable")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .replace('/', "\\");
            let app_name = value
                .get("AppName")
                .and_then(|v| v.as_str())
                .unwrap_or("");

            let exe_path = if install_location.is_empty() || launch_exe.is_empty() {
                None
            } else {
                Some(Path::new(install_location).join(launch_exe))
            };

            let mut game = DetectedGame::new(name, "epic");
            game.executable_path = match exe_path {
                Some(p) if p.exists() => Some(p.to_string_lossy().to_string()),
                _ if !app_name.is_empty() => Some(format!(
                    "com.epicgames.launcher://apps/{}?action=launch&silent=true",
                    app_name
                )),
                _ => continue,
            };
            games.push(game);
        }

        Ok(games)
    }
}

/* -------------------------------------------------------------------------- */
/*                                   GOG                                      */
/* -------------------------------------------------------------------------- */

pub struct GogScanner;

impl GogScanner {
    pub fn new() -> Self {
        Self
    }

    pub fn scan(&self) -> Result<Vec<DetectedGame>, String> {
        #[cfg(windows)]
        {
            use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

            let mut games = Vec::new();

            let hives = [
                (
                    winreg::RegKey::predef(HKEY_LOCAL_MACHINE),
                    "SOFTWARE\\WOW6432Node\\GOG.com\\Games",
                ),
                (
                    winreg::RegKey::predef(HKEY_CURRENT_USER),
                    "Software\\GOG.com\\Games",
                ),
            ];

            for (hive, subkey) in hives {
                let key = match hive.open_subkey(subkey) {
                    Ok(k) => k,
                    Err(_) => continue,
                };

                for name in key.enum_keys().flatten() {
                    let game_key = match key.open_subkey(&name) {
                        Ok(k) => k,
                        Err(_) => continue,
                    };

                    let display_name: String = game_key
                        .get_value("gameName")
                        .or_else(|_| game_key.get_value("GAMENAME"))
                        .unwrap_or_default();
                    if display_name.trim().is_empty() {
                        continue;
                    }

                    let install_path: String = game_key
                        .get_value("path")
                        .or_else(|_| game_key.get_value("PATH"))
                        .unwrap_or_default();
                    let exe: String = game_key
                        .get_value("exe")
                        .or_else(|_| game_key.get_value("EXE"))
                        .unwrap_or_default();

                    let exe_path = if install_path.is_empty() || exe.is_empty() {
                        None
                    } else {
                        Some(Path::new(&install_path).join(exe.replace('/', "\\")))
                    };

                    let mut game = DetectedGame::new(display_name, "gog");
                    game.executable_path = exe_path
                        .filter(|p| p.exists())
                        .map(|p| p.to_string_lossy().to_string());
                    games.push(game);
                }
            }

            Ok(games)
        }

        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }
}

/* -------------------------------------------------------------------------- */
/*                         ACCESOS DIRECTOS DEL ESCRITORIO                    */
/* -------------------------------------------------------------------------- */

pub struct DesktopScanner;

/// Carpeta interna donde Atlas Launcher guarda los accesos directos absorbidos del escritorio.
fn shortcuts_vault_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(|v| PathBuf::from(v).join("AtlasLauncher"))
        .unwrap_or_else(|_| std::env::temp_dir().join("AtlasLauncher"));
    let vault = base.join("shortcuts");
    let _ = std::fs::create_dir_all(&vault);
    vault
}

/// Mueve un acceso directo del escritorio hacia la bóveda interna del launcher.
fn move_shortcut_to_vault(source: &Path, vault: &Path) {
    let Some(file_name) = source.file_name() else {
        return;
    };

    if source
        .parent()
        .map(|p| p.to_string_lossy().eq_ignore_ascii_case(&vault.to_string_lossy()))
        .unwrap_or(false)
    {
        return;
    }

    if let Err(err) = std::fs::create_dir_all(vault) {
        tracing::warn!("No se pudo crear la carpeta de accesos directos {:?}: {}", vault, err);
        return;
    }

    let dest = vault.join(file_name);
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }

    if std::fs::rename(source, &dest).is_ok() {
        return;
    }

    match std::fs::copy(source, &dest) {
        Ok(_) => {
            if let Err(err) = std::fs::remove_file(source) {
                tracing::warn!(
                    "Se copió el acceso directo {:?} a {:?}, pero no se pudo eliminar del escritorio: {}",
                    source,
                    dest,
                    err
                );
            }
        }
        Err(err) => {
            tracing::warn!(
                "No se pudo mover el acceso directo {:?} a {:?}: {}",
                source,
                dest,
                err
            );
        }
    }
}

/// Determina si un archivo `.url` apunta a un juego de Steam o Epic Games.
fn is_game_url_shortcut(content: &str) -> bool {
    content.lines().any(|line| {
        let lower = line.trim().to_ascii_lowercase();
        lower.starts_with("url=steam://rungameid/")
            || lower.starts_with("url=com.epicgames.launcher://")
    })
}

impl DesktopScanner {
    pub fn new() -> Self {
        Self
    }

    pub fn scan(&self) -> Result<Vec<DetectedGame>, String> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;

            let vault = shortcuts_vault_dir();
            let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$shell = New-Object -ComObject WScript.Shell
$vault = $env:ATLAS_SHORTCUTS_VAULT
$desktop = [Environment]::GetFolderPath('Desktop')
$pubDesktop = [Environment]::GetFolderPath('CommonDesktopDirectory')
$lnkDirs = @($vault, $desktop, $pubDesktop) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
$lnkItems = @()
foreach ($dir in $lnkDirs) {
  Get-ChildItem -LiteralPath $dir -Filter *.lnk -File | ForEach-Object {
    $shortcut = $shell.CreateShortcut($_.FullName)
    $lnkItems += [pscustomobject]@{
      Name = $_.BaseName
      FullName = $_.FullName
      Target = $shortcut.TargetPath
      Arguments = $shortcut.Arguments
      WorkDir = $shortcut.WorkingDirectory
    }
  }
}
$urlDirs = @($desktop, $pubDesktop) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
$urlPaths = @()
foreach ($dir in $urlDirs) {
  Get-ChildItem -LiteralPath $dir -Filter *.url -File | ForEach-Object {
    $urlPaths += $_.FullName
  }
}
[pscustomobject]@{
  Lnk = @($lnkItems)
  Url = @($urlPaths)
} | ConvertTo-Json -Depth 3 -Compress
"#;

            let output = std::process::Command::new("powershell")
                .creation_flags(CREATE_NO_WINDOW)
                .env("ATLAS_SHORTCUTS_VAULT", &vault)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    script,
                ])
                .output()
                .map_err(|e| format!("No se pudo ejecutar PowerShell: {}", e))?;

            let stdout = String::from_utf8_lossy(&output.stdout);
            if stdout.trim().is_empty() {
                return Ok(Vec::new());
            }

            let value: serde_json::Value = serde_json::from_str(stdout.trim())
                .map_err(|e| format!("Respuesta inválida de PowerShell: {}", e))?;

            let lnk_entries: Vec<serde_json::Value> = match value.get("Lnk") {
                Some(serde_json::Value::Array(items)) => items.clone(),
                Some(serde_json::Value::Null) | None => Vec::new(),
                Some(other) => vec![other.clone()],
            };

            let url_entries: Vec<String> = match value.get("Url") {
                Some(serde_json::Value::Array(items)) => items
                    .iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect(),
                Some(serde_json::Value::String(s)) => vec![s.clone()],
                _ => Vec::new(),
            };

            let mut games = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();

            for item in lnk_entries {
                let name = item
                    .get("Name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let full_name = item
                    .get("FullName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let target = item
                    .get("Target")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let arguments = item
                    .get("Arguments")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let work_dir = item
                    .get("WorkDir")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                if name.is_empty() || target.is_empty() {
                    continue;
                }

                let target_path = PathBuf::from(&target);
                let is_executable = target_path
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("exe"))
                    .unwrap_or(false);

                if !is_executable || !target_path.exists() {
                    continue;
                }

                if is_non_game_shortcut(&name, &target_path) {
                    continue;
                }

                let is_godot = is_godot_executable(&target_path);
                if is_godot && is_godot_editor_shortcut(&name, arguments.as_deref()) {
                    continue;
                }

                if !is_godot && !full_name.is_empty() {
                    let lnk_path = PathBuf::from(&full_name);
                    if !lnk_path.starts_with(&vault) {
                        move_shortcut_to_vault(&lnk_path, &vault);
                    }
                }

                if is_godot {
                    let project_dir =
                        extract_godot_project_dir(arguments.as_deref(), work_dir.as_deref());
                    let key = if let Some(ref dir) = project_dir {
                        let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
                        format!("godot:{}", canonical.to_string_lossy().to_lowercase())
                    } else {
                        format!(
                            "godot:{}|{}",
                            target.to_lowercase(),
                            arguments.as_deref().unwrap_or("").to_lowercase()
                        )
                    };
                    if !seen.insert(key) {
                        continue;
                    }

                    let (proj_name, proj_icon) = project_dir
                        .as_deref()
                        .map(read_godot_project_info)
                        .unwrap_or((None, None));
                    let display_name =
                        proj_name.unwrap_or_else(|| normalize_game_name(&name));

                    let mut game = DetectedGame::new(display_name, "custom");
                    game.executable_path = Some(target);
                    game.arguments = arguments;
                    game.cover_path = proj_icon.map(|p| p.to_string_lossy().to_string());
                    game.console = Some("PC".to_string());
                    game.release_year =
                        extract_release_year(&name).or_else(|| known_release_year(&game.name));
                    games.push(game);
                } else {
                    let key = target.to_lowercase();
                    if !seen.insert(key) {
                        continue;
                    }

                    let mut game = DetectedGame::new(normalize_game_name(&name), "custom");
                    game.executable_path = Some(target);
                    game.arguments = arguments;
                    game.console = Some("PC".to_string());
                    game.release_year =
                        extract_release_year(&name).or_else(|| known_release_year(&game.name));
                    games.push(game);
                }
            }

            // Absorber también accesos directos `.url` de juegos de Steam/Epic del escritorio
            for url_str in url_entries {
                let url_path = PathBuf::from(&url_str);
                if let Ok(content) = std::fs::read_to_string(&url_path) {
                    if is_game_url_shortcut(&content) {
                        move_shortcut_to_vault(&url_path, &vault);
                    }
                }
            }

            return Ok(games);
        }

        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }
}

fn clean_shortcut_name(name: &str) -> String {
    name.replace(" - Acceso directo", "")
        .replace(" - Shortcut", "")
        .trim()
        .to_string()
}

/// Elimina ruido de versión y sufijos de repacks/sitios (ej. `v23.07.2018-PiviGames.blog`)
/// preservando números romanos (`GTA V`) y `vs.`.
fn strip_release_noise(raw: &str) -> String {
    let mut s = raw.trim().to_string();

    // Truncar en tokens de versión precedidos por espacio, `-` o `_` donde `v`/`V` va seguida de un dígito
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    for i in 1..chars.len().saturating_sub(1) {
        let (sep_idx, prev_ch) = chars[i - 1];
        let (_, cur_ch) = chars[i];
        let (_, next_ch) = chars[i + 1];
        if (prev_ch.is_whitespace() || prev_ch == '-' || prev_ch == '_')
            && matches!(cur_ch, 'v' | 'V')
            && next_ch.is_ascii_digit()
        {
            s.truncate(sep_idx);
            break;
        }
    }

    const RELEASE_SUFFIXES: &[&str] = &[
        "-pivigames.blog",
        "pivigames.blog",
        "-pivigames",
        "pivigames blog",
        "pivigames",
        "-elamigos",
        "elamigos",
        "-fitgirl",
        "fitgirl repack",
        "fitgirl",
        "-dodi",
        "dodi repack",
        "dodi",
        "-codex",
        "-skidrow",
        "-plaza",
        "-razor1911",
        "-gog",
        "-goldberg",
        "-tenoke",
        "-rune",
        "-flt",
        "-empress",
    ];

    loop {
        let trimmed_len = s
            .trim_end_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .len();
        s.truncate(trimmed_len);
        let lower = s.to_ascii_lowercase();
        let mut stripped = false;
        for suffix in RELEASE_SUFFIXES {
            if lower.ends_with(suffix) && s.len() > suffix.len() {
                let new_len = s.len() - suffix.len();
                s.truncate(new_len);
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    s.chars()
        .map(|c| if c == '.' || c == '_' { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .to_string()
}

fn is_godot_executable(target: &Path) -> bool {
    target
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase().starts_with("godot"))
        .unwrap_or(false)
}

fn split_shortcut_args(input: &str) -> Vec<String> {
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

fn is_godot_editor_shortcut(name: &str, args: Option<&str>) -> bool {
    let lower_name = name.to_lowercase();
    if lower_name.contains("en godot")
        || lower_name.contains("in godot")
        || lower_name.contains("godot editor")
    {
        return true;
    }

    let Some(raw_args) = args.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };

    split_shortcut_args(raw_args).iter().any(|token| {
        matches!(
            token.to_lowercase().as_str(),
            "-e" | "--editor" | "-p" | "--project-manager"
        )
    })
}

fn extract_godot_project_dir(args: Option<&str>, work_dir: Option<&str>) -> Option<PathBuf> {
    if let Some(raw_args) = args {
        let tokens = split_shortcut_args(raw_args);
        let mut i = 0;
        while i < tokens.len() {
            let candidate = if tokens[i].eq_ignore_ascii_case("--path") {
                i += 1;
                tokens.get(i).map(|s| s.as_str())
            } else if let Some(rest) = tokens[i]
                .strip_prefix("--path=")
                .or_else(|| tokens[i].strip_prefix("--PATH="))
            {
                Some(rest)
            } else {
                None
            };

            if let Some(path_str) = candidate {
                let dir = PathBuf::from(path_str.trim());
                if dir.join("project.godot").is_file() {
                    return Some(dir);
                }
            }
            i += 1;
        }
    }

    if let Some(wd) = work_dir {
        let dir = PathBuf::from(wd.trim());
        if dir.join("project.godot").is_file() {
            return Some(dir);
        }
    }

    None
}

fn read_godot_project_info(project_dir: &Path) -> (Option<String>, Option<PathBuf>) {
    let Ok(content) = std::fs::read_to_string(project_dir.join("project.godot")) else {
        return (None, None);
    };

    let mut project_name = None;
    let mut icon_value = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("config/name=") {
            let val = rest.trim().trim_matches('"').trim();
            if !val.is_empty() {
                project_name = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("config/icon=") {
            let val = rest.trim().trim_matches('"').trim();
            if !val.is_empty() {
                icon_value = Some(val.to_string());
            }
        }
    }

    let is_raster_image = |p: &Path| {
        p.is_file()
            && p.extension()
                .map(|e| {
                    matches!(
                        e.to_string_lossy().to_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp"
                    )
                })
                .unwrap_or(false)
    };

    let mut resolved_icon = None;
    if let Some(raw_icon) = icon_value {
        let candidate = if let Some(rel) = raw_icon.strip_prefix("res://") {
            project_dir.join(rel.replace('/', "\\"))
        } else {
            PathBuf::from(raw_icon)
        };

        if is_raster_image(&candidate) {
            resolved_icon = Some(candidate);
        } else if let Some(parent) = candidate.parent() {
            for fallback_name in ["icon.png", "game_icon.png"] {
                let fb = parent.join(fallback_name);
                if is_raster_image(&fb) {
                    resolved_icon = Some(fb);
                    break;
                }
            }
        }
    }

    if resolved_icon.is_none() {
        for fallback_name in ["icon.png", "game_icon.png"] {
            let fb = project_dir.join(fallback_name);
            if is_raster_image(&fb) {
                resolved_icon = Some(fb);
                break;
            }
        }
    }

    (project_name, resolved_icon)
}

/// Extrae un año de lanzamiento (1970..=2030) entre paréntesis, p. ej. `Titulo (2004)`.
fn extract_release_year(raw: &str) -> Option<i32> {
    let mut rest = raw;
    while let Some(open) = rest.find('(') {
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find(')') {
            let inner = after_open[..close].trim();
            if inner.len() == 4 && inner.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(year) = inner.parse::<i32>() {
                    if (1970..=2030).contains(&year) {
                        return Some(year);
                    }
                }
            }
            rest = &after_open[close + 1..];
        } else {
            break;
        }
    }
    None
}

/// Año de publicación conocido para títulos locales cuyo ejecutable o carpeta no lo incluye.
fn known_release_year(name: &str) -> Option<i32> {
    match name.to_lowercase().as_str() {
        "age of pirates 2: city of abandoned ships" => Some(2009),
        "assassin's creed iii" => Some(2012),
        "ben 10: protector of earth" => Some(2007),
        "crash of the titans" => Some(2007),
        "death road to canada" => Some(2016),
        "downhill domination" => Some(2003),
        "dragon age origins" | "dragon age: origins" => Some(2009),
        "dragon age ii" => Some(2011),
        "dragon ball z: budokai tenkaichi 3" => Some(2007),
        "football manager 2023" => Some(2022),
        "grand theft auto: san andreas" => Some(2004),
        "halo: combat evolved" => Some(2001),
        "league of legends" => Some(2009),
        "metal slug anthology" => Some(2006),
        "mortal kombat: shaolin monks" => Some(2005),
        "pac-man world rally" => Some(2006),
        "roblox" => Some(2006),
        "the simpsons: hit & run" => Some(2003),
        "total extreme wrestling 2010" => Some(2010),
        "wwe smackdown vs. raw 2011" => Some(2010),
        "xcom enemy within" | "xcom: enemy within" => Some(2013),
        _ => None,
    }
}

/// Normaliza nombres abreviados o alternativos conocidos para mostrar el título oficial
/// y mejorar el emparejamiento de portadas y sagas.
fn normalize_game_name(raw: &str) -> String {
    let cleaned = clean_shortcut_name(raw);
    let lower = cleaned.to_lowercase();

    if lower.starts_with("simpsons hit & run")
        || lower.starts_with("the simpsons hit & run")
        || lower.starts_with("the simpsons - hit & run")
    {
        return "The Simpsons: Hit & Run".to_string();
    }

    match lower.as_str() {
        "age of pirates 2"
        | "age of pirates ii"
        | "age of pirates 2: city of abandoned ships" => {
            "Age of Pirates 2: City of Abandoned Ships".to_string()
        }
        "tew2010" | "tew 2010" | "total.extreme.wrestling.2010" => {
            "Total Extreme Wrestling 2010".to_string()
        }
        "halo ce" | "halo custom edition" => "Halo: Combat Evolved".to_string(),
        "ben 10 poe" | "ben 10 protector of earth" | "ben 10 - protector of earth" => {
            "Ben 10: Protector of Earth".to_string()
        }
        "dbz bt3 vl final"
        | "dbz bt3"
        | "dbz budokai tenkaichi 3"
        | "dragon ball z - budokai tenkaichi 3" => {
            "Dragon Ball Z: Budokai Tenkaichi 3".to_string()
        }
        "mortal kombat sm"
        | "mortal kombat shaolin monks"
        | "mortal kombat - shaolin monks" => {
            "Mortal Kombat: Shaolin Monks".to_string()
        }
        "sd vs raw 2011" | "svr 2011" | "smackdown vs raw 2011" => {
            "WWE SmackDown vs. Raw 2011".to_string()
        }
        "grand theft auto - san andreas" | "gta san andreas" => {
            "Grand Theft Auto: San Andreas".to_string()
        }
        "pac-man rally" | "pacman rally" => "Pac-Man World Rally".to_string(),
        _ => cleaned,
    }
}

fn is_non_game_shortcut(name: &str, target: &Path) -> bool {
    const EXACT: &[&str] = &[
        "go", "sourcetree", "opencode", "scrcpy", "zoom", "discord", "steam", "brave",
        "chrome", "msedge", "firefox", "opera", "vivaldi", "obs64", "obs32", "vlc",
        "audacity", "gimp-3.2", "gimp-3.0", "inkscape", "krita", "libresprite",
        "qbittorrent", "rustdesk", "irium", "forticlient", "acrord32", "epson",
        "unins000", "uninstall", "antigravity", "notepad", "pcsx2", "pcsx2-qt",
        "ppssppwindows64", "ppssppwindows", "melonds", "desmume", "citra-qt",
        "retroarch", "dolphin", "rpcs3", "ryujinx", "mgba", "dosbox", "atlas launcher",
        "atlas-launcher", "cliente de riot", "riot client", "riotclientservices",
        "riotclientux", "epicgameslauncher", "gog galaxy", "ea desktop",
        "ubisoft connect", "battle.net",
    ];
    const CONTAINS: &[&str] = &[
        "uninstall", "desinstalar", "readme", "servidor", "escritorio remoto",
        "chrome remote", "vpn", "webcam", "driver", "actualiz", "update", "audacity",
        "gimp", "riot client", "cliente de riot", "riotclient", "crashhandler",
        "crash_reporter", "crashreporter", "bugsplat", "errorhandler", "unitycrashhandler",
        "crashpad", "dxsetup", "vcredist", "vc_redist", "redist", "unitycrash",
    ];

    let lower_name = name.to_lowercase();
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let target_lower = target.to_string_lossy().to_lowercase();

    if EXACT.iter().any(|item| stem == *item || lower_name == *item) {
        return true;
    }

    if CONTAINS
        .iter()
        .any(|item| lower_name.contains(item) || target_lower.contains(item))
    {
        return true;
    }

    // El propio launcher nunca debe aparecer como juego.
    if target_lower.ends_with("atlas-launcher.exe") {
        return true;
    }

    // Rutas típicas de utilidades del sistema, no de juegos.
    target_lower.contains("\\windows\\")
        || target_lower.contains("\\program files\\google\\")
        || target_lower.contains("\\program files\\microsoft\\edge")
        || target_lower.contains("\\program files\\mozilla")
        || target_lower.contains("\\program files\\brave")
        || target_lower.contains("\\program files\\discord")
}

/* -------------------------------------------------------------------------- */
/*                                RIOT GAMES                                  */
/* -------------------------------------------------------------------------- */

pub struct RiotScanner;

impl RiotScanner {
    pub fn new() -> Self {
        Self
    }

    fn find_riot_client_exe() -> Option<PathBuf> {
        let installs_json = PathBuf::from("C:\\ProgramData\\Riot Games\\RiotClientInstalls.json");
        if let Ok(content) = std::fs::read_to_string(&installs_json) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) {
                for key in ["rc_live", "rc_default", "rc_beta"] {
                    if let Some(p) = value.get(key).and_then(|v| v.as_str()) {
                        let path = PathBuf::from(p.replace('/', "\\"));
                        if path.exists() {
                            return Some(path);
                        }
                    }
                }
                if let Some(obj) = value.get("patchlines").and_then(|v| v.as_object()) {
                    for val in obj.values() {
                        if let Some(p) = val.as_str() {
                            let path = PathBuf::from(p.replace('/', "\\"));
                            if path.exists() {
                                return Some(path);
                            }
                        }
                    }
                }
            }
        }

        for drive in available_drives() {
            let candidate = drive
                .join("Riot Games")
                .join("Riot Client")
                .join("RiotClientServices.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }

        None
    }

    pub fn scan(&self) -> Result<Vec<DetectedGame>, String> {
        #[cfg(windows)]
        {
            let Some(client_exe) = Self::find_riot_client_exe() else {
                return Ok(Vec::new());
            };

            let mut riot_roots: Vec<PathBuf> = Vec::new();
            if let Some(client_dir) = client_exe.parent() {
                if let Some(riot_dir) = client_dir.parent() {
                    riot_roots.push(riot_dir.to_path_buf());
                }
            }
            for drive in available_drives() {
                let candidate = drive.join("Riot Games");
                if candidate.exists() && !riot_roots.contains(&candidate) {
                    riot_roots.push(candidate);
                }
            }

            const PRODUCTS: &[(&str, &str, &str)] = &[
                ("League of Legends", "League of Legends", "league_of_legends"),
                ("VALORANT", "VALORANT", "valorant"),
                ("Legends of Runeterra", "Legends of Runeterra", "bacon"),
            ];

            let mut games = Vec::new();
            let mut seen: HashSet<&str> = HashSet::new();
            let client_exe_str = client_exe.to_string_lossy().to_string();

            for root in riot_roots {
                for (folder, display_name, product_id) in PRODUCTS {
                    if root.join(folder).exists() && seen.insert(*product_id) {
                        let mut game = DetectedGame::new((*display_name).to_string(), "riot");
                        game.executable_path = Some(client_exe_str.clone());
                        game.arguments = Some(format!(
                            "--launch-product={} --launch-patchline=live",
                            product_id
                        ));
                        game.console = Some("PC".to_string());
                        game.release_year = known_release_year(&game.name);
                        games.push(game);
                    }
                }
            }

            return Ok(games);
        }

        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }
}

/* -------------------------------------------------------------------------- */
/*                        EMULADORES Y ROMS / ISOS                            */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone)]
pub struct DetectedEmulator {
    pub name: String,
    pub console: String,
    pub executable: PathBuf,
}

struct EmulatorSpec {
    name: &'static str,
    console: &'static str,
    exe_names: &'static [&'static str],
    folder_hints: &'static [&'static str],
}

const EMULATOR_SPECS: &[EmulatorSpec] = &[
    EmulatorSpec {
        name: "PCSX2",
        console: "PlayStation 2",
        exe_names: &["pcsx2-qt.exe", "pcsx2.exe"],
        folder_hints: &["PCSX2", "PS2"],
    },
    EmulatorSpec {
        name: "PPSSPP",
        console: "PSP",
        exe_names: &["PPSSPPWindows64.exe", "PPSSPPWindows.exe"],
        folder_hints: &["PPSSPP", "PSP"],
    },
    EmulatorSpec {
        name: "melonDS",
        console: "Nintendo DS",
        exe_names: &["melonDS.exe"],
        folder_hints: &["melonDS", "NDS", "Nintendo DS"],
    },
    EmulatorSpec {
        name: "DeSmuME",
        console: "Nintendo DS",
        exe_names: &["DeSmuME.exe", "DeSmuME_0.9.13_x64.exe", "DeSmuME_0.9.11_x64.exe"],
        folder_hints: &["DeSmuME", "NDS", "Nintendo DS"],
    },
    EmulatorSpec {
        name: "Dolphin",
        console: "GameCube / Wii",
        exe_names: &["Dolphin.exe"],
        folder_hints: &["Dolphin", "GameCube", "Wii"],
    },
    EmulatorSpec {
        name: "RPCS3",
        console: "PlayStation 3",
        exe_names: &["rpcs3.exe"],
        folder_hints: &["RPCS3", "PS3"],
    },
    EmulatorSpec {
        name: "Ryujinx",
        console: "Nintendo Switch",
        exe_names: &["Ryujinx.exe"],
        folder_hints: &["Ryujinx", "Switch"],
    },
    EmulatorSpec {
        name: "Citra",
        console: "Nintendo 3DS",
        exe_names: &["citra-qt.exe"],
        folder_hints: &["Citra", "3DS"],
    },
    EmulatorSpec {
        name: "mGBA",
        console: "Game Boy Advance",
        exe_names: &["mGBA.exe"],
        folder_hints: &["mGBA", "GBA"],
    },
    EmulatorSpec {
        name: "RetroArch",
        console: "Retro",
        exe_names: &["retroarch.exe"],
        folder_hints: &["RetroArch-Win64", "RetroArch"],
    },
    EmulatorSpec {
        name: "DOSBox",
        console: "DOS",
        exe_names: &["DOSBox.exe"],
        folder_hints: &["DOSBox-0.74-3", "DOSBox"],
    },
];

fn find_exe_in_dir(dir: &Path, exe_names: &[&str]) -> Option<PathBuf> {
    for exe in exe_names {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Búsqueda tolerante (por ejemplo DeSmuME con versión en el nombre)
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let file_name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            for exe in exe_names {
                let prefix = exe.trim_end_matches(".exe").to_lowercase();
                if file_name.ends_with(".exe") && file_name.starts_with(&prefix) {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub struct EmulatorScanner;

impl EmulatorScanner {
    pub fn new() -> Self {
        Self
    }

    /// Detecta emuladores instalados en todos los discos disponibles.
    pub fn detect_installed(&self) -> Vec<DetectedEmulator> {
        let mut found = Vec::new();
        let mut seen_names: HashSet<&str> = HashSet::new();

        let mut search_bases: Vec<PathBuf> = Vec::new();
        for drive in available_drives() {
            search_bases.push(drive.clone());
            for sub in [
                "Program Files",
                "Program Files (x86)",
                "Emuladores",
                "Emulation",
                "Emulators",
                "portable",
                "Games",
                "Juegos",
            ] {
                let p = drive.join(sub);
                if p.exists() {
                    search_bases.push(p);
                }
            }
        }

        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local_app);
            if p.exists() {
                search_bases.push(p);
            }
        }

        for spec in EMULATOR_SPECS {
            if seen_names.contains(spec.name) {
                continue;
            }

            'outer: for base in &search_bases {
                // Coincidencia directa por nombre de carpeta conocida
                for hint in spec.folder_hints {
                    let dir = base.join(hint);
                    if dir.is_dir() {
                        if let Some(exe) = find_exe_in_dir(&dir, spec.exe_names) {
                            found.push(DetectedEmulator {
                                name: spec.name.to_string(),
                                console: spec.console.to_string(),
                                executable: exe,
                            });
                            seen_names.insert(spec.name);
                            break 'outer;
                        }
                    }
                }

                // Coincidencia si el directorio base contiene subcarpetas que empiecen por el nombre del emulador (p. ej. "PCSX2 2.0", "PPSSPP")
                if let Ok(entries) = std::fs::read_dir(base) {
                    for entry in entries.flatten() {
                        let sub = entry.path();
                        if !sub.is_dir() {
                            continue;
                        }
                        let dir_lower = sub
                            .file_name()
                            .map(|s| s.to_string_lossy().to_lowercase())
                            .unwrap_or_default();
                        if spec
                            .folder_hints
                            .iter()
                            .any(|h| dir_lower.contains(&h.to_lowercase()))
                        {
                            if let Some(exe) = find_exe_in_dir(&sub, spec.exe_names) {
                                found.push(DetectedEmulator {
                                    name: spec.name.to_string(),
                                    console: spec.console.to_string(),
                                    executable: exe,
                                });
                                seen_names.insert(spec.name);
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }

        found
    }
}

/* -------------------------------------------------------------------------- */
/*                              ESCANEO COMPLETO                              */
/* -------------------------------------------------------------------------- */

const ROM_EXTENSIONS: &[&str] = &[
    "iso", "cso", "pbp", "bin", "cue", "nsp", "xci", "nsz", "xcz", "gba", "gbc", "nes", "sfc",
    "snes", "md", "gen", "gcm", "wbfs", "ciso", "nkit", "chd", "nds", "3ds", "cia",
];

/// Limpia etiquetas de región/versión en nombres de ROMs/ISOs para mostrar un título limpio
/// y facilitar la descarga de carátulas.
fn clean_rom_name(stem: &str) -> String {
    let mut result = String::with_capacity(stem.len());
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    for ch in stem.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            _ if paren_depth == 0 && bracket_depth == 0 => result.push(ch),
            _ => {}
        }
    }

    let cleaned = result.replace('_', " ").trim().to_string();
    if cleaned.is_empty() {
        stem.trim().to_string()
    } else {
        normalize_game_name(&cleaned)
    }
}

fn infer_rom_console(path: &Path, ext: &str, emulators: &[DetectedEmulator]) -> &'static str {
    let lower_path = path.to_string_lossy().to_lowercase();

    if lower_path.contains("\\psp") || lower_path.contains("ppsspp") {
        return "PSP";
    }
    if lower_path.contains("\\ps2") || lower_path.contains("pcsx2") {
        return "PlayStation 2";
    }
    if lower_path.contains("\\ps3") || lower_path.contains("rpcs3") {
        return "PlayStation 3";
    }
    if lower_path.contains("\\nds")
        || lower_path.contains("nintendo ds")
        || lower_path.contains("melonds")
        || lower_path.contains("desmume")
    {
        return "Nintendo DS";
    }
    if lower_path.contains("\\3ds") || lower_path.contains("citra") {
        return "Nintendo 3DS";
    }
    if lower_path.contains("\\switch") || lower_path.contains("ryujinx") {
        return "Nintendo Switch";
    }
    if lower_path.contains("gamecube") || lower_path.contains("\\wii") || lower_path.contains("dolphin") {
        return "GameCube / Wii";
    }
    if lower_path.contains("\\gba") || lower_path.contains("mgba") {
        return "Game Boy Advance";
    }

    match ext {
        "cso" | "pbp" => "PSP",
        "nds" => "Nintendo DS",
        "3ds" | "cia" => "Nintendo 3DS",
        "gba" | "gbc" => "Game Boy Advance",
        "nsp" | "xci" | "nsz" | "xcz" => "Nintendo Switch",
        "gcm" | "wbfs" | "ciso" | "nkit" => "GameCube / Wii",
        "nes" => "NES",
        "sfc" | "snes" => "SNES",
        "md" | "gen" => "Mega Drive",
        "iso" | "bin" | "cue" | "chd" => {
            if emulators.iter().any(|e| e.console == "PlayStation 2") {
                "PlayStation 2"
            } else if emulators.iter().any(|e| e.console == "PSP") {
                "PSP"
            } else if emulators.iter().any(|e| e.console == "GameCube / Wii") {
                "GameCube / Wii"
            } else {
                "Emulador"
            }
        }
        _ => "Emulador",
    }
}

fn find_emulator_for_console<'a>(
    console: &str,
    emulators: &'a [DetectedEmulator],
) -> Option<&'a DetectedEmulator> {
    emulators
        .iter()
        .find(|e| e.console.eq_ignore_ascii_case(console))
        .or_else(|| emulators.iter().find(|e| e.name == "RetroArch"))
}

fn scan_rom_directory(
    dir: &Path,
    depth: usize,
    emulators: &[DetectedEmulator],
    seen_roms: &mut HashSet<String>,
    games: &mut Vec<DetectedGame>,
) {
    if depth == 0 || !dir.exists() {
        return;
    }

    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_rom_directory(&path, depth - 1, emulators, seen_roms, games);
            continue;
        }

        let extension = match path.extension() {
            Some(e) => e.to_string_lossy().to_lowercase(),
            None => continue,
        };

        if !ROM_EXTENSIONS.contains(&extension.as_str()) {
            continue;
        }

        let rom_key = path.to_string_lossy().to_lowercase();
        if !seen_roms.insert(rom_key) {
            continue;
        }

        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        let console = infer_rom_console(&path, &extension, emulators);
        let mut game = DetectedGame::new(clean_rom_name(&stem), "emulator");
        game.rom_iso_path = Some(path.to_string_lossy().to_string());
        game.console = Some(console.to_string());
        game.release_year = extract_release_year(&stem).or_else(|| known_release_year(&game.name));
        if let Some(emu) = find_emulator_for_console(console, emulators) {
            game.executable_path = Some(emu.executable.to_string_lossy().to_string());
        }
        games.push(game);
    }
}

/// Escanea carpetas de juegos instaladas en los discos del equipo que no tengan acceso directo en el escritorio.
pub struct DiskGameScanner;

impl DiskGameScanner {
    pub fn new() -> Self {
        Self
    }

    fn is_skipped_root_dir(name_lower: &str) -> bool {
        const SKIP: &[&str] = &[
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "users",
            "perflogs",
            "$recycle.bin",
            "system volume information",
            "recovery",
            "atlas-launcher",
            "atlas launcher",
            "descargas",
            "downloads",
            "documents",
            "repos",
            "proyectos python",
            "gamedev",
            "memories",
            "portable",
            "riot games",
            "steam",
            "steamlibrary",
            "epic games",
            "xboxgames",
            "emuladores",
            "emulation",
            "emulators",
            "roms",
            "isos",
            "qbittorrent",
            "iriun webcam",
            "scrcpy-win64-v3.1",
            "stickman project",
            "zapfast",
        ];
        SKIP.iter().any(|s| name_lower == *s) || name_lower.starts_with('.')
    }

    fn is_dev_or_tool_dir(dir: &Path) -> bool {
        dir.join(".git").exists()
            || dir.join("package.json").exists()
            || dir.join("Cargo.toml").exists()
            || dir.join(".venv").exists()
            || dir.join("project.godot").exists()
    }

    fn pick_exe_in_dir(search_dir: &Path, folder_name: &str) -> Option<PathBuf> {
        let entries = std::fs::read_dir(search_dir).ok()?;
        let folder_clean: String = folder_name
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();

        let mut candidates: Vec<(i32, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let is_exe = p
                .extension()
                .map(|e| e.eq_ignore_ascii_case("exe"))
                .unwrap_or(false);
            if !is_exe {
                continue;
            }

            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if is_non_game_shortcut(&stem, &p) || is_non_game_shortcut(folder_name, &p) {
                continue;
            }

            let stem_clean: String = stem
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            let mut score = 0;
            if !folder_clean.is_empty()
                && (stem_clean == folder_clean
                    || folder_clean.contains(&stem_clean)
                    || stem_clean.contains(&folder_clean))
            {
                score += 10;
            }
            if stem_clean == "gamelaunchhelper" {
                score += 8;
            }
            if stem_clean.contains("setup") || stem_clean.contains("config") {
                score -= 5;
            }
            candidates.push((score, p));
        }

        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        candidates.into_iter().next().map(|(_, p)| p)
    }

    fn pick_main_exe(folder: &Path, folder_name: &str) -> Option<PathBuf> {
        if let Some(exe) = Self::pick_exe_in_dir(folder, folder_name) {
            return Some(exe);
        }

        // Diseños habituales cuando el ejecutable vive en una subcarpeta (XboxGames/Content, bin, Binaries...)
        for sub in ["Content", "bin", "Binaries"] {
            let candidate_dir = folder.join(sub);
            if candidate_dir.is_dir() {
                if let Some(exe) = Self::pick_exe_in_dir(&candidate_dir, folder_name) {
                    return Some(exe);
                }
            }
        }

        // Si el juego tiene una única subcarpeta anidada (p. ej. CarpetaJuego/CarpetaJuego/Juego.exe)
        if let Ok(entries) = std::fs::read_dir(folder) {
            let subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            if subdirs.len() == 1 {
                if let Some(exe) = Self::pick_exe_in_dir(&subdirs[0], folder_name) {
                    return Some(exe);
                }
            }
        }

        None
    }

    pub fn scan(&self, already_detected_exes: &HashSet<String>) -> Vec<DetectedGame> {
        let mut games = Vec::new();
        let mut seen = already_detected_exes.clone();

        for drive in available_drives() {
            let mut containers: Vec<(PathBuf, bool)> = Vec::new();
            for sub in [
                "Games",
                "Juegos",
                "XboxGames",
                "Program Files (x86)\\Games",
                "Program Files\\Games",
            ] {
                let p = drive.join(sub);
                if p.is_dir() {
                    containers.push((p, true));
                }
            }
            // En discos distintos de C:\ revisar también carpetas de juegos en la raíz
            if !drive.to_string_lossy().to_ascii_uppercase().starts_with("C:") {
                containers.push((drive.clone(), false));
            }

            for (container, include_subfolders) in containers {
                let Ok(entries) = std::fs::read_dir(&container) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let dir = entry.path();
                    if !dir.is_dir() {
                        continue;
                    }
                    let folder_name = dir
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let lower = folder_name.to_lowercase();
                    if Self::is_skipped_root_dir(&lower) || Self::is_dev_or_tool_dir(&dir) {
                        continue;
                    }
                    if !include_subfolders && is_non_game_shortcut(&folder_name, &dir) {
                        continue;
                    }

                    // Si ya detectamos un ejecutable dentro de esta carpeta (ej. vía Escritorio/Steam), no buscar otro secundario
                    let dir_prefix = format!(
                        "{}\\",
                        dir.to_string_lossy().trim_end_matches('\\').to_lowercase()
                    );
                    if already_detected_exes
                        .iter()
                        .any(|exe| exe.starts_with(&dir_prefix))
                    {
                        continue;
                    }

                    if let Some(exe) = Self::pick_main_exe(&dir, &folder_name) {
                        let exe_key = exe.to_string_lossy().to_lowercase();
                        if seen.insert(exe_key) {
                            let clean_title = strip_release_noise(&folder_name);
                            let mut game =
                                DetectedGame::new(normalize_game_name(&clean_title), "custom");
                            game.executable_path = Some(exe.to_string_lossy().to_string());
                            game.console = Some("PC".to_string());
                            game.release_year = extract_release_year(&folder_name)
                                .or_else(|| known_release_year(&game.name));
                            games.push(game);
                        }
                    }
                }
            }
        }

        games
    }
}

pub fn full_scan() -> ScanOutcome {
    let mut games = Vec::new();
    let mut errors = Vec::new();
    let mut platforms_scanned = Vec::new();

    let emulator_scanner = EmulatorScanner::new();
    let installed_emulators = emulator_scanner.detect_installed();

    // 1. El escritorio es lo primero en escanearse (absorbe accesos directos de juegos)
    let mut detected_exes: HashSet<String> = HashSet::new();
    match DesktopScanner::new().scan() {
        Ok(mut found) => {
            for g in &found {
                if let Some(exe) = &g.executable_path {
                    detected_exes.insert(exe.to_lowercase());
                }
            }
            platforms_scanned.push("desktop".to_string());
            games.append(&mut found);
        }
        Err(e) => errors.push(format!("Escritorio: {}", e)),
    }

    match SteamScanner::new().scan() {
        Ok(mut found) => {
            platforms_scanned.push("steam".to_string());
            games.append(&mut found);
        }
        Err(e) => errors.push(format!("Steam: {}", e)),
    }

    match EpicScanner::new().scan() {
        Ok(mut found) => {
            for g in &found {
                if let Some(exe) = &g.executable_path {
                    detected_exes.insert(exe.to_lowercase());
                }
            }
            platforms_scanned.push("epic".to_string());
            games.append(&mut found);
        }
        Err(e) => errors.push(format!("Epic: {}", e)),
    }

    match GogScanner::new().scan() {
        Ok(mut found) => {
            for g in &found {
                if let Some(exe) = &g.executable_path {
                    detected_exes.insert(exe.to_lowercase());
                }
            }
            platforms_scanned.push("gog".to_string());
            games.append(&mut found);
        }
        Err(e) => errors.push(format!("GOG: {}", e)),
    }

    match RiotScanner::new().scan() {
        Ok(mut found) => {
            if !found.is_empty() {
                platforms_scanned.push("riot".to_string());
                games.append(&mut found);
            }
        }
        Err(e) => errors.push(format!("Riot: {}", e)),
    }

    // 2. Escanear el resto del equipo buscando juegos instalados sin acceso directo
    let mut disk_games = DiskGameScanner::new().scan(&detected_exes);
    if !disk_games.is_empty() {
        platforms_scanned.push("disk".to_string());
        games.append(&mut disk_games);
    }

    // 3. Escanear ROMs/ISOs en todos los discos y dentro de los emuladores detectados
    let mut rom_roots: Vec<PathBuf> = Vec::new();
    for drive in available_drives() {
        for sub in [
            "Emuladores",
            "Emulation",
            "Emulators",
            "ROMs",
            "Roms",
            "ISOs",
            "Games\\ROMs",
            "Games\\ISOs",
            "Juegos\\ROMs",
            "Juegos\\ISOs",
        ] {
            let p = drive.join(sub);
            if p.exists() {
                rom_roots.push(p);
            }
        }
    }
    for emu in &installed_emulators {
        if let Some(parent) = emu.executable.parent() {
            for sub in ["games", "roms", "isos", "Games", "ROMs", "ISOs"] {
                let p = parent.join(sub);
                if p.exists() && !rom_roots.contains(&p) {
                    rom_roots.push(p);
                }
            }
        }
    }

    let mut rom_games = Vec::new();
    let mut seen_roms: HashSet<String> = HashSet::new();
    for root in rom_roots {
        scan_rom_directory(
            &root,
            5,
            &installed_emulators,
            &mut seen_roms,
            &mut rom_games,
        );
    }
    if !rom_games.is_empty() {
        platforms_scanned.push("emulator".to_string());
        games.append(&mut rom_games);
    }

    // Asignar saga a todos los juegos detectados
    for game in &mut games {
        game.saga = crate::sagas::detect_saga(&game.name).map(|s| s.to_string());
    }

    let result = ScanResult {
        games_found: games.len(),
        emulators_found: installed_emulators.len(),
        platforms_scanned,
        errors,
    };

    ScanOutcome { result, games }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acf_value_extraction() {
        let content = "\"AppState\"\n{\n\t\"appid\"\t\t\"123\"\n\t\"name\"\t\t\"Test Game\"\n}";
        assert_eq!(extract_acf_value(content, "appid").as_deref(), Some("123"));
        assert_eq!(
            extract_acf_value(content, "name").as_deref(),
            Some("Test Game")
        );
    }

    #[test]
    fn vdf_paths_extraction() {
        let content = "\"libraryfolders\"\n{\n \"0\" { \"path\" \"C:\\\\Games\" }\n}";
        assert_eq!(extract_vdf_paths(content), vec!["C:\\Games".to_string()]);
    }

    #[test]
    fn game_url_shortcut_detection() {
        let steam_url = "[InternetShortcut]\nURL=steam://rungameid/1091500\nIconIndex=0\n";
        assert!(is_game_url_shortcut(steam_url));

        let epic_url = "[InternetShortcut]\r\n  url=com.epicgames.launcher://apps/Fortnite?action=launch&silent=true\r\n";
        assert!(is_game_url_shortcut(epic_url));

        let web_url = "[InternetShortcut]\nURL=https://github.com/gab8mar/Atlas-Launcher\n";
        assert!(!is_game_url_shortcut(web_url));
    }

    #[test]
    fn normalizes_known_aliases_and_rom_names() {
        assert_eq!(
            normalize_game_name("Age of Pirates 2"),
            "Age of Pirates 2: City of Abandoned Ships"
        );
        assert_eq!(
            normalize_game_name("TEW2010"),
            "Total Extreme Wrestling 2010"
        );
        assert_eq!(
            clean_rom_name("God of War (USA) [SCUS-97399]"),
            "God of War"
        );
        assert_eq!(
            clean_rom_name("Dragon Ball Z - Budokai Tenkaichi 3 (2007)"),
            "Dragon Ball Z: Budokai Tenkaichi 3"
        );
        assert_eq!(
            normalize_game_name("Ben 10 POE"),
            "Ben 10: Protector of Earth"
        );
        assert_eq!(
            normalize_game_name("DBZ BT3 VL Final"),
            "Dragon Ball Z: Budokai Tenkaichi 3"
        );
        assert_eq!(
            normalize_game_name("Mortal Kombat SM"),
            "Mortal Kombat: Shaolin Monks"
        );
        assert_eq!(
            normalize_game_name("SD vs Raw 2011"),
            "WWE SmackDown vs. Raw 2011"
        );
        assert_eq!(
            normalize_game_name("Simpsons Hit & Run 0.1.6 WD"),
            "The Simpsons: Hit & Run"
        );
        assert_eq!(
            normalize_game_name("Pac-Man Rally"),
            "Pac-Man World Rally"
        );
    }

    #[test]
    fn extracts_release_year_and_filters_crash_reporters() {
        assert_eq!(
            extract_release_year("Grand Theft Auto - San Andreas (2004)"),
            Some(2004)
        );
        assert_eq!(
            extract_release_year("WWE SmackDown vs. Raw 2011 (2010)"),
            Some(2010)
        );
        assert_eq!(extract_release_year("Crash of the Titans"), None);
        assert!(is_non_game_shortcut(
            "crash_reporter",
            Path::new("D:\\Football Manager 2023\\crash_reporter.exe")
        ));
    }

    #[test]
    fn strips_release_noise_from_folder_names() {
        assert_eq!(
            strip_release_noise("Death Road to Canada v23.07.2018-PiviGames.blog"),
            "Death Road to Canada"
        );
        assert_eq!(
            strip_release_noise("Total.Extreme.Wrestling.2010"),
            "Total Extreme Wrestling 2010"
        );
        assert_eq!(
            strip_release_noise("Grand Theft Auto V"),
            "Grand Theft Auto V"
        );
        assert_eq!(
            strip_release_noise("WWE SmackDown vs. Raw 2011"),
            "WWE SmackDown vs Raw 2011"
        );
    }

    #[test]
    fn detects_godot_editor_shortcuts() {
        assert!(is_godot_editor_shortcut(
            "Abrir Zommunity en Godot",
            Some("-e --path \"E:\\Zommunity\"")
        ));
        assert!(is_godot_editor_shortcut("Godot", None));
        assert!(!is_godot_editor_shortcut(
            "Jugar Zommunity",
            Some("--path \"E:\\Zommunity\"")
        ));
    }
}
