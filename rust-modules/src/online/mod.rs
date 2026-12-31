//! Videolibarr online catalog, download & TorrServer streaming backend.
//!
//! Media-server-agnostic core: talks to `videolibarr` over `crate::http` using `X-Api-Key`,
//! exposes TMDB/CUB shelves, search, title details (with optional `library_item_id` for
//! Jellyfin or Plex), tracker release search + verified voiceovers, qBittorrent download/grab,
//! TorrServer stream preparation, and Continue Watching progress sync (`/api/stream/progress`).
//!
//! ## Fork & Plex (`plyn`) Portability Layout
//! To keep upstream merge conflicts minimal and allow porting to `plyn-tv/plyn`:
//! - **Portable core** (copy verbatim): `online/*`, `screens/online*.rs`.
//! - **Thin per-layer satellites** (called via 1–10 line hooks from upstream files):
//!   - `[data]` `metadata/online.rs`, `catalog_fetch/online.rs`, `search_online.rs`
//!   - `[media]` `ff_online.rs`, `route/decision_online.rs`
//!   - `[screens]` `screens/detail/online.rs`, `screens/search/online.rs`
//!   - `[app]` `app/bridge_online.rs`, `app/content_online.rs`, `app/input_online.rs`,
//!     `app/run_online.rs`, `app/adapters/poster_online.rs`

pub(crate) mod api;
pub(crate) mod config;
pub(crate) mod models;
pub(crate) mod progress;

pub(crate) use api::{
    add_to_watchlist, details, download_release, fetch_poster, fetch_release_voices,
    grab_watchlist, home_shelves, prepare_stream, search, search_releases, seasons, shelf_page,
    status, ApiError, ReleaseVoices,
};
pub(crate) use config::{
    current as config_current, default_url_hint, is_online_server, load as load_config,
    poster_gen, save as save_config, server_id, OnlineConfig, POSTER_SERVER_ID,
};
pub(crate) use models::{
    format_rk, parse_rk, OnlineCard, OnlineEpisode, OnlineKind, OnlinePlayMeta,
    OnlineProgressEntry, OnlineRelease, OnlineSeason, OnlineShelf, OnlineSource, PlaybackDecl,
    PreparedStream, StreamStatus,
};
