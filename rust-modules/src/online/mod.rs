//! Videolibarr online catalog, download & TorrServer streaming backend.
//!
//! Talks to the user's `videolibarr` server over `crate::http` using `X-Api-Key`,
//! exposes TMDB/CUB shelves, search, title details (with optional `jellyfin_item_id`),
//! tracker release search, qBittorrent download/grab, TorrServer stream preparation,
//! and Continue Watching progress sync (`/api/stream/progress`).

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
    PreparedStream, StreamStatus, TvBadgeTone,
};
