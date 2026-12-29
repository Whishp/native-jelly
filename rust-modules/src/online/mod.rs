//! Videolibarr online catalog & TorrServer streaming backend.
//!
//! Talks to the user's `videolibarr` server over `crate::http` using `X-Api-Key`,
//! exposes TMDB shelves, search, title details (with optional `jellyfin_item_id`),
//! tracker release search, and TorrServer stream preparation (`POST /api/stream/prepare`).

pub(crate) mod api;
pub(crate) mod config;
pub(crate) mod models;

pub(crate) use api::{
    add_to_watchlist, details, fetch_poster, home_shelves, prepare_stream, search, search_releases,
    seasons, status, ApiError,
};
pub(crate) use config::{
    current as config_current, default_url_hint, load as load_config, poster_gen,
    save as save_config, server_id, OnlineConfig, POSTER_SERVER_ID,
};
pub(crate) use models::{
    OnlineCard, OnlineCredit, OnlineDetails, OnlineEpisode, OnlineKind, OnlineRelease,
    OnlineSeason, OnlineShelf, OnlineSource, PlaybackDecl, PreparedStream, StreamStatus,
    TvBadgeTone,
};
