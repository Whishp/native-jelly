//! Persistent Videolibarr connection config (`videolibarr.json`), stored beside `jellyfin.json`.
//!
//! Keeps an atomic-swap in-memory cache so UI frames can check `is_configured()` / `server_id()`
//! without blocking on disk IO. Never logs `api_key`.
use super::models::OnlineSource;
use crate::catalog::{Origin, ServerId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

const FILE_NAME: &str = "videolibarr.json";

/// Dedicated sentinel `ServerId` for Videolibarr artwork fetches in `poster.rs`.
/// Deliberately NOT registered in `crate::catalog::servers` so Plex/Jellyfin hub & library
/// polling never hits the Videolibarr server.
pub(crate) const POSTER_SERVER_ID: ServerId = ServerId::from_raw(0xFFFE);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OnlineConfig {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub default_source: OnlineSource,
}

/// True when `sid` is the dedicated Videolibarr online catalog sentinel.
pub(crate) fn is_online_server(sid: ServerId) -> bool {
    sid == POSTER_SERVER_ID
}

impl OnlineConfig {
    pub(crate) fn normalized_url(&self) -> String {
        self.url.trim().trim_end_matches('/').to_owned()
    }

    pub(crate) fn origin(&self) -> Option<Origin> {
        let u = self.normalized_url();
        if u.is_empty() {
            return None;
        }
        Origin::parse(&u)
    }

    pub(crate) fn is_configured(&self) -> bool {
        self.origin().is_some()
    }
}

struct LiveState {
    config: OnlineConfig,
    gen: u32,
    loaded: bool,
}

static LIVE: Mutex<LiveState> = Mutex::new(LiveState {
    config: OnlineConfig {
        url: String::new(),
        api_key: String::new(),
        default_source: OnlineSource::Tmdb,
    },
    gen: 1,
    loaded: false,
});

/// Candidate paths for `videolibarr.json`, mirroring `nj_base::paths::jellyfin_candidates()`.
fn candidates() -> Vec<PathBuf> {
    nj_base::paths::jellyfin_candidates()
        .into_iter()
        .filter_map(|p| p.parent().map(|dir| dir.join(FILE_NAME)))
        .collect()
}

/// Load `videolibarr.json` from the writable app dir (once at boot, or explicitly).
pub(crate) fn load() -> OnlineConfig {
    let mut found = OnlineConfig::default();
    for path in candidates() {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(parsed) = serde_json::from_slice::<OnlineConfig>(&bytes) {
                found = parsed;
                nj_base::eventlog::log(&format!(
                    "online: loaded videolibarr config (configured={})",
                    found.is_configured()
                ));
                break;
            }
        }
    }
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    g.config = found.clone();
    g.gen = g.gen.wrapping_add(1).max(1);
    g.loaded = true;
    found
}

/// Current in-memory config snapshot (fast, non-blocking).
pub(crate) fn current() -> OnlineConfig {
    let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    g.config.clone()
}

/// Sentinel `ServerId` used by `poster.rs` for `/api/img/*`, or `ServerId::UNSET` when unconfigured.
pub(crate) fn server_id() -> ServerId {
    let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if g.config.is_configured() {
        POSTER_SERVER_ID
    } else {
        ServerId::UNSET
    }
}

/// Monotonic generation bumped whenever `videolibarr.json` is loaded or saved.
pub(crate) fn poster_gen() -> u32 {
    let g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    g.gen
}

/// Persist `cfg` atomically (tmp + rename) and refresh the live cache.
pub(crate) fn save(mut cfg: OnlineConfig) -> Result<(), String> {
    cfg.url = cfg.normalized_url();
    cfg.api_key = cfg.api_key.trim().to_owned();
    let payload = serde_json::to_vec_pretty(&cfg).map_err(|e| format!("serialize: {e}"))?;

    let mut wrote = false;
    let mut last_err = String::new();
    for path in candidates() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        match write_0600(&tmp, &payload).and_then(|()| std::fs::rename(&tmp, &path)) {
            Ok(()) => {
                wrote = true;
                break;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                last_err = e.to_string();
            }
        }
    }

    {
        let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        g.config = cfg;
        g.gen = g.gen.wrapping_add(1).max(1);
        g.loaded = true;
    }

    if wrote {
        Ok(())
    } else {
        Err(if last_err.is_empty() {
            "no writable path for videolibarr.json".into()
        } else {
            last_err
        })
    }
}

fn write_0600(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Suggest a default `videolibarr` URL on the same host as the signed-in Jellyfin server (`:8092`).
pub(crate) fn default_url_hint() -> String {
    if let Some(jf) = crate::jf::store::current() {
        if let Some(origin) = Origin::parse(&jf.server) {
            let host = origin.host();
            if !host.is_empty() {
                return format!("http://{host}:8092");
            }
        }
    }
    String::new()
}
