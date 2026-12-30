//! Persistent Continue Watching / playback progress for Videolibarr online streams.
//!
//! Stores a fast local JSON mirror (`online_progress.json` beside `videolibarr.json`) and
//! asynchronously syncs with `GET/PUT/DELETE /api/stream/progress` on the Videolibarr server.
//! Home's `catalog_fetch` reads [`active_entries`] without blocking, and `metadata` reads
//! [`get`] when opening an online title in `DetailScreen`.
use super::api;
use super::config;
use super::models::OnlineProgressEntry;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE_NAME: &str = "online_progress.json";

struct Store {
    entries: HashMap<String, OnlineProgressEntry>,
    gen: u32,
}

static PROGRESS: LazyLock<Mutex<Store>> = LazyLock::new(|| {
    Mutex::new(Store {
        entries: HashMap::new(),
        gen: 1,
    })
});

pub(crate) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn candidates() -> Vec<PathBuf> {
    nj_base::paths::jellyfin_candidates()
        .into_iter()
        .filter_map(|p| p.parent().map(|dir| dir.join(FILE_NAME)))
        .collect()
}

fn persist_entries(entries: &HashMap<String, OnlineProgressEntry>) {
    let list: Vec<&OnlineProgressEntry> = entries.values().collect();
    let Ok(payload) = serde_json::to_vec(&list) else {
        return;
    };
    for path in candidates() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &payload)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .is_ok()
        {
            break;
        }
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Load cached progress from disk at boot and trigger a non-blocking server sync if configured.
pub(crate) fn load() {
    let mut loaded: HashMap<String, OnlineProgressEntry> = HashMap::new();
    for path in candidates() {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(list) = serde_json::from_slice::<Vec<OnlineProgressEntry>>(&bytes) {
                for item in list {
                    if !item.key.is_empty() {
                        loaded.insert(item.key.clone(), item);
                    }
                }
                break;
            }
        }
    }
    {
        let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        g.entries = loaded;
        g.gen = g.gen.wrapping_add(1).max(1);
    }
    if config::current().is_configured() {
        spawn_refresh_from_server();
    }
}

/// Monotonic generation bumped on any local or synced progress change.
pub(crate) fn generation() -> u32 {
    PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).gen
}

/// Look up saved progress for a single online `rk` (`"movie:<id>"` or `"series:<id>"`).
pub(crate) fn get(rk: &str) -> Option<OnlineProgressEntry> {
    PROGRESS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .get(rk)
        .cloned()
}

/// Active Continue Watching items (unwatched, >= 15s, < 90%), sorted newest-first.
pub(crate) fn active_entries() -> Vec<OnlineProgressEntry> {
    let mut items: Vec<OnlineProgressEntry> = PROGRESS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .values()
        .filter(|e| e.is_in_progress())
        .cloned()
        .collect();
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    items
}

/// Update progress locally (immediate UI effect) and sync to Videolibarr off-thread.
pub(crate) fn record(mut entry: OnlineProgressEntry) {
    if entry.key.is_empty() {
        return;
    }
    if entry.updated_at <= 0 {
        entry.updated_at = now_unix_secs();
    }
    let snapshot = {
        let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        // Preserve previously stored release/backdrop/poster if caller passed blanks.
        if let Some(prev) = g.entries.get(&entry.key) {
            if entry.poster.is_empty() {
                entry.poster = prev.poster.clone();
            }
            if entry.backdrop.is_empty() {
                entry.backdrop = prev.backdrop.clone();
            }
            if entry.overview.is_empty() {
                entry.overview = prev.overview.clone();
            }
            if entry.torrent_hash.is_empty() {
                entry.torrent_hash = prev.torrent_hash.clone();
            }
            if entry.file_id.is_none() {
                entry.file_id = prev.file_id;
            }
            if entry.stream_url.is_empty() {
                entry.stream_url = prev.stream_url.clone();
            }
            if entry.release_title.is_empty() {
                entry.release_title = prev.release_title.clone();
            }
            if entry.release_json.is_empty() {
                entry.release_json = prev.release_json.clone();
            }
            if entry.duration_ms <= 0 {
                entry.duration_ms = prev.duration_ms;
            }
        }
        g.entries.insert(entry.key.clone(), entry.clone());
        g.gen = g.gen.wrapping_add(1).max(1);
        g.entries.clone()
    };
    nj_machine::idle::invalidate();
    let _ = nj_base::task::spawn_small("online-prog", move || {
        persist_entries(&snapshot);
        if config::current().is_configured() {
            let _ = api::put_progress(&entry);
        }
    });
}

/// Remove an entry from Continue Watching locally and on Videolibarr.
pub(crate) fn remove(rk: &str) {
    let key = rk.to_owned();
    let snapshot = {
        let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
        let removed = g.entries.remove(&key).is_some();
        if !removed {
            return;
        }
        g.gen = g.gen.wrapping_add(1).max(1);
        g.entries.clone()
    };
    nj_machine::idle::invalidate();
    let _ = nj_base::task::spawn_small("online-prog-del", move || {
        persist_entries(&snapshot);
        if config::current().is_configured() {
            let _ = api::delete_progress(&key);
        }
    });
}

/// Fetch server progress list off-thread and merge newer entries into the local store.
/// Also lazily backfills missing synopses (`overview`) for active Continue Watching items
/// (both local and synced) so Home's Hero billboard always displays a full description.
pub(crate) fn spawn_refresh_from_server() {
    let _ = nj_base::task::spawn_small("online-prog-sync", || {
        match api::fetch_progress(true) {
            Ok(remote) => {
                let mut changed = false;
                let snapshot = {
                    let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
                    for mut item in remote {
                        if let Some(prev) = g.entries.get(&item.key) {
                            if item.overview.is_empty() && !prev.overview.is_empty() {
                                item.overview = prev.overview.clone();
                            }
                        }
                        let replace = g.entries.get(&item.key).is_none_or(|cur| {
                            item.updated_at > cur.updated_at
                                || (cur != &item && item.updated_at >= cur.updated_at)
                        });
                        if replace {
                            g.entries.insert(item.key.clone(), item);
                            changed = true;
                        }
                    }
                    if changed {
                        g.gen = g.gen.wrapping_add(1).max(1);
                    }
                    g.entries.clone()
                };
                if changed {
                    persist_entries(&snapshot);
                    nj_machine::idle::invalidate();
                }
            }
            Err(e) => {
                nj_base::eventlog::log(&format!("online: progress sync failed: {e:?}"));
            }
        }

        // Phase 2: backfill missing overview for any active Continue Watching entries (at most 6).
        let need_overview: Vec<(String, super::models::OnlineKind, i64)> = {
            let g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
            g.entries
                .values()
                .filter(|e| e.is_in_progress() && e.overview.is_empty())
                .take(6)
                .map(|e| (e.key.clone(), e.kind, e.tmdb_id))
                .collect()
        };
        for (key, kind, tmdb_id) in need_overview {
            let Ok(det) = api::details(kind, tmdb_id) else {
                continue;
            };
            if det.card.overview.is_empty() {
                continue;
            }
            let (updated_entry, snapshot) = {
                let mut g = PROGRESS.lock().unwrap_or_else(|e| e.into_inner());
                let Some(entry) = g.entries.get_mut(&key) else {
                    continue;
                };
                entry.overview = det.card.overview;
                if entry.backdrop.is_empty() {
                    entry.backdrop = det.card.backdrop;
                }
                if entry.poster.is_empty() {
                    entry.poster = det.card.poster;
                }
                let cloned = entry.clone();
                g.gen = g.gen.wrapping_add(1).max(1);
                (cloned, g.entries.clone())
            };
            persist_entries(&snapshot);
            let _ = api::put_progress(&updated_entry);
            nj_machine::idle::invalidate();
        }
    });
}
