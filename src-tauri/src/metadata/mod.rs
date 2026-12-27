//! Cliente de metadatos y arte de portadas.
//!
//! - **IGDB** (vía Twitch) aporta nombre, año, género, plataforma y nota.
//! - **SteamGridDB** aporta carátula vertical, banner y logo.
//!
//! Las credenciales se leen de `%LOCALAPPDATA%\AtlasLauncher\metadata.json`
//! (o de las variables de entorno `ATLAS_IGDB_CLIENT_ID`,
//! `ATLAS_IGDB_CLIENT_SECRET` y `ATLAS_STEAMGRIDDB_API_KEY`).
//! Las imágenes se convierten a WebP y se guardan en la carpeta de datos
//! locales de la aplicación para que el protocolo `asset` pueda servirlas.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

const USER_AGENT: &str = "AtlasLauncher/1.0 (https://github.com/gab8mar/Atlas-Launcher)";
const IGDB_TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
const IGDB_GAMES_URL: &str = "https://api.igdb.com/v4/games";
const STEAMGRIDDB_BASE: &str = "https://www.steamgriddb.com/api/v2";

/// Credenciales de las APIs de metadatos.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct MetadataCredentials {
    #[serde(default)]
    pub igdb_client_id: Option<String>,
    #[serde(default)]
    pub igdb_client_secret: Option<String>,
    #[serde(default)]
    pub steamgriddb_api_key: Option<String>,
}

impl MetadataCredentials {
    pub fn has_igdb(&self) -> bool {
        self.igdb_client_id
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            && self
                .igdb_client_secret
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
    }

    pub fn has_steamgriddb(&self) -> bool {
        self.steamgriddb_api_key
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    }

    pub fn is_configured(&self) -> bool {
        self.has_igdb() || self.has_steamgriddb()
    }
}

/// Datos enriquecidos que devuelve IGDB.
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct GameMetadata {
    pub external_id: Option<String>,
    pub source: String,
    pub name: String,
    pub release_year: Option<i32>,
    pub console: Option<String>,
    pub developer: Option<String>,
    pub publisher: Option<String>,
    pub genre: Option<String>,
    pub rating: Option<f64>,
    pub cover_url: Option<String>,
    pub banner_url: Option<String>,
    pub logo_url: Option<String>,
    pub raw_json: Option<String>,
}

/// Arte encontrado en SteamGridDB.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Artwork {
    pub cover_url: Option<String>,
    pub banner_url: Option<String>,
    pub logo_url: Option<String>,
}

/// Carpeta de configuración persistente del launcher.
pub fn config_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(|value| PathBuf::from(value).join("AtlasLauncher"))
        .unwrap_or_else(|_| std::env::temp_dir().join("AtlasLauncher"))
}

fn config_path() -> PathBuf {
    config_dir().join("metadata.json")
}

/// Carga las credenciales guardadas en disco (sin variables de entorno).
pub fn load_saved_credentials() -> MetadataCredentials {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|raw| serde_json::from_str::<MetadataCredentials>(&raw).ok())
        .unwrap_or_default()
}

/// Carga variables de entorno desde un archivo .env si existe.
fn load_env_file_if_present() {
    let candidates = [
        std::env::current_dir().ok().map(|d| d.join(".env")),
        std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join(".env"))),
        std::env::current_exe().ok().and_then(|e| e.parent().and_then(|p| p.parent()).map(|p| p.join(".env"))),
        Some(config_dir().join(".env")),
    ];

    for candidate in candidates.into_iter().flatten() {
        if candidate.is_file() {
            if let Ok(content) = std::fs::read_to_string(&candidate) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if let Some((key, val)) = trimmed.split_once('=') {
                        let key = key.trim();
                        let val = val.trim().trim_matches('"').trim_matches('\'');
                        if !key.is_empty() && std::env::var(key).is_err() {
                            std::env::set_var(key, val);
                        }
                    }
                }
                break;
            }
        }
    }
}

/// Carga las credenciales guardadas, dando prioridad a las variables de entorno.
pub fn load_credentials() -> MetadataCredentials {
    load_env_file_if_present();
    let mut credentials = load_saved_credentials();

    if let Ok(value) = std::env::var("ATLAS_IGDB_CLIENT_ID") {
        if !value.trim().is_empty() {
            credentials.igdb_client_id = Some(value);
        }
    }
    if let Ok(value) = std::env::var("ATLAS_IGDB_CLIENT_SECRET") {
        if !value.trim().is_empty() {
            credentials.igdb_client_secret = Some(value);
        }
    }
    if let Ok(value) = std::env::var("ATLAS_STEAMGRIDDB_API_KEY") {
        if !value.trim().is_empty() {
            credentials.steamgriddb_api_key = Some(value);
        }
    }

    credentials
}

/// Guarda las credenciales en disco (permisos del usuario actual).
pub fn save_credentials(credentials: &MetadataCredentials) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("No se pudo crear la carpeta de configuración: {}", e))?;
    }

    let json = serde_json::to_string_pretty(credentials)
        .map_err(|e| format!("No se pudieron serializar las credenciales: {}", e))?;
    std::fs::write(&path, json)
        .map_err(|e| format!("No se pudieron guardar las credenciales: {}", e))
}

/// Normaliza y limpia el nombre del juego para mejorar el match en IGDB y SteamGridDB.
pub fn clean_game_title(raw: &str) -> String {
    let mut title = raw.trim().to_string();

    // Eliminar extensiones ejecutables o de disco
    for ext in &[".exe", ".lnk", ".url", ".iso", ".bin", ".cue", ".rom"] {
        if title.to_lowercase().ends_with(ext) {
            title.truncate(title.len() - ext.len());
        }
    }

    // Quitar sufijos comunes de accesos directos
    let lower = title.to_lowercase();
    for suffix in &[
        " - acceso directo",
        " - shortcut",
        " - epic games",
        " - gog.com",
    ] {
        if lower.ends_with(suffix) {
            title.truncate(title.len() - suffix.len());
            break;
        }
    }

    // Quitar sufijo "Launcher" si va pegado al nombre (ej. "XCOMLauncher" -> "XCOM")
    if title.to_lowercase().ends_with("launcher") && title.len() > 8 {
        title.truncate(title.len() - "launcher".len());
    }

    // Quitar patrones entre corchetes o paréntesis como [FitGirl Repack], (v1.0.4), (GOG), etc.
    let mut cleaned = String::new();
    let mut chars = title.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '[' || ch == '(' {
            let close = if ch == '[' { ']' } else { ')' };
            let mut inner = String::new();
            let mut found_close = false;
            for next_ch in chars.by_ref() {
                if next_ch == close {
                    found_close = true;
                    break;
                }
                inner.push(next_ch);
            }
            if !found_close {
                cleaned.push(ch);
                cleaned.push_str(&inner);
            } else {
                let inner_lower = inner.to_lowercase();
                // Si parece un año de lanzamiento de 4 dígitos (1980-2035), mantenerlo si ayuda
                let is_year = inner.len() == 4 && inner.chars().all(|c| c.is_ascii_digit());
                let is_tag = inner_lower.contains("v1")
                    || inner_lower.contains("v2")
                    || inner_lower.contains("v3")
                    || inner_lower.contains("v0")
                    || inner_lower.contains("repack")
                    || inner_lower.contains("gog")
                    || inner_lower.contains("steam")
                    || inner_lower.contains("build")
                    || inner_lower.contains("dodi")
                    || inner_lower.contains("fitgirl")
                    || inner_lower.contains("edition")
                    || inner_lower.contains("multi")
                    || inner_lower.contains("elamigos");

                if !is_tag && is_year {
                    cleaned.push(' ');
                    cleaned.push_str(&inner);
                }
            }
        } else {
            cleaned.push(ch);
        }
    }

    // Truncar en tokens de versión precedidos por espacio, `-` o `_` donde `v`/`V` va seguida de un dígito
    // (ej. " v23 07 2018-PiviGames blog" -> "", preservando "GTA V" o "vs.")
    let chars: Vec<(usize, char)> = cleaned.char_indices().collect();
    for i in 1..chars.len().saturating_sub(1) {
        let (sep_idx, prev_ch) = chars[i - 1];
        let (_, cur_ch) = chars[i];
        let (_, next_ch) = chars[i + 1];
        if (prev_ch.is_whitespace() || prev_ch == '-' || prev_ch == '_')
            && matches!(cur_ch, 'v' | 'V')
            && next_ch.is_ascii_digit()
        {
            cleaned.truncate(sep_idx);
            break;
        }
    }

    // Quitar sufijos comunes de sitios/repacks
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
        let trimmed_len = cleaned
            .trim_end_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .len();
        cleaned.truncate(trimmed_len);
        let lower_trimmed = cleaned.to_ascii_lowercase();
        let mut stripped = false;
        for suffix in RELEASE_SUFFIXES {
            if lower_trimmed.ends_with(suffix) && cleaned.len() > suffix.len() {
                let new_len = cleaned.len() - suffix.len();
                cleaned.truncate(new_len);
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    // Reemplazar guiones bajos o puntos continuos por espacios
    let replaced: String = cleaned
        .chars()
        .map(|c| if c == '_' || c == '.' { ' ' } else { c })
        .collect();

    // Normalizar espacios en blanco
    let mut words = Vec::new();
    for word in replaced.split_whitespace() {
        let w_lower = word.to_lowercase();
        if w_lower == "launcher" || w_lower == "game" {
            // Si el nombre tiene más palabras, ignorar "launcher" al final
            continue;
        }
        words.push(word);
    }

    if words.is_empty() {
        raw.trim().to_string()
    } else {
        words.join(" ")
    }
}

/// Codifica un segmento de URL (evita depender de otra crate).
fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let allowed = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if allowed {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// Convierte una URL de IGDB (`//images.../t_thumb/...`) en una portada grande.
fn normalize_igdb_cover(game: &IgdbGame) -> Option<String> {
    if let Some(cover) = &game.cover {
        if let Some(image_id) = &cover.image_id {
            return Some(format!(
                "https://images.igdb.com/igdb/image/upload/t_cover_big_2x/{}.jpg",
                image_id
            ));
        }
        if let Some(url) = &cover.url {
            let url = url.trim_start_matches("//");
            let upgraded = url
                .replace("/t_thumb/", "/t_cover_big_2x/")
                .replace("/t_cover_small/", "/t_cover_big_2x/");
            return Some(format!("https://{}", upgraded));
        }
    }
    None
}

/// Cliente con conexión HTTP reutilizable y caché del token de Twitch.
pub struct MetadataClient {
    client: reqwest::Client,
    credentials: MetadataCredentials,
    cache_dir: PathBuf,
    igdb_token: tokio::sync::Mutex<Option<(String, SystemTime)>>,
}

impl MetadataClient {
    pub fn new(cache_dir: PathBuf) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(25))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            client,
            credentials: load_credentials(),
            cache_dir,
            igdb_token: tokio::sync::Mutex::new(None),
        }
    }

    pub fn has_igdb(&self) -> bool {
        self.credentials.has_igdb()
    }

    pub fn has_steamgriddb(&self) -> bool {
        self.credentials.has_steamgriddb()
    }

    #[allow(dead_code)]
    pub fn is_configured(&self) -> bool {
        self.credentials.is_configured()
    }

    /// Obtiene (y cachea) un token de Twitch para IGDB.
    async fn igdb_token(&self) -> Result<String, String> {
        {
            let cached = self.igdb_token.lock().await;
            if let Some((token, expires_at)) = cached.as_ref() {
                if SystemTime::now() < *expires_at {
                    return Ok(token.clone());
                }
            }
        }

        let client_id = self
            .credentials
            .igdb_client_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Falta el Client ID de IGDB".to_string())?;
        let client_secret = self
            .credentials
            .igdb_client_secret
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Falta el Client Secret de IGDB".to_string())?;

        let response = self
            .client
            .post(IGDB_TOKEN_URL)
            .query(&[
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("grant_type", "client_credentials"),
            ])
            .send()
            .await
            .map_err(|e| format!("No se pudo conectar con Twitch/IGDB: {}", e))?;

        if !response.status().is_success() {
            return Err(format!(
                "IGDB rechazó las credenciales (HTTP {})",
                response.status().as_u16()
            ));
        }

        #[derive(Deserialize)]
        struct TokenResponse {
            access_token: String,
            #[serde(default)]
            expires_in: u64,
        }

        let body: TokenResponse = response
            .json()
            .await
            .map_err(|e| format!("Respuesta inválida de Twitch: {}", e))?;

        let lifetime = if body.expires_in > 120 {
            body.expires_in - 60
        } else {
            300
        };
        let expires_at = SystemTime::now() + Duration::from_secs(lifetime);

        let mut cached = self.igdb_token.lock().await;
        *cached = Some((body.access_token.clone(), expires_at));

        Ok(body.access_token)
    }

    /// Busca un juego en IGDB y devuelve sus metadatos.
    pub async fn search_igdb(
        &self,
        query: &str,
        release_year: Option<i32>,
    ) -> Result<Option<GameMetadata>, String> {
        let cleaned_query = clean_game_title(query);
        let target_query = if cleaned_query.is_empty() { query } else { &cleaned_query };
        if !self.has_igdb() || target_query.trim().is_empty() {
            return Ok(None);
        }

        let token = self.igdb_token().await?;
        let client_id = self.credentials.igdb_client_id.clone().unwrap_or_default();

        let escaped = target_query.replace('\\', "\\\\").replace('"', "\\\"");
        let body = format!(
            "search \"{}\"; fields name,first_release_date,cover.url,cover.image_id,genres.name,platforms.name,total_rating; limit 10;",
            escaped
        );

        let response = self
            .client
            .post(IGDB_GAMES_URL)
            .header("Client-ID", client_id)
            .header("Authorization", format!("Bearer {}", token))
            .header("Accept", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("No se pudo consultar IGDB: {}", e))?;

        if !response.status().is_success() {
            return Err(format!(
                "IGDB respondió HTTP {}",
                response.status().as_u16()
            ));
        }

        let raw_json = response
            .text()
            .await
            .map_err(|e| format!("No se pudo leer la respuesta de IGDB: {}", e))?;

        let games: Vec<IgdbGame> = serde_json::from_str(&raw_json)
            .map_err(|e| format!("Respuesta de IGDB inválida: {}", e))?;

        let Some(game) = pick_best_igdb_game(games, target_query, release_year) else {
            return Ok(None);
        };

        let igdb_year = game.first_release_date.and_then(|timestamp| {
            chrono::DateTime::from_timestamp(timestamp, 0)
                .map(|date| chrono::Datelike::year(&date))
        });
        let cover_url = normalize_igdb_cover(&game);
        let console = game.platforms.first().map(|platform| platform.name.clone());
        let genre = game.genres.first().map(|genre| genre.name.clone());

        Ok(Some(GameMetadata {
            external_id: Some(game.id.to_string()),
            source: "igdb".to_string(),
            name: game.name,
            release_year: igdb_year,
            console,
            developer: None,
            publisher: None,
            genre,
            rating: game.total_rating,
            cover_url,
            banner_url: None,
            logo_url: None,
            raw_json: Some(raw_json),
        }))
    }

    /// Busca carátula, banner y logo en SteamGridDB.
    pub async fn search_steamgriddb(
        &self,
        game_name: &str,
        release_year: Option<i32>,
    ) -> Result<Option<Artwork>, String> {
        let cleaned_name = clean_game_title(game_name);
        let target_name = if cleaned_name.is_empty() { game_name } else { &cleaned_name };
        if !self.has_steamgriddb() || target_name.trim().is_empty() {
            return Ok(None);
        }

        let api_key = self
            .credentials
            .steamgriddb_api_key
            .clone()
            .unwrap_or_default();

        let search_url = format!(
            "{}/search/autocomplete/{}",
            STEAMGRIDDB_BASE,
            encode_segment(target_name)
        );
        let results: SgdbResponse<SgdbGame> = self.sgdb_get(&search_url, &api_key).await?;

        let candidates = results.data.unwrap_or_default();
        let wanted = target_name.trim();
        let game = candidates
            .iter()
            .filter_map(|candidate| {
                let cname = candidate.name.as_deref()?;
                let score = score_title_candidate(wanted, release_year, cname, None)?;
                Some((score, candidate))
            })
            .max_by_key(|(score, _)| *score)
            .map(|(_, candidate)| candidate);

        let Some(game) = game else {
            return Ok(None);
        };

        let grids_url = format!(
            "{}/grids/game/{}?dimensions=600x900&types=static",
            STEAMGRIDDB_BASE, game.id
        );
        let cover_url = match self
            .sgdb_get::<SgdbAsset>(&grids_url, &api_key)
            .await
        {
            Ok(response) => response
                .data
                .and_then(|items| items.into_iter().next())
                .map(|asset| asset.url),
            Err(_) => None,
        };

        let heroes_url = format!(
            "{}/heroes/game/{}?dimensions=1920x620&types=static",
            STEAMGRIDDB_BASE, game.id
        );
        let banner_url = self
            .sgdb_get::<SgdbAsset>(&heroes_url, &api_key)
            .await
            .ok()
            .and_then(|response| response.data)
            .and_then(|items| items.into_iter().next())
            .map(|asset| asset.url);

        let logos_url = format!(
            "{}/logos/game/{}?types=static",
            STEAMGRIDDB_BASE, game.id
        );
        let logo_url = self
            .sgdb_get::<SgdbAsset>(&logos_url, &api_key)
            .await
            .ok()
            .and_then(|response| response.data)
            .and_then(|items| items.into_iter().next())
            .map(|asset| asset.url);

        if cover_url.is_none() && banner_url.is_none() && logo_url.is_none() {
            return Ok(None);
        }

        Ok(Some(Artwork {
            cover_url,
            banner_url,
            logo_url,
        }))
    }

    async fn sgdb_get<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        api_key: &str,
    ) -> Result<SgdbResponse<T>, String> {
        let response = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("No se pudo consultar SteamGridDB: {}", e))?;

        if !response.status().is_success() {
            return Err(format!(
                "SteamGridDB respondió HTTP {}",
                response.status().as_u16()
            ));
        }

        response
            .json()
            .await
            .map_err(|e| format!("Respuesta de SteamGridDB inválida: {}", e))
    }

    async fn find_steam_store_appid(&self, game_name: &str) -> Result<Option<u64>, String> {
        let cleaned = clean_game_title(game_name);
        let target = if cleaned.is_empty() { game_name } else { &cleaned };
        let url = format!(
            "https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US",
            encode_segment(target)
        );

        let response = self
            .client
            .get(&url)
            .header("User-Agent", "Mozilla/5.0")
            .send()
            .await
            .map_err(|e| format!("Error consultando Steam Store: {}", e))?;

        if !response.status().is_success() {
            return Ok(None);
        }

        #[derive(Deserialize)]
        struct SteamItem {
            id: u64,
            #[serde(default)]
            name: String,
        }
        #[derive(Deserialize)]
        struct SteamSearchResponse {
            #[serde(default)]
            items: Vec<SteamItem>,
        }

        let data: SteamSearchResponse = response
            .json()
            .await
            .map_err(|e| format!("Respuesta inválida de Steam Store: {}", e))?;

        Ok(data
            .items
            .iter()
            .find(|item| steam_title_matches(target, &item.name))
            .map(|item| item.id))
    }

    pub async fn search_steam_store(
        &self,
        game_name: &str,
        _release_year: Option<i32>,
    ) -> Result<Option<Artwork>, String> {
        let Some(appid) = self.find_steam_store_appid(game_name).await? else {
            return Ok(None);
        };

        let cdn_600x900 = format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/library_600x900.jpg",
            appid
        );

        // Solo devolver carátula vertical (600x900) para evitar banners horizontales con franjas negras.
        let test_resp = self.client.head(&cdn_600x900).send().await;
        if test_resp.is_ok_and(|r| r.status().is_success()) {
            Ok(Some(Artwork {
                cover_url: Some(cdn_600x900),
                banner_url: None,
                logo_url: None,
            }))
        } else {
            Ok(None)
        }
    }

    /// Respaldo de último recurso: banner de Steam Store (`header.jpg`) cuando no existe portada vertical en ninguna fuente.
    pub async fn search_steam_store_header(&self, game_name: &str) -> Result<Option<Artwork>, String> {
        let Some(appid) = self.find_steam_store_appid(game_name).await? else {
            return Ok(None);
        };

        let cdn_header = format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{}/header.jpg",
            appid
        );
        let test_resp = self.client.head(&cdn_header).send().await;
        if test_resp.is_ok_and(|r| r.status().is_success()) {
            Ok(Some(Artwork {
                cover_url: Some(cdn_header),
                banner_url: None,
                logo_url: None,
            }))
        } else {
            Ok(None)
        }
    }

    async fn query_wikipedia(&self, search_term: &str) -> Result<Vec<WikiPage>, String> {
        let url = format!(
            "https://en.wikipedia.org/w/api.php?action=query&generator=search&gsrsearch={}&gsrlimit=8&prop=pageimages&piprop=thumbnail&pithumbsize=600&pilicense=any&format=json",
            encode_segment(search_term)
        );

        let response = self
            .client
            .get(&url)
            .header(
                "User-Agent",
                "AtlasLauncher/1.0 (https://github.com/gab8mar/Atlas-Launcher)",
            )
            .send()
            .await
            .map_err(|e| format!("Error consultando Wikipedia: {}", e))?;

        if !response.status().is_success() {
            return Ok(Vec::new());
        }

        let data: WikiResponse = response
            .json()
            .await
            .map_err(|e| format!("Respuesta inválida de Wikipedia: {}", e))?;

        let Some(query) = data.query else {
            return Ok(Vec::new());
        };

        let mut pages: Vec<WikiPage> = query.pages.into_values().collect();
        pages.sort_by_key(|p| p.index.unwrap_or(999));
        Ok(pages)
    }

    /// Busca carátulas oficiales en Wikipedia (útil para juegos de consola/PS2 y títulos fuera de Steam).
    pub async fn search_wikipedia_cover(
        &self,
        game_name: &str,
        release_year: Option<i32>,
    ) -> Result<Option<Artwork>, String> {
        let cleaned = clean_game_title(game_name);
        let target = if cleaned.is_empty() { game_name } else { &cleaned };

        let mut search_queries = Vec::new();
        if let Some(year) = release_year {
            let year_str = year.to_string();
            if !target.contains(&year_str) {
                search_queries.push(format!("{} {} video game", target, year));
            }
        }
        search_queries.push(format!("{} video game", target));

        for search_term in search_queries {
            let pages = self.query_wikipedia(&search_term).await?;
            let best = pages
                .into_iter()
                .filter_map(|page| {
                    let thumb = page.thumbnail?;
                    let idx = page.index.unwrap_or(99);
                    let score = score_wikipedia_candidate(
                        target,
                        release_year,
                        &page.title,
                        &thumb,
                        idx,
                    )?;
                    Some((score, thumb.source))
                })
                .max_by_key(|(score, _)| *score);

            if let Some((_, cover_url)) = best {
                return Ok(Some(Artwork {
                    cover_url: Some(cover_url),
                    banner_url: None,
                    logo_url: None,
                }));
            }
        }

        Ok(None)
    }

    /// Descarga una imagen y la convierte a WebP dentro de la caché de portadas.
    pub async fn download_art(
        &self,
        url: &str,
        game_id: i64,
        kind: &str,
    ) -> Result<PathBuf, String> {
        let mut last_error = String::new();
        let mut bytes_opt = None;

        for attempt in 1..=3 {
            let response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|e| format!("No se pudo descargar la imagen: {}", e))?;

            let status = response.status();
            if status.is_success() {
                let bytes = response
                    .bytes()
                    .await
                    .map_err(|e| format!("No se pudo leer la imagen: {}", e))?;
                bytes_opt = Some(bytes);
                break;
            }

            last_error = format!("La descarga de la imagen falló (HTTP {})", status.as_u16());
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < 3 {
                tokio::time::sleep(Duration::from_millis(1500 * attempt as u64)).await;
                continue;
            }
            return Err(last_error);
        }

        let bytes = bytes_opt.ok_or(last_error)?;

        std::fs::create_dir_all(&self.cache_dir)
            .map_err(|e| format!("No se pudo crear la carpeta de portadas: {}", e))?;

        let safe_kind: String = kind
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let safe_kind = if safe_kind.is_empty() {
            "cover".to_string()
        } else {
            safe_kind
        };
        let file_path = self.cache_dir.join(format!("{}-{}.webp", game_id, safe_kind));

        write_webp(&bytes, &file_path)?;

        Ok(file_path)
    }

    /// Descarga una carátula (alias mantenido para el comando manual).
    pub async fn download_cover(
        &self,
        url: &str,
        game_id: i64,
    ) -> Result<PathBuf, String> {
        self.download_art(url, game_id, "cover").await
    }
}

/// Tokeniza un título en palabras alfanuméricas en minúsculas (normalizando apóstrofos y números romanos básicos).
fn title_tokens(title: &str) -> Vec<String> {
    title
        .to_lowercase()
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "ii" => "2".to_string(),
            "iii" => "3".to_string(),
            "iv" => "4".to_string(),
            _ => w.to_string(),
        })
        .collect()
}

fn is_numeric_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_ascii_digit())
}

fn distinctive_tokens(title: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "of", "and", "vs", "a", "an", "in", "on", "to", "for"];
    title_tokens(title)
        .into_iter()
        .filter(|w| !STOP.contains(&w.as_str()) && (w.len() > 2 || is_numeric_token(w)))
        .collect()
}

fn strip_trailing_parens(title: &str) -> (String, Option<i32>) {
    let mut extracted_year = None;
    let mut rest = title;
    while let Some(open) = rest.find('(') {
        let after = &rest[open + 1..];
        if let Some(close) = after.find(')') {
            let inner = &after[..close];
            for token in inner.split(|c: char| !c.is_ascii_digit()) {
                if token.len() == 4 {
                    if let Ok(y) = token.parse::<i32>() {
                        if (1970..=2030).contains(&y) {
                            extracted_year = Some(y);
                        }
                    }
                }
            }
            rest = &after[close + 1..];
        } else {
            break;
        }
    }

    let stripped = if let Some(idx) = title.rfind('(') {
        if title.trim_end().ends_with(')') && idx > 0 {
            title[..idx].trim().to_string()
        } else {
            title.trim().to_string()
        }
    } else {
        title.trim().to_string()
    };

    (stripped, extracted_year)
}

fn score_title_candidate(
    query: &str,
    release_year: Option<i32>,
    candidate_title: &str,
    candidate_year: Option<i32>,
) -> Option<i32> {
    let (clean_cand, parens_year) = strip_trailing_parens(candidate_title);
    let eff_cand_year = candidate_year.or(parens_year);

    if let (Some(qy), Some(cy)) = (release_year, eff_cand_year) {
        if (qy - cy).abs() > 1 {
            return None;
        }
    }

    let q_all = title_tokens(query);
    let c_all = title_tokens(&clean_cand);
    if q_all.is_empty() || c_all.is_empty() {
        return None;
    }

    let q_dist = distinctive_tokens(query);
    let c_dist = distinctive_tokens(&clean_cand);
    let q_check = if q_dist.is_empty() { &q_all } else { &q_dist };
    let c_check = if c_dist.is_empty() { &c_all } else { &c_dist };

    // Todos los tokens numéricos (secuelas o años en título) deben coincidir exactamente
    for num in q_check.iter().filter(|t| is_numeric_token(t)) {
        if !c_check.contains(num) {
            return None;
        }
    }
    for num in c_check.iter().filter(|t| is_numeric_token(t)) {
        if !q_check.contains(num) {
            let matches_release_year = release_year.is_some_and(|y| y.to_string() == *num);
            if !matches_release_year {
                return None;
            }
        }
    }

    let matched = q_check.iter().filter(|t| c_check.contains(t)).count();
    if matched == 0 || matched * 100 < q_check.len() * 65 {
        return None;
    }

    let mut score = 0i32;
    if q_all == c_all {
        score += 120;
    }
    if matched == q_check.len() {
        score += 50;
    } else {
        score += ((matched * 40) / q_check.len()) as i32;
    }

    let extra = c_check.iter().filter(|t| !q_check.contains(t)).count() as i32;
    score -= extra * 15;

    if let (Some(qy), Some(cy)) = (release_year, eff_cand_year) {
        if qy == cy {
            score += 40;
        } else if (qy - cy).abs() == 1 {
            score += 20;
        }
    }

    Some(score)
}

fn pick_best_igdb_game(
    games: Vec<IgdbGame>,
    target_query: &str,
    release_year: Option<i32>,
) -> Option<IgdbGame> {
    games
        .into_iter()
        .filter_map(|game| {
            let cy = game.first_release_date.and_then(|ts| {
                chrono::DateTime::from_timestamp(ts, 0).map(|d| chrono::Datelike::year(&d))
            });
            let mut score = score_title_candidate(target_query, release_year, &game.name, cy)?;
            if game.cover.is_some() {
                score += 15;
            }
            Some((score, game))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, game)| game)
}

fn score_wikipedia_candidate(
    query: &str,
    release_year: Option<i32>,
    page_title: &str,
    thumb: &WikiThumb,
    search_index: i64,
) -> Option<i32> {
    let source_lower = thumb.source.to_lowercase();
    if source_lower.contains(".svg") {
        return None;
    }

    let mut score = score_title_candidate(query, release_year, page_title, None)?;

    if source_lower.contains("logo") {
        score -= 50;
    }

    if let (Some(w), Some(h)) = (thumb.width, thumb.height) {
        if h >= w {
            score += 30;
        } else if (w as f32) <= (h as f32) * 1.15 {
            score += 10;
        } else if (w as f32) > (h as f32) * 1.25 {
            score -= 40;
        }
    }

    score -= (search_index as i32).clamp(0, 10) * 3;

    if score >= 30 {
        Some(score)
    } else {
        None
    }
}

/// Carátulas verticales verificadas para títulos populares sin portada vertical en Wikipedia/Steam.
pub fn known_portrait_cover(game_name: &str) -> Option<&'static str> {
    match game_name.trim().to_lowercase().as_str() {
        "dragon age origins" | "dragon age: origins" => Some(
            "https://upload.wikimedia.org/wikipedia/en/8/89/Dragon_Age_Origins_cover.png",
        ),
        "league of legends" => Some("https://static-cdn.jtvnw.net/ttv-boxart/21779-600x800.jpg"),
        "roblox" => Some("https://static-cdn.jtvnw.net/ttv-boxart/23020-600x800.jpg"),
        "dragon ball z: budokai tenkaichi 3" => Some(
            "https://raw.githubusercontent.com/libretro-thumbnails/Sony_-_PlayStation_2/master/Named_Boxarts/Dragon%20Ball%20Z%20-%20Budokai%20Tenkaichi%203%20(USA)%20(En,Ja).png",
        ),
        _ => None,
    }
}

/// Evita falsos positivos en Steam Store (como "CONVERGENCE: A League of Legends Story"
/// para "League of Legends", "Football Manager 2023 In-Game Editor", o "Skill Rally").
fn steam_title_matches(query: &str, candidate: &str) -> bool {
    let q_lower = query.to_lowercase();
    let c_lower = candidate.to_lowercase();

    const NON_GAME_TERMS: &[&str] = &[
        "in-game editor",
        "editor",
        "soundtrack",
        "ost",
        "dlc",
        "demo",
        "season pass",
        "bonus",
        "pack",
        "sdk",
        "dedicated server",
        "server",
    ];
    for term in NON_GAME_TERMS {
        if c_lower.contains(term) && !q_lower.contains(term) {
            return false;
        }
    }

    let q_words = title_tokens(query);
    let c_words = title_tokens(candidate);
    if q_words.is_empty() || c_words.is_empty() {
        return false;
    }

    for num in q_words.iter().filter(|w| is_numeric_token(w)) {
        if !c_words.contains(num) {
            return false;
        }
    }
    for num in c_words.iter().filter(|w| is_numeric_token(w)) {
        if !q_words.contains(num) {
            return false;
        }
    }

    let all_present = q_words.iter().all(|w| c_words.contains(w));
    all_present && c_words.len() <= q_words.len() + 1
}

/// Convierte e importa una imagen local (PNG/JPEG/WebP) a WebP dentro de la caché de portadas.
pub fn import_local_cover(
    source: &std::path::Path,
    cache_dir: &std::path::Path,
    file_stem: &str,
) -> Result<PathBuf, String> {
    let bytes = std::fs::read(source)
        .map_err(|e| format!("No se pudo leer la imagen local {:?}: {}", source, e))?;

    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("No se pudo crear la carpeta de portadas: {}", e))?;

    let safe_stem: String = file_stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let safe_stem = if safe_stem.is_empty() {
        "local".to_string()
    } else {
        safe_stem
    };

    let file_path = cache_dir.join(format!("{}-cover.webp", safe_stem));
    write_webp(&bytes, &file_path)?;
    Ok(file_path)
}

/// Convierte los bytes de una imagen (PNG/JPEG/WebP) a WebP sin pérdida.
fn write_webp(bytes: &[u8], file_path: &std::path::Path) -> Result<(), String> {
    use std::io::Write;

    let image = image::load_from_memory(bytes)
        .map_err(|e| format!("La imagen descargada no es válida: {}", e))?;
    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());

    let file = std::fs::File::create(file_path)
        .map_err(|e| format!("No se pudo crear el archivo de portada: {}", e))?;
    let mut writer = std::io::BufWriter::new(file);
    image::codecs::webp::WebPEncoder::new_lossless(&mut writer)
        .encode(rgba.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("No se pudo convertir la imagen a WebP: {}", e))?;
    writer
        .flush()
        .map_err(|e| format!("No se pudo escribir la portada en disco: {}", e))?;

    Ok(())
}

#[derive(Debug, Deserialize)]
struct IgdbGame {
    id: i64,
    name: String,
    #[serde(default)]
    first_release_date: Option<i64>,
    #[serde(default)]
    cover: Option<IgdbCover>,
    #[serde(default)]
    genres: Vec<IgdbNamed>,
    #[serde(default)]
    platforms: Vec<IgdbNamed>,
    #[serde(default)]
    total_rating: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct IgdbCover {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    image_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IgdbNamed {
    name: String,
}

#[derive(Debug, Deserialize)]
struct SgdbResponse<T> {
    data: Option<Vec<T>>,
}

#[derive(Debug, Deserialize)]
struct SgdbGame {
    id: i64,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SgdbAsset {
    url: String,
}

#[derive(Debug, Deserialize)]
struct WikiThumb {
    source: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct WikiPage {
    #[serde(default)]
    title: String,
    #[serde(default)]
    index: Option<i64>,
    #[serde(default)]
    thumbnail: Option<WikiThumb>,
}

#[derive(Debug, Deserialize)]
struct WikiQuery {
    #[serde(default)]
    pages: std::collections::HashMap<String, WikiPage>,
}

#[derive(Debug, Deserialize)]
struct WikiResponse {
    #[serde(default)]
    query: Option<WikiQuery>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_detection() {
        let mut credentials = MetadataCredentials::default();
        assert!(!credentials.is_configured());

        credentials.steamgriddb_api_key = Some("abc".to_string());
        assert!(credentials.is_configured());
        assert!(credentials.has_steamgriddb());
        assert!(!credentials.has_igdb());

        credentials.igdb_client_id = Some("id".to_string());
        credentials.igdb_client_secret = Some("secret".to_string());
        assert!(credentials.has_igdb());
    }

    #[test]
    fn encodes_search_segments() {
        assert_eq!(encode_segment("Half-Life 2"), "Half-Life%202");
        assert_eq!(encode_segment("Pokémon"), "Pok%C3%A9mon");
    }

    #[test]
    fn writes_lossless_webp() {
        use image::ImageEncoder;

        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
            .expect("PNG de prueba");

        let path = std::env::temp_dir().join(format!(
            "atlas-launcher-webp-test-{}.webp",
            std::process::id()
        ));
        write_webp(&png, &path).expect("Conversión a WebP");

        let bytes = std::fs::read(&path).expect("Leer WebP");
        assert!(bytes.len() > 12);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WEBP");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cleans_game_title() {
        assert_eq!(clean_game_title("XCOMLauncher.exe"), "XCOM");
        assert_eq!(clean_game_title("DragonAge2Launcher.exe"), "DragonAge2");
        assert_eq!(clean_game_title("Hollow Knight - Acceso directo"), "Hollow Knight");
        assert_eq!(clean_game_title("Cyberpunk 2077 [FitGirl Repack]"), "Cyberpunk 2077");
        assert_eq!(clean_game_title("The_Witcher_3_Wild_Hunt.exe"), "The Witcher 3 Wild Hunt");
        assert_eq!(
            clean_game_title("Death Road to Canada v23 07 2018-PiviGames blog"),
            "Death Road to Canada"
        );
    }

    #[test]
    fn normalizes_igdb_cover() {
        let image_id = IgdbGame {
            id: 1,
            name: "X".to_string(),
            first_release_date: None,
            cover: Some(IgdbCover {
                url: None,
                image_id: Some("abc123".to_string()),
            }),
            genres: Vec::new(),
            platforms: Vec::new(),
            total_rating: None,
        };
        assert_eq!(
            normalize_igdb_cover(&image_id),
            Some("https://images.igdb.com/igdb/image/upload/t_cover_big_2x/abc123.jpg".to_string())
        );

        let with_url = IgdbGame {
            cover: Some(IgdbCover {
                url: Some("//images.igdb.com/igdb/image/upload/t_thumb/abc.jpg".to_string()),
                image_id: None,
            }),
            ..image_id
        };
        assert_eq!(
            normalize_igdb_cover(&with_url),
            Some("https://images.igdb.com/igdb/image/upload/t_cover_big_2x/abc.jpg".to_string())
        );
    }

    #[test]
    fn validates_steam_store_title_matches() {
        assert!(!steam_title_matches(
            "League of Legends",
            "CONVERGENCE: A League of Legends Story"
        ));
        assert!(!steam_title_matches(
            "Football Manager 2023",
            "Football Manager 2023 In-Game Editor"
        ));
        assert!(!steam_title_matches("Pac-Man World Rally", "Skill Rally"));
        assert!(steam_title_matches(
            "Sea Dogs: City of Abandoned Ships",
            "Sea Dogs: City of Abandoned Ships"
        ));
        assert!(steam_title_matches("Left 4 Dead 2", "Left 4 Dead 2"));
    }

    #[test]
    fn scores_wikipedia_candidates_accurately() {
        let portrait = WikiThumb {
            source: "https://upload.wikimedia.org/wikipedia/en/a/ab/cover.jpg".to_string(),
            width: Some(250),
            height: Some(350),
        };

        assert!(score_wikipedia_candidate(
            "Grand Theft Auto: San Andreas",
            Some(2004),
            "Grand Theft Auto (video game)",
            &portrait,
            0
        )
        .is_none());

        assert!(score_wikipedia_candidate(
            "Grand Theft Auto: San Andreas",
            Some(2004),
            "Grand Theft Auto: San Andreas",
            &portrait,
            1
        )
        .is_some());

        assert!(score_wikipedia_candidate(
            "WWE SmackDown vs. Raw 2011",
            Some(2010),
            "WWE SmackDown vs. Raw 2010",
            &portrait,
            0
        )
        .is_none());

        assert!(score_wikipedia_candidate(
            "WWE SmackDown vs. Raw 2011",
            Some(2010),
            "WWE SmackDown vs. Raw 2011",
            &portrait,
            1
        )
        .is_some());

        assert!(score_wikipedia_candidate(
            "Dragon Ball Z: Budokai Tenkaichi 3",
            Some(2007),
            "Dragon Ball Z: Budokai (video game)",
            &portrait,
            0
        )
        .is_none());

        assert!(score_wikipedia_candidate(
            "Dragon Ball Z: Budokai Tenkaichi 3",
            Some(2007),
            "Dragon Ball Z: Budokai Tenkaichi 3",
            &portrait,
            1
        )
        .is_some());

        assert!(score_wikipedia_candidate(
            "League of Legends",
            Some(2009),
            "Jinx (League of Legends)",
            &portrait,
            1
        )
        .is_none());
    }
}
