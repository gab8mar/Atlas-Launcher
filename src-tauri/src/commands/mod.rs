use tauri::{command, AppHandle, Emitter, Manager, State};

use crate::database::{self, DbState, GameRow, MetadataUpsert};
use crate::launcher;
use crate::metadata;
use crate::sagas::{self, GroupingResult};
use crate::scanners::{self, DetectedGame, ScanResult};
use crate::updater;

/// Progreso de la descarga masiva de portadas.
const METADATA_PROGRESS_EVENT: &str = "atlas-metadata-progress";
const PLAYTIME_UPDATED_EVENT: &str = "atlas-playtime-updated";

/// Carpeta donde se guardan las imágenes descargadas (visible por el protocolo asset).
fn covers_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("covers"))
        .unwrap_or_else(|_| metadata::config_dir().join("covers"))
}

/// Resultado de enriquecer un juego con metadatos externos.
#[derive(Debug, serde::Serialize)]
pub struct MetadataFetchResult {
    pub game_id: i64,
    pub source: Option<String>,
    pub release_year: Option<i32>,
    pub console: Option<String>,
    pub genre: Option<String>,
    pub rating: Option<f64>,
    pub cover_path: Option<String>,
    pub banner_path: Option<String>,
    pub logo_path: Option<String>,
    pub warnings: Vec<String>,
}

/// Resultado de la descarga masiva de portadas.
#[derive(Debug, Default, serde::Serialize)]
pub struct MetadataBulkResult {
    pub total: usize,
    pub updated: usize,
    pub failed: usize,
}

/// Progreso enviado al frontend durante la descarga masiva.
#[derive(Debug, Clone, serde::Serialize)]
struct MetadataProgress {
    processed: usize,
    total: usize,
    game_id: i64,
    name: String,
    cover_path: Option<String>,
    error: Option<String>,
}

/// Ajustes de metadatos visibles desde la interfaz (nunca devuelve secretos).
#[derive(Debug, serde::Serialize)]
pub struct MetadataSettingsView {
    pub igdb_client_id: Option<String>,
    pub igdb_configured: bool,
    pub steamgriddb_configured: bool,
    pub credentials_path: String,
}

fn settings_view() -> MetadataSettingsView {
    let credentials = metadata::load_credentials();
    let igdb_configured = credentials.has_igdb();
    let steamgriddb_configured = credentials.has_steamgriddb();

    MetadataSettingsView {
        igdb_client_id: credentials.igdb_client_id,
        igdb_configured,
        steamgriddb_configured,
        credentials_path: metadata::config_dir()
            .join("metadata.json")
            .to_string_lossy()
            .to_string(),
    }
}

async fn download_optional(
    client: &metadata::MetadataClient,
    url: Option<&str>,
    game_id: i64,
    kind: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let url = url?;
    match client.download_art(url, game_id, kind).await {
        Ok(path) => Some(path.to_string_lossy().to_string()),
        Err(err) => {
            warnings.push(format!("{}: {}", kind, err));
            None
        }
    }
}

/// Busca y guarda metadatos/arte de un juego concreto.
async fn enrich_game(
    client: &metadata::MetadataClient,
    pool: &sqlx::SqlitePool,
    game_id: i64,
    name: &str,
    known_release_year: Option<i32>,
) -> Result<MetadataFetchResult, String> {
    let mut warnings = Vec::new();

    let mut info = None;
    if client.has_igdb() {
        match client.search_igdb(name, known_release_year).await {
            Ok(found) => info = found,
            Err(err) => warnings.push(format!("IGDB: {}", err)),
        }
    }

    let effective_year = info
        .as_ref()
        .and_then(|m| m.release_year)
        .or(known_release_year);

    let mut artwork = None;
    if client.has_steamgriddb() {
        match client.search_steamgriddb(name, effective_year).await {
            Ok(found) => artwork = found,
            Err(err) => warnings.push(format!("SteamGridDB: {}", err)),
        }
    }

    // Portadas verticales curadas (prioritarias sobre Steam Store / Wikipedia para evitar portadas múltiples o erróneas)
    if artwork.as_ref().and_then(|a| a.cover_url.as_ref()).is_none()
        && info.as_ref().and_then(|m| m.cover_url.as_ref()).is_none()
    {
        if let Some(known_url) = metadata::known_portrait_cover(name) {
            let known_art = metadata::Artwork {
                cover_url: Some(known_url.to_string()),
                banner_url: None,
                logo_url: None,
            };
            if artwork.is_none() {
                artwork = Some(known_art);
            } else if let Some(ref mut art) = artwork {
                art.cover_url = known_art.cover_url;
            }
        }
    }

    // Si no hay portada de IGDB o SteamGridDB, consultar Steam Store (solo carátulas verticales 600x900)
    if artwork.as_ref().and_then(|a| a.cover_url.as_ref()).is_none()
        && info.as_ref().and_then(|m| m.cover_url.as_ref()).is_none()
    {
        if let Ok(Some(steam_art)) = client.search_steam_store(name, effective_year).await {
            if artwork.is_none() {
                artwork = Some(steam_art);
            } else if let Some(ref mut art) = artwork {
                art.cover_url = steam_art.cover_url;
            }
        }
    }

    // Respaldo final para juegos de consola/PS2 o fuera de Steam: Wikipedia box art (usando año si existe)
    if artwork.as_ref().and_then(|a| a.cover_url.as_ref()).is_none()
        && info.as_ref().and_then(|m| m.cover_url.as_ref()).is_none()
    {
        if let Ok(Some(wiki_art)) = client.search_wikipedia_cover(name, effective_year).await {
            if artwork.is_none() {
                artwork = Some(wiki_art);
            } else if let Some(ref mut art) = artwork {
                art.cover_url = wiki_art.cover_url;
            }
        }
    }

    // Último recurso: header horizontal de Steam Store si no existe portada vertical en ninguna fuente
    if artwork.as_ref().and_then(|a| a.cover_url.as_ref()).is_none()
        && info.as_ref().and_then(|m| m.cover_url.as_ref()).is_none()
    {
        if let Ok(Some(header_art)) = client.search_steam_store_header(name).await {
            if artwork.is_none() {
                artwork = Some(header_art);
            } else if let Some(ref mut art) = artwork {
                art.cover_url = header_art.cover_url;
            }
        }
    }

    if info.is_none() && artwork.is_none() {
        return Err(if warnings.is_empty() {
            format!("Sin resultados para \"{}\"", name)
        } else {
            warnings.join(" · ")
        });
    }

    let cover_url = artwork
        .as_ref()
        .and_then(|art| art.cover_url.as_deref())
        .or_else(|| info.as_ref().and_then(|meta| meta.cover_url.as_deref()))
        .map(|url| url.to_string());
    let banner_url = artwork
        .as_ref()
        .and_then(|art| art.banner_url.clone())
        .or_else(|| info.as_ref().and_then(|meta| meta.banner_url.clone()));
    let logo_url = artwork
        .as_ref()
        .and_then(|art| art.logo_url.clone())
        .or_else(|| info.as_ref().and_then(|meta| meta.logo_url.clone()));

    let cover_path = download_optional(
        client,
        cover_url.as_deref(),
        game_id,
        "cover",
        &mut warnings,
    )
    .await;
    let banner_path = download_optional(
        client,
        banner_url.as_deref(),
        game_id,
        "banner",
        &mut warnings,
    )
    .await;
    let logo_path =
        download_optional(client, logo_url.as_deref(), game_id, "logo", &mut warnings).await;

    let release_year = info.as_ref().and_then(|meta| meta.release_year);
    let console = info.as_ref().and_then(|meta| meta.console.as_deref());
    let genre = info.as_ref().and_then(|meta| meta.genre.clone());
    let rating = info.as_ref().and_then(|meta| meta.rating);
    let source = info
        .as_ref()
        .map(|meta| meta.source.clone())
        .or_else(|| artwork.as_ref().map(|_| "steamgriddb".to_string()));

    database::apply_game_metadata(
        pool,
        game_id,
        release_year,
        console,
        cover_path.as_deref(),
        banner_path.as_deref(),
        logo_path.as_deref(),
    )
    .await
    .map_err(|e| format!("No se pudo actualizar el juego: {}", e))?;

    let record = MetadataUpsert {
        source: source.as_deref().unwrap_or("steamgriddb"),
        external_id: info.as_ref().and_then(|meta| meta.external_id.as_deref()),
        raw_json: info.as_ref().and_then(|meta| meta.raw_json.as_deref()),
        cover_url: cover_url.as_deref(),
        banner_url: banner_url.as_deref(),
        logo_url: logo_url.as_deref(),
        release_year,
        console,
        developer: info.as_ref().and_then(|meta| meta.developer.as_deref()),
        publisher: info.as_ref().and_then(|meta| meta.publisher.as_deref()),
        genre: genre.as_deref(),
        rating,
    };

    database::upsert_game_metadata(pool, game_id, &record)
        .await
        .map_err(|e| format!("No se pudo guardar la caché de metadatos: {}", e))?;

    Ok(MetadataFetchResult {
        game_id,
        source,
        release_year,
        console: console.map(|value| value.to_string()),
        genre,
        rating,
        cover_path,
        banner_path,
        logo_path,
        warnings,
    })
}


/// Lanza la descarga automática de portadas en segundo plano.
pub fn trigger_background_metadata_fetch(app: AppHandle, pool: sqlx::SqlitePool) {
    let client = metadata::MetadataClient::new(covers_dir(&app));

    tauri::async_runtime::spawn(async move {
        // Obtenemos los juegos sin carátula (hasta 100 de forma continua y gradual)
        let targets = match database::list_games_without_cover(&pool, 100).await {
            Ok(list) => list,
            Err(_) => return,
        };

        if targets.is_empty() {
            return;
        }

        let total = targets.len();
        for (idx, (game_id, name, release_year)) in targets.into_iter().enumerate() {
            let outcome = enrich_game(&client, &pool, game_id, &name, release_year).await;
            let (cover_path, error) = match outcome {
                Ok(fetched) => (fetched.cover_path, None),
                Err(err) => (None, Some(err)),
            };

            let _ = app.emit(
                METADATA_PROGRESS_EVENT,
                MetadataProgress {
                    processed: idx + 1,
                    total,
                    game_id,
                    name,
                    cover_path,
                    error,
                },
            );

            // Pausa breve para evitar saturar rate limits de las APIs (p. ej. Wikimedia HTTP 429)
            tokio::time::sleep(std::time::Duration::from_millis(650)).await;
        }
    });
}

/// Comando: Inicializar base de datos
#[command]
pub async fn init_database(state: State<'_, DbState>) -> Result<String, String> {
    database::init(&state)
        .await
        .map(|_| "Base de datos inicializada".to_string())
        .map_err(|e| format!("Error inicializando DB: {}", e))
}

/// Comando: Ejecutar escaneo completo y guardar resultados
#[command]
pub async fn scan_libraries(app: AppHandle, state: State<'_, DbState>) -> Result<ScanResult, String> {
    let mut outcome = tokio::task::spawn_blocking(scanners::full_scan)
        .await
        .map_err(|e| format!("Error en escaneo: {}", e))?;

    let cache_dir = covers_dir(&app);
    for game in &mut outcome.games {
        let Some(ref path_str) = game.cover_path else {
            continue;
        };
        if path_str.starts_with("http://") || path_str.starts_with("https://") {
            continue;
        }
        let src = std::path::Path::new(path_str);
        if src.is_file() && !src.starts_with(&cache_dir) {
            let hash_src = format!("{}|{}|{}", game.platform, game.name, src.to_string_lossy());
            let stem = format!(
                "local-{}",
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, hash_src.as_bytes()).simple()
            );
            match metadata::import_local_cover(src, &cache_dir, &stem) {
                Ok(dest) => {
                    game.cover_path = Some(dest.to_string_lossy().to_string());
                }
                Err(err) => {
                    tracing::warn!("No se pudo importar la carátula local {:?}: {}", src, err);
                }
            }
        }
    }

    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let mut result = outcome.result;
    match database::save_games(pool, &outcome.games).await {
        Ok(saved) => {
            result.games_found = saved;
            // Enriquecer automáticamente portadas y metadatos en segundo plano
            trigger_background_metadata_fetch(app, pool.clone());
        }
        Err(e) => result
            .errors
            .push(format!("No se pudo guardar el escaneo: {}", e)),
    }

    Ok(result)
}

/// Comando: Listar todos los juegos instalados
#[command]
pub async fn list_games(state: State<'_, DbState>) -> Result<Vec<GameRow>, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    database::list_games(pool)
        .await
        .map_err(|e| format!("Error leyendo juegos: {}", e))
}

/// Comando: Obtener juegos agrupados por saga
#[command]
pub async fn get_games_by_saga(state: State<'_, DbState>) -> Result<GroupingResult, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let rows = database::list_games(pool)
        .await
        .map_err(|e| format!("Error leyendo juegos: {}", e))?;

    let detected: Vec<DetectedGame> = rows
        .into_iter()
        .map(|row| DetectedGame {
            name: row.name,
            platform: row.platform,
            executable_path: if row.executable_path.is_empty() {
                None
            } else {
                Some(row.executable_path)
            },
            arguments: row.arguments,
            rom_iso_path: row.rom_iso_path,
            saga: row.saga,
            console: row.console,
            release_year: row.release_year,
            cover_path: row.cover_path,
        })
        .collect();

    Ok(sagas::group_by_saga(&detected))
}

/// Comando: Actualizar información de un juego manualmente
#[command]
pub async fn update_game(
    state: State<'_, DbState>,
    id: i64,
    name: String,
    saga: Option<String>,
    release_year: Option<i32>,
    console: Option<String>,
    executable_path: String,
    arguments: Option<String>,
    cover_path: Option<String>,
) -> Result<String, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    database::update_game(
        pool,
        id,
        &name,
        saga.as_deref(),
        release_year,
        console.as_deref(),
        &executable_path,
        arguments.as_deref(),
        cover_path.as_deref(),
    )
    .await
    .map(|_| "Juego actualizado".to_string())
    .map_err(|e| format!("Error actualizando juego: {}", e))
}

/// Comando: Añadir juego manual
#[command]
pub async fn add_custom_game(
    state: State<'_, DbState>,
    name: String,
    platform: Option<String>,
    executable_path: String,
    arguments: Option<String>,
    saga: Option<String>,
    console: Option<String>,
    release_year: Option<i32>,
    cover_path: Option<String>,
) -> Result<i64, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let platform = platform.unwrap_or_else(|| "custom".to_string());

    database::add_custom_game(
        pool,
        &name,
        &platform,
        &executable_path,
        arguments.as_deref(),
        saga.as_deref(),
        console.as_deref(),
        release_year,
        cover_path.as_deref(),
    )
    .await
    .map_err(|e| format!("Error agregando juego: {}", e))
}

/// Comando: Eliminar juego
#[command]
pub async fn delete_game(state: State<'_, DbState>, id: i64) -> Result<String, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    database::delete_game(pool, id)
        .await
        .map(|_| "Juego eliminado".to_string())
        .map_err(|e| format!("Error eliminando juego: {}", e))
}

/// Comando: Guardar carátula personalizada (desde URL o Base64/Bytes)
#[command]
pub async fn save_game_cover(
    app: AppHandle,
    state: State<'_, DbState>,
    game_id: i64,
    source_url_or_path: String,
) -> Result<String, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let client = metadata::MetadataClient::new(covers_dir(&app));
    let saved_path = if source_url_or_path.starts_with("http://")
        || source_url_or_path.starts_with("https://")
    {
        client
            .download_cover(&source_url_or_path, game_id)
            .await
            .map_err(|e| format!("Error descargando carátula: {}", e))?
    } else {
        std::path::PathBuf::from(&source_url_or_path)
    };

    let path_str = saved_path.to_string_lossy().to_string();

    sqlx::query("UPDATE games SET cover_path = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2")
        .bind(&path_str)
        .bind(game_id)
        .execute(pool)
        .await
        .map_err(|e| format!("Error guardando ruta de carátula: {}", e))?;

    Ok(path_str)
}

/// Comando: Buscar y descargar metadatos/portada de un juego
#[command]
pub async fn fetch_game_metadata(
    app: AppHandle,
    state: State<'_, DbState>,
    game_id: i64,
) -> Result<MetadataFetchResult, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let (name, _, release_year) = database::game_name_and_cover(pool, game_id)
        .await
        .map_err(|e| format!("Error leyendo el juego: {}", e))?
        .ok_or_else(|| "El juego ya no existe en la biblioteca".to_string())?;

    let client = metadata::MetadataClient::new(covers_dir(&app));
    enrich_game(&client, pool, game_id, &name, release_year).await
}

/// Comando: Descargar portadas de los juegos que aún no tienen una (o todas si `force = true`)
#[command]
pub async fn fetch_missing_covers(
    app: AppHandle,
    state: State<'_, DbState>,
    limit: Option<i64>,
    force: Option<bool>,
) -> Result<MetadataBulkResult, String> {
    let pool = state
        .pool()
        .await
        .map_err(|e| format!("Error abriendo base de datos: {}", e))?;

    let client = metadata::MetadataClient::new(covers_dir(&app));
    let max = limit.unwrap_or(100).clamp(1, 200);
    let targets = database::list_games_for_metadata(pool, max, force.unwrap_or(false))
        .await
        .map_err(|e| format!("Error leyendo la biblioteca: {}", e))?;

    let mut result = MetadataBulkResult {
        total: targets.len(),
        ..MetadataBulkResult::default()
    };

    for (processed, (game_id, name, release_year)) in targets.into_iter().enumerate() {
        let outcome = enrich_game(&client, pool, game_id, &name, release_year).await;

        let (cover_path, error) = match outcome {
            Ok(fetched) => {
                result.updated += 1;
                (fetched.cover_path, None)
            }
            Err(err) => {
                result.failed += 1;
                (None, Some(err))
            }
        };

        let _ = app.emit(
            METADATA_PROGRESS_EVENT,
            MetadataProgress {
                processed: processed + 1,
                total: result.total,
                game_id,
                name,
                cover_path,
                error,
            },
        );
    }

    Ok(result)
}

/// Comando: Leer la configuración actual de las APIs de metadatos
#[command]
pub fn get_metadata_settings() -> MetadataSettingsView {
    settings_view()
}

/// Comando: Guardar las claves de IGDB/SteamGridDB
#[command]
pub fn save_metadata_settings(
    app: AppHandle,
    igdb_client_id: Option<String>,
    igdb_client_secret: Option<String>,
    steamgriddb_api_key: Option<String>,
    clear: Option<bool>,
) -> Result<MetadataSettingsView, String> {
    let mut credentials = metadata::load_saved_credentials();

    if clear.unwrap_or(false) {
        credentials = metadata::MetadataCredentials::default();
    } else {
        let assign = |slot: &mut Option<String>, value: Option<String>| {
            if let Some(value) = value {
                let value = value.trim().to_string();
                if !value.is_empty() {
                    *slot = Some(value);
                }
            }
        };

        assign(&mut credentials.igdb_client_id, igdb_client_id);
        assign(&mut credentials.igdb_client_secret, igdb_client_secret);
        assign(&mut credentials.steamgriddb_api_key, steamgriddb_api_key);
    }

    metadata::save_credentials(&credentials)?;

    // Si se acaban de guardar credenciales válidas, iniciar descarga en segundo plano automáticamente
    if credentials.is_configured() {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app_handle.state::<DbState>();
            if let Ok(pool) = state.pool().await {
                trigger_background_metadata_fetch(app_handle.clone(), pool.clone());
            }
        });
    }

    Ok(settings_view())
}

static LAST_LAUNCH: std::sync::OnceLock<std::sync::Mutex<Option<(String, std::time::Instant)>>> =
    std::sync::OnceLock::new();
static ACTIVE_TRACKERS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<i64>>> =
    std::sync::OnceLock::new();

fn try_register_tracker(game_id: i64) -> bool {
    let lock = ACTIVE_TRACKERS.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.insert(game_id)
}

fn unregister_tracker(game_id: i64) {
    if let Some(lock) = ACTIVE_TRACKERS.get() {
        if let Ok(mut guard) = lock.lock() {
            guard.remove(&game_id);
        }
    }
}

fn game_root_dir_lower(executable: &str) -> Option<String> {
    let path = std::path::Path::new(executable);
    let mut dir = path.parent()?;
    for _ in 0..2 {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if matches!(
            name.as_str(),
            "win32" | "win64" | "x64" | "x86" | "bin" | "binaries" | "content"
        ) {
            if let Some(parent) = dir.parent() {
                dir = parent;
                continue;
            }
        }
        break;
    }
    let s = dir.to_string_lossy().trim_end_matches('\\').to_lowercase();
    if s.len() <= 3 {
        None
    } else {
        Some(format!("{}\\", s))
    }
}

#[derive(Clone)]
struct TrackerTarget {
    pid: Option<u32>,
    watch_names: Vec<String>,
    root_dir_prefix: Option<String>,
}

fn build_tracker_target(
    pid: Option<u32>,
    executable: &str,
    arguments: Option<&str>,
    is_emulated: bool,
) -> TrackerTarget {
    let exe_lower = executable.to_lowercase();
    let args_lower = arguments.unwrap_or("").to_lowercase();

    if is_emulated {
        return TrackerTarget {
            pid,
            watch_names: Vec::new(),
            root_dir_prefix: None,
        };
    }

    if exe_lower.contains("riotclient") || args_lower.contains("--launch-product=") {
        let watch_names = if args_lower.contains("valorant") {
            vec!["valorant-win64-shipping.exe".to_string(), "valorant.exe".to_string()]
        } else if args_lower.contains("bacon") {
            vec!["lor.exe".to_string()]
        } else {
            // League of Legends: rastrear el cliente del juego y las partidas, NO RiotClientServices.exe
            vec![
                "league of legends.exe".to_string(),
                "leagueclientux.exe".to_string(),
                "leagueclient.exe".to_string(),
            ]
        };
        return TrackerTarget {
            pid: None,
            watch_names,
            root_dir_prefix: None,
        };
    }

    if exe_lower.contains("roblox") {
        return TrackerTarget {
            pid: None,
            watch_names: vec![
                "robloxplayerbeta.exe".to_string(),
                "robloxplayerlauncher.exe".to_string(),
            ],
            root_dir_prefix: None,
        };
    }

    TrackerTarget {
        pid,
        watch_names: Vec::new(),
        root_dir_prefix: game_root_dir_lower(executable),
    }
}

fn is_target_running(sys: &mut sysinfo::System, target: &TrackerTarget) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, UpdateKind};

    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );

    if let Some(p) = target.pid {
        if sys.process(Pid::from_u32(p)).is_some() {
            return true;
        }
    }

    if !target.watch_names.is_empty() {
        for proc_item in sys.processes().values() {
            let pname = proc_item.name().to_string_lossy().to_lowercase();
            if target.watch_names.iter().any(|w| pname == *w) {
                return true;
            }
        }
    }

    if let Some(prefix) = &target.root_dir_prefix {
        for proc_item in sys.processes().values() {
            if let Some(exe_path) = proc_item.exe() {
                let exe_str = exe_path.to_string_lossy().to_lowercase();
                if exe_str.starts_with(prefix) && !exe_str.contains("crash") {
                    return true;
                }
            }
        }
    }

    false
}

fn spawn_playtime_tracker(
    app: AppHandle,
    pool: sqlx::SqlitePool,
    game_id: i64,
    pid: Option<u32>,
    executable: String,
    arguments: Option<String>,
    is_emulated: bool,
) {
    if !try_register_tracker(game_id) {
        return;
    }

    let target = build_tracker_target(pid, &executable, arguments.as_deref(), is_emulated);
    tauri::async_runtime::spawn(async move {
        let mut sys = sysinfo::System::new();

        // Esperar hasta 120s a que aparezca el proceso real del juego
        let mut detected = false;
        for _ in 0..24 {
            let target_clone = target.clone();
            let (alive, returned_sys) = tokio::task::spawn_blocking(move || {
                let mut s = sys;
                let alive = is_target_running(&mut s, &target_clone);
                (alive, s)
            })
            .await
            .unwrap_or_else(|_| (false, sysinfo::System::new()));
            sys = returned_sys;

            if alive {
                detected = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }

        if !detected {
            unregister_tracker(game_id);
            return;
        }

        let start = std::time::Instant::now();
        let mut recorded_minutes: i64 = 0;

        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;

            let target_clone = target.clone();
            let (alive, returned_sys) = tokio::task::spawn_blocking(move || {
                let mut s = sys;
                let alive = is_target_running(&mut s, &target_clone);
                (alive, s)
            })
            .await
            .unwrap_or_else(|_| (false, sysinfo::System::new()));
            sys = returned_sys;

            let elapsed_mins = (start.elapsed().as_secs() / 60) as i64;
            if elapsed_mins > recorded_minutes {
                let delta = elapsed_mins - recorded_minutes;
                if database::record_playtime(&pool, game_id, delta).await.is_ok() {
                    recorded_minutes = elapsed_mins;
                    let _ = app.emit(PLAYTIME_UPDATED_EVENT, game_id);
                }
            }

            if !alive {
                let remaining_secs = start
                    .elapsed()
                    .as_secs()
                    .saturating_sub((recorded_minutes as u64) * 60);
                if remaining_secs >= 30 {
                    if database::record_playtime(&pool, game_id, 1).await.is_ok() {
                        let _ = app.emit(PLAYTIME_UPDATED_EVENT, game_id);
                    }
                }
                break;
            }
        }

        unregister_tracker(game_id);
    });
}

fn should_skip_duplicate_launch(key: &str) -> bool {
    let lock = LAST_LAUNCH.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let now = std::time::Instant::now();
    if let Some((last_key, last_at)) = guard.as_ref() {
        if last_key == key && now.duration_since(*last_at) < std::time::Duration::from_millis(2500) {
            return true;
        }
    }
    *guard = Some((key.to_string(), now));
    false
}

/// Comando: Lanzar juego nativo o por URI con registro real de tiempo de juego
#[command]
pub async fn launch_game(
    app: AppHandle,
    state: State<'_, DbState>,
    game_id: Option<i64>,
    executable: String,
    arguments: Option<String>,
    working_directory: Option<String>,
) -> Result<launcher::LaunchResult, String> {
    let launch_key = format!("native:{}:{}", game_id.unwrap_or(0), executable);
    if should_skip_duplicate_launch(&launch_key) {
        return Ok(launcher::LaunchResult {
            success: true,
            game_id,
            message: "Juego ya iniciándose...".to_string(),
            process_id: None,
        });
    }

    let manager = launcher::LauncherManager::new();

    let is_uri = executable.contains("://");
    let result = if is_uri {
        manager.launch_uri(&executable).await?
    } else {
        manager
            .launch_native(
                &executable,
                arguments.as_deref(),
                working_directory.as_deref(),
            )
            .await?
    };

    if result.success {
        if let Some(id) = game_id {
            if let Ok(pool) = state.pool().await {
                let _ = database::touch_last_played(pool, id).await;
                if !is_uri {
                    spawn_playtime_tracker(
                        app,
                        pool.clone(),
                        id,
                        result.process_id,
                        executable,
                        arguments,
                        false,
                    );
                }
            }
        }
    }

    Ok(result)
}

/// Comando: Lanzar juego emulado (ROM/ISO)
#[command]
pub async fn launch_emulated_game(
    app: AppHandle,
    state: State<'_, DbState>,
    game_id: Option<i64>,
    emulator_path: String,
    rom_iso_path: String,
    emulator_args: Option<String>,
) -> Result<launcher::LaunchResult, String> {
    let launch_key = format!("emu:{}:{}:{}", game_id.unwrap_or(0), emulator_path, rom_iso_path);
    if should_skip_duplicate_launch(&launch_key) {
        return Ok(launcher::LaunchResult {
            success: true,
            game_id,
            message: "Juego ya iniciándose...".to_string(),
            process_id: None,
        });
    }

    let manager = launcher::LauncherManager::new();
    let result = manager
        .launch_emulated(&emulator_path, &rom_iso_path, emulator_args.as_deref())
        .await?;

    if result.success {
        if let Some(id) = game_id {
            if let Ok(pool) = state.pool().await {
                let _ = database::touch_last_played(pool, id).await;
                spawn_playtime_tracker(
                    app,
                    pool.clone(),
                    id,
                    result.process_id,
                    emulator_path,
                    emulator_args,
                    true,
                );
            }
        }
    }

    Ok(result)
}

/// Comando: Buscar una nueva versión publicada en GitHub Releases
#[command]
pub async fn check_update() -> Result<updater::UpdateInfo, String> {
    updater::check_for_update().await
}

/// Comando: Descargar e instalar la actualización indicada
#[command]
pub async fn install_update(
    app: AppHandle,
    download_url: String,
    asset_name: String,
    expected_digest: Option<String>,
) -> Result<String, String> {
    updater::download_and_install(app, &download_url, &asset_name, expected_digest.as_deref()).await
}

/// Comando: Activar o desactivar el modo Big Picture (pantalla completa).
/// Devuelve el estado real de la ventana después del cambio.
#[command]
pub fn set_fullscreen(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "No se encontró la ventana principal".to_string())?;

    window
        .set_fullscreen(enabled)
        .map_err(|e| format!("No se pudo cambiar el modo de pantalla: {e}"))?;

    window
        .is_fullscreen()
        .map_err(|e| format!("No se pudo leer el estado de la ventana: {e}"))
}

/// Comando: Cambiar el tamaño de la ventana
#[command]
pub fn set_window_size(app: AppHandle, width: u32, height: u32) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "No se encontró la ventana principal".to_string())?;

    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());

    let scale = monitor.map(|m| m.scale_factor()).unwrap_or(1.0);
    let phys_width = (width as f64 * scale).round() as u32;
    let phys_height = (height as f64 * scale).round() as u32;

    window
        .set_size(tauri::PhysicalSize::new(phys_width, phys_height))
        .map_err(|e| format!("No se pudo redimensionar la ventana: {e}"))?;

    let _ = window.center();
    Ok(())
}
