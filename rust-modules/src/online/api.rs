//! HTTP/JSON client for `videolibarr` API (`/api/catalog/*`, `/api/search/releases`, `/api/stream/*`).
use super::config::{self, OnlineConfig};
use super::models::*;
use crate::catalog::Origin;
use crate::http::{self, Method};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ApiError {
    NotConfigured,
    Network,
    Unauthorized,
    Http(i32, String),
    Parse,
}

impl ApiError {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::NotConfigured => "Videolibarr is not configured".into(),
            Self::Network => "Cannot reach Videolibarr server".into(),
            Self::Unauthorized => "Videolibarr API key rejected (401)".into(),
            Self::Http(code, detail) if !detail.is_empty() => format!("HTTP {code}: {detail}"),
            Self::Http(code, _) => format!("Videolibarr HTTP {code}"),
            Self::Parse => "Unexpected response from Videolibarr".into(),
        }
    }
}

fn active_origin_and_key(cfg_override: Option<&OnlineConfig>) -> Result<(Origin, String), ApiError> {
    let cfg = match cfg_override {
        Some(c) => c.clone(),
        None => config::current(),
    };
    let origin = cfg.origin().ok_or(ApiError::NotConfigured)?;
    Ok((origin, cfg.api_key))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn get_json(path: &str, cfg_override: Option<&OnlineConfig>) -> Result<Value, ApiError> {
    let (origin, key) = active_origin_and_key(cfg_override)?;
    let key_hdr = if key.is_empty() {
        None
    } else {
        Some(format!("X-Api-Key: {key}"))
    };
    let mut headers: Vec<&str> = vec!["Accept: application/json"];
    if let Some(ref h) = key_hdr {
        headers.push(h.as_str());
    }
    let reply = http::request(&origin, path, Method::Get, &headers, None).ok_or(ApiError::Network)?;
    parse_reply(reply)
}

/// Fetch a proxied TMDB poster/backdrop image from Videolibarr (`/api/img/*`) without registering
/// Videolibarr as a Plex/Jellyfin catalog server.
pub(crate) fn fetch_poster(path: &str, expected_gen: u32) -> Option<crate::catalog::ArtFetch> {
    if config::poster_gen() != expected_gen || !path.starts_with("/api/img/") {
        return None;
    }
    let cfg = config::current();
    let origin = cfg.origin()?;
    let key_hdr = if cfg.api_key.is_empty() {
        None
    } else {
        Some(format!("X-Api-Key: {}", cfg.api_key))
    };
    let mut headers: Vec<&str> = Vec::new();
    if let Some(ref h) = key_hdr {
        headers.push(h.as_str());
    }
    let outcome = match http::request(&origin, path, Method::Get, &headers, None) {
        Some(r) if r.ok() => crate::catalog::ArtFetch::Bytes(r.body),
        Some(r) => crate::catalog::ArtFetch::Status(r.status),
        None => crate::catalog::ArtFetch::NoResponse,
    };
    Some(outcome)
}

fn post_json(path: &str, payload: &Value, cfg_override: Option<&OnlineConfig>) -> Result<Value, ApiError> {
    send_json(Method::Post, path, payload, cfg_override)
}

fn put_json(path: &str, payload: &Value, cfg_override: Option<&OnlineConfig>) -> Result<Value, ApiError> {
    send_json(Method::Put, path, payload, cfg_override)
}

fn send_json(
    method: Method,
    path: &str,
    payload: &Value,
    cfg_override: Option<&OnlineConfig>,
) -> Result<Value, ApiError> {
    let (origin, key) = active_origin_and_key(cfg_override)?;
    let body = serde_json::to_vec(payload).map_err(|_| ApiError::Parse)?;
    let key_hdr = if key.is_empty() {
        None
    } else {
        Some(format!("X-Api-Key: {key}"))
    };
    let mut headers: Vec<&str> = vec![
        "Accept: application/json",
        "Content-Type: application/json",
    ];
    if let Some(ref h) = key_hdr {
        headers.push(h.as_str());
    }
    let reply = http::request_with_body(&origin, path, method, &headers, &body, None)
        .ok_or(ApiError::Network)?;
    parse_reply(reply)
}

fn delete_json(path: &str, cfg_override: Option<&OnlineConfig>) -> Result<Value, ApiError> {
    let (origin, key) = active_origin_and_key(cfg_override)?;
    let key_hdr = if key.is_empty() {
        None
    } else {
        Some(format!("X-Api-Key: {key}"))
    };
    let mut headers: Vec<&str> = vec!["Accept: application/json"];
    if let Some(ref h) = key_hdr {
        headers.push(h.as_str());
    }
    let reply = http::request(&origin, path, Method::Delete, &headers, None).ok_or(ApiError::Network)?;
    parse_reply(reply)
}

fn parse_reply(reply: http::Reply) -> Result<Value, ApiError> {
    if reply.status == 401 || reply.status == 403 {
        return Err(ApiError::Unauthorized);
    }
    if !(200..300).contains(&reply.status) {
        let detail = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .and_then(|v| {
                v.get("detail")
                    .or_else(|| v.get("error"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        return Err(ApiError::Http(reply.status, detail));
    }
    serde_json::from_slice::<Value>(&reply.body).map_err(|_| ApiError::Parse)
}

/// `GET /api/stream/status` — verify Videolibarr reachability & TorrServer readiness.
pub(crate) fn status(cfg_override: Option<&OnlineConfig>) -> Result<StreamStatus, ApiError> {
    let v = get_json("/api/stream/status", cfg_override)?;
    Ok(StreamStatus {
        configured: v.get("configured").and_then(Value::as_bool).unwrap_or(false),
        public_url: v
            .get("publicUrl")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn shelf_specs(source: OnlineSource) -> &'static [(&'static str, &'static str, &'static str, Option<OnlineKind>)] {
    match source {
        OnlineSource::Tmdb => &[
            ("trending", "В тренде", "/api/catalog/section/trending?kind=all&period=week", None),
            ("now_playing", "Сейчас в кино", "/api/catalog/section/now_playing?kind=movie", Some(OnlineKind::Movie)),
            ("popular_movies", "Популярные фильмы", "/api/catalog/section/popular_movies?kind=movie", Some(OnlineKind::Movie)),
            ("popular_series", "Популярные сериалы", "/api/catalog/section/popular_series?kind=series", Some(OnlineKind::Series)),
        ],
        OnlineSource::Cub => &[
            ("cub_now", "Сейчас смотрят (CUB)", "/api/catalog/cub/section/now_playing", None),
            ("cub_latest", "Новинки (CUB)", "/api/catalog/cub/section/latest", None),
            ("cub_fire", "Популярное · Огонь (CUB)", "/api/catalog/cub/section/fire", Some(OnlineKind::Movie)),
            ("cub_uhd", "В 4K качестве (CUB)", "/api/catalog/cub/section/uhd", Some(OnlineKind::Movie)),
            ("cub_top_movies", "Топ 100 фильмов (CUB)", "/api/catalog/cub/section/top_movies", Some(OnlineKind::Movie)),
            ("cub_top_tv", "Топ 100 сериалов (CUB)", "/api/catalog/cub/section/top_tv", Some(OnlineKind::Series)),
        ],
    }
}

fn shelf_has_more(v: &Value, page: u32, count: usize) -> bool {
    if let Some(hm) = v.get("has_more").and_then(Value::as_bool) {
        return hm;
    }
    if let Some(tp) = v.get("total_pages").and_then(Value::as_u64) {
        return u64::from(page) < tp;
    }
    count >= 16
}

/// Fetch the main Online tab shelves (Lampa-style TMDB or CUB / cub.red rows).
pub(crate) fn home_shelves(source: OnlineSource) -> Result<Vec<OnlineShelf>, ApiError> {
    let specs = shelf_specs(source);
    let mut shelves = Vec::new();
    let mut last_err: Option<ApiError> = None;
    for &(key, title, path, default_kind) in specs {
        match get_json(path, None) {
            Ok(v) => {
                let items: Vec<OnlineCard> = v
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|it| OnlineCard::from_json(it, default_kind))
                            .collect()
                    })
                    .unwrap_or_default();
                if !items.is_empty() {
                    let has_more = shelf_has_more(&v, 1, items.len());
                    shelves.push(OnlineShelf {
                        key: key.to_owned(),
                        title: title.to_owned(),
                        items,
                        has_more,
                    });
                }
            }
            Err(e) => {
                nj_base::eventlog::log(&format!("online: shelf {key} failed: {}", e.message()));
                last_err = Some(e);
            }
        }
    }
    if shelves.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok(shelves)
}

/// Fetch the next page (`page >= 2`) of a single Catalog shelf ("Показать ещё").
pub(crate) fn shelf_page(
    source: OnlineSource,
    key: &str,
    page: u32,
) -> Result<(Vec<OnlineCard>, bool), ApiError> {
    let Some(&(_, _, base_path, default_kind)) =
        shelf_specs(source).iter().find(|&&(k, _, _, _)| k == key)
    else {
        return Ok((Vec::new(), false));
    };
    let sep = if base_path.contains('?') { '&' } else { '?' };
    let path = format!("{base_path}{sep}page={}", page.max(1));
    let v = get_json(&path, None)?;
    let items: Vec<OnlineCard> = v
        .get("items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|it| OnlineCard::from_json(it, default_kind))
                .collect()
        })
        .unwrap_or_default();
    let has_more = !items.is_empty() && shelf_has_more(&v, page.max(1), items.len());
    Ok((items, has_more))
}

/// `GET /api/catalog/search?q=...&kind=all`
pub(crate) fn search(query: &str) -> Result<Vec<OnlineCard>, ApiError> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let path = format!("/api/catalog/search?q={}&kind=all", percent_encode(q));
    let v = get_json(&path, None)?;
    Ok(v.get("items")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|it| OnlineCard::from_json(it, None))
                .collect()
        })
        .unwrap_or_default())
}

/// `GET /api/catalog/{kind}/{tmdb_id}?include_jellyfin=1`
pub(crate) fn details(kind: OnlineKind, tmdb_id: i64) -> Result<OnlineDetails, ApiError> {
    let path = format!("/api/catalog/{}/{}?include_jellyfin=1", kind.as_str(), tmdb_id);
    let v = get_json(&path, None)?;
    let card = OnlineCard::from_json(&v, Some(kind)).unwrap_or_else(|| OnlineCard {
        tmdb_id,
        kind,
        ..Default::default()
    });
    let jellyfin_item_id = v
        .get("jellyfin_item_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let in_watchlist = v.get("in_watchlist").and_then(Value::as_bool).unwrap_or(false);
    let genres = v
        .get("genres")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let tagline = v
        .get("tagline")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let runtime = v
        .get("runtime")
        .and_then(Value::as_i64)
        .filter(|&n| n > 0)
        .map(|n| n as i32);
    let imdb_rating = v
        .get("imdb_rating")
        .and_then(Value::as_f64)
        .filter(|&n| n > 0.0)
        .map(|n| n as f32);
    let tomato_rating = v
        .get("tomato_rating")
        .and_then(Value::as_i64)
        .filter(|&n| n > 0)
        .map(|n| n as i32);
    let vote_average = v
        .get("vote_average")
        .or_else(|| v.get("rating"))
        .and_then(Value::as_f64)
        .unwrap_or(card.rating as f64) as f32;
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let cast = v
        .get("credits")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(24)
                .filter_map(|p| {
                    let name = p.get("name").and_then(Value::as_str)?.trim().to_owned();
                    if name.is_empty() {
                        return None;
                    }
                    let character = p
                        .get("character")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let profile = normalize_img_path(p.get("profile").and_then(Value::as_str));
                    Some(OnlineCredit {
                        name,
                        character,
                        profile,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let recommendations = v
        .get("recommendations")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(20)
                .filter_map(|it| OnlineCard::from_json(it, Some(kind)))
                .collect()
        })
        .unwrap_or_default();
    Ok(OnlineDetails {
        card,
        jellyfin_item_id,
        in_watchlist,
        genres,
        tagline,
        runtime,
        imdb_rating,
        tomato_rating,
        vote_average,
        status,
        cast,
        recommendations,
    })
}

/// `GET /api/catalog/series/{tmdb_id}/seasons`
pub(crate) fn seasons(tmdb_id: i64) -> Result<Vec<OnlineSeason>, ApiError> {
    let path = format!("/api/catalog/series/{tmdb_id}/seasons");
    let v = get_json(&path, None)?;
    let mut out = Vec::new();
    for s in v.get("seasons").and_then(Value::as_array).into_iter().flatten() {
        let season_num = s.get("season").and_then(Value::as_i64).unwrap_or(0) as i32;
        if season_num <= 0 {
            continue;
        }
        let name = s
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Сезон {season_num}"));
        let mut episodes = Vec::new();
        for e in s.get("episodes").and_then(Value::as_array).into_iter().flatten() {
            let ep_num = e.get("episode").and_then(Value::as_i64).unwrap_or(0) as i32;
            if ep_num <= 0 {
                continue;
            }
            episodes.push(OnlineEpisode {
                episode: ep_num,
                title: e.get("title").and_then(Value::as_str).unwrap_or("").to_owned(),
                overview: e.get("overview").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
                still: normalize_img_path(e.get("still").and_then(Value::as_str)),
                air_date: e.get("air_date").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
                runtime: e.get("runtime").and_then(Value::as_i64).filter(|&n| n > 0).map(|n| n as i32),
                have: e.get("have").and_then(Value::as_bool).unwrap_or(false),
            });
        }
        out.push(OnlineSeason {
            season: season_num,
            name,
            episodes,
        });
    }
    Ok(out)
}

/// `POST /api/search/releases` (fast preview mode, `deferPageChecks: true`).
pub(crate) fn search_releases(
    card: &OnlineCard,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<Vec<OnlineRelease>, ApiError> {
    let fetch_with_query = |query_override: Option<String>| -> Result<Vec<OnlineRelease>, ApiError> {
        let mut payload = json!({
            "kind": card.kind.as_str(),
            "tmdb_id": card.tmdb_id,
            "title": card.title,
            "title_ru": if card.title_ru.is_empty() { Value::Null } else { Value::String(card.title_ru.clone()) },
            "year": card.year,
            "season": season,
            "episode": episode,
            "deferPageChecks": true,
        });
        if let Some(q) = query_override {
            payload["query"] = Value::String(q);
        }
        let v = post_json("/api/search/releases", &payload, None)?;
        Ok(v.get("releases")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(OnlineRelease::from_json)
                    .filter(|r| !r.is_banned)
                    .collect()
            })
            .unwrap_or_default())
    };

    let mut out = fetch_with_query(None)?;
    // Fallback to Russian title when short/ambiguous English titles (e.g. "FROM" / "Извне")
    // yield 0 usable releases on RuTor.
    if out.is_empty()
        && !card.title_ru.is_empty()
        && !card.title_ru.eq_ignore_ascii_case(&card.title)
    {
        let ru_query = match (card.kind, card.year) {
            (OnlineKind::Movie, Some(y)) => format!("{} {y}", card.title_ru),
            _ => card.title_ru.clone(),
        };
        if let Ok(ru_list) = fetch_with_query(Some(ru_query)) {
            if !ru_list.is_empty() {
                out = ru_list;
            }
        }
    }
    // Online streaming sort: live torrents (seeders > 0) always ahead of dead S:0 torrents,
    // preserving Videolibarr's scoring profile order, then non-blocking TV compat, then seeders.
    out.sort_by(|a, b| {
        b.is_live()
            .cmp(&a.is_live())
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| a.has_blocking_tv_warn().cmp(&b.has_blocking_tv_warn()))
            .then_with(|| b.seeders.cmp(&a.seeders))
    });
    Ok(out)
}

/// Verified audio voiceovers / studios fetched from the release's tracker page (`POST /api/search/voices`).
#[derive(Clone, Debug, Default)]
pub(crate) struct ReleaseVoices {
    pub voices: Vec<String>,
    pub voices_by_type: Vec<(String, Vec<String>)>,
    pub voice_types: Vec<String>,
    pub status: String,
    pub has_uk_subs: bool,
}

/// `POST /api/search/voices` — fetch exact voiceover studio list from the release's tracker page.
pub(crate) fn fetch_release_voices(release: &OnlineRelease) -> Result<ReleaseVoices, ApiError> {
    let payload = json!({
        "release": release.raw,
    });
    let v = post_json("/api/search/voices", &payload, None)?;
    let voices = v
        .get("voices")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let voices_by_type = v
        .get("voicesByType")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    let kind = g.get("type")?.as_str()?.trim().to_ascii_uppercase();
                    if kind.is_empty() {
                        return None;
                    }
                    let names: Vec<String> = g
                        .get("names")?
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    (!names.is_empty()).then_some((kind, names))
                })
                .collect()
        })
        .unwrap_or_default();
    let voice_types = v
        .get("voiceTypes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let has_uk_subs = v
        .get("subtitles")
        .and_then(|s| s.get("languages"))
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|l| l.eq_ignore_ascii_case("uk"))
        });
    Ok(ReleaseVoices {
        voices,
        voices_by_type,
        voice_types,
        status,
        has_uk_subs,
    })
}

/// `POST /api/stream/prepare` — upload `.torrent`/magnet to TorrServer and return direct LAN URLs.
pub(crate) fn prepare_stream(
    release: &OnlineRelease,
    kind: OnlineKind,
    title: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<PreparedStream, ApiError> {
    let payload = json!({
        "release": release.raw,
        "kind": kind.as_str(),
        "title": title,
        "season": season,
        "episode": episode,
    });
    let v = post_json("/api/stream/prepare", &payload, None)?;
    let recommended_file_id = v
        .get("recommendedFileId")
        .and_then(Value::as_i64)
        .map(|n| n as i32);
    let mut files = Vec::new();
    for f in v.get("files").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = f.get("id").and_then(Value::as_i64).map(|n| n as i32) else {
            continue;
        };
        let Some(stream_url) = f.get("streamUrl").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        files.push(StreamFile {
            id,
            name: f.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
            size: f.get("size").and_then(Value::as_u64).unwrap_or(0),
            season: f.get("season").and_then(Value::as_i64).map(|n| n as i32),
            episode: f.get("episode").and_then(Value::as_i64).map(|n| n as i32),
            stream_url,
        });
    }
    let hash = v.get("hash").and_then(Value::as_str).unwrap_or("").to_owned();
    Ok(PreparedStream {
        hash,
        recommended_file_id,
        files,
    })
}

/// `POST /api/watchlist` — add movie/series to Videolibarr library for downloading.
pub(crate) fn add_to_watchlist(card: &OnlineCard) -> Result<i64, ApiError> {
    let payload = json!({
        "kind": card.kind.as_str(),
        "tmdb_id": card.tmdb_id,
        "title": card.title,
        "title_ru": if card.title_ru.is_empty() { Value::Null } else { Value::String(card.title_ru.clone()) },
        "year": card.year,
        "poster": if card.poster.is_empty() { Value::Null } else { Value::String(card.poster.clone()) },
    });
    let v = post_json("/api/watchlist", &payload, None)?;
    Ok(v.get("id").and_then(Value::as_i64).unwrap_or(0))
}

/// `POST /api/watchlist/:id/grab` — ask Videolibarr to immediately pick & send the best release to qBittorrent.
pub(crate) fn grab_watchlist(wl_id: i64, season: Option<i32>) -> Result<i64, ApiError> {
    let payload = match season {
        Some(s) if s > 0 => json!({ "season": s }),
        _ => json!({}),
    };
    let v = post_json(&format!("/api/watchlist/{wl_id}/grab"), &payload, None)?;
    Ok(v.get("sent").and_then(Value::as_i64).unwrap_or(0))
}

/// Add title to Videolibarr watchlist and send a specific chosen release to qBittorrent (`POST /api/search/download`).
pub(crate) fn download_release(
    card: &OnlineCard,
    release: &OnlineRelease,
    season: Option<i32>,
    episode: Option<i32>,
) -> Result<(), ApiError> {
    let wl_id = add_to_watchlist(card)?;
    if wl_id <= 0 {
        return Err(ApiError::Parse);
    }
    let payload = json!({
        "wl_id": wl_id,
        "release": release.raw,
        "season": season,
        "episode": episode,
    });
    let _ = post_json("/api/search/download", &payload, None)?;
    Ok(())
}

/// `GET /api/stream/progress` — list saved online Continue Watching items.
pub(crate) fn fetch_progress(include_all: bool) -> Result<Vec<OnlineProgressEntry>, ApiError> {
    let path = if include_all {
        "/api/stream/progress?all=1"
    } else {
        "/api/stream/progress"
    };
    let v = get_json(path, None)?;
    Ok(v.get("items")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(OnlineProgressEntry::from_json).collect())
        .unwrap_or_default())
}

/// `PUT /api/stream/progress` — upsert playback progress on Videolibarr.
pub(crate) fn put_progress(entry: &OnlineProgressEntry) -> Result<(), ApiError> {
    let payload = json!({
        "key": entry.key,
        "kind": entry.kind.as_str(),
        "tmdb_id": entry.tmdb_id,
        "title": entry.title,
        "title_ru": if entry.title_ru.is_empty() { Value::Null } else { Value::String(entry.title_ru.clone()) },
        "year": entry.year,
        "poster": if entry.poster.is_empty() { Value::Null } else { Value::String(entry.poster.clone()) },
        "backdrop": if entry.backdrop.is_empty() { Value::Null } else { Value::String(entry.backdrop.clone()) },
        "overview": if entry.overview.is_empty() { Value::Null } else { Value::String(entry.overview.clone()) },
        "season": entry.season,
        "episode": entry.episode,
        "episode_title": if entry.episode_title.is_empty() { Value::Null } else { Value::String(entry.episode_title.clone()) },
        "still": if entry.still.is_empty() { Value::Null } else { Value::String(entry.still.clone()) },
        "position_ms": entry.position_ms,
        "duration_ms": entry.duration_ms,
        "watched": entry.watched,
        "torrent_hash": if entry.torrent_hash.is_empty() { Value::Null } else { Value::String(entry.torrent_hash.clone()) },
        "file_id": entry.file_id,
        "stream_url": if entry.stream_url.is_empty() { Value::Null } else { Value::String(entry.stream_url.clone()) },
        "release_title": if entry.release_title.is_empty() { Value::Null } else { Value::String(entry.release_title.clone()) },
        "release_json": if entry.release_json.is_empty() { Value::Null } else { Value::String(entry.release_json.clone()) },
        "updated_at": entry.updated_at,
    });
    let _ = put_json("/api/stream/progress", &payload, None)?;
    Ok(())
}

/// `DELETE /api/stream/progress/:key` — remove an item from Continue Watching.
pub(crate) fn delete_progress(key: &str) -> Result<(), ApiError> {
    let enc = percent_encode(key);
    let _ = delete_json(&format!("/api/stream/progress/{enc}"), None)?;
    Ok(())
}
