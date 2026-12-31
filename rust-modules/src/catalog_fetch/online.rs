//! Online Continue Watching entries merged into the unified Home hub deck.
//! Kept out of `catalog_fetch.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::{CwItem, PmsMovie};

pub(super) fn continue_watching_items() -> Vec<CwItem> {
    crate::online::progress::active_entries()
        .into_iter()
        .map(|entry| {
            let is_series = entry.kind == crate::online::OnlineKind::Series;
            let still = if !entry.still.is_empty() {
                entry.still.clone()
            } else {
                entry.backdrop.clone()
            };
            let title = if is_series && !entry.episode_title.is_empty() {
                entry.episode_title.clone()
            } else {
                entry.display_title().to_owned()
            };
            let show_title = if is_series {
                entry.display_title().to_owned()
            } else {
                String::new()
            };
            CwItem {
                last_viewed_at: entry.updated_at,
                m: PmsMovie {
                    sid: crate::online::POSTER_SERVER_ID,
                    sec: 0,
                    title,
                    initial: None,
                    year: entry.year.unwrap_or(0),
                    rating: String::new(),
                    dur_ns: entry.duration_ms.saturating_mul(1_000_000),
                    part: String::new(),
                    thumb: entry.poster,
                    still,
                    art: entry.backdrop,
                    summary: entry.overview,
                    rk: entry.key,
                    vcodec: String::new(),
                    acodec: String::new(),
                    blur: [[0.0; 3]; 4],
                    has_blur: false,
                    kind: if is_series { 3 } else { 0 },
                    resume_ms: entry.position_ms,
                    show_rk: String::new(),
                    season_index: entry.season.unwrap_or(0),
                    show_title,
                    ep_index: entry.episode.unwrap_or(0),
                    unwatched: false,
                    watched: false,
                    aired: String::new(),
                    child_count: 0,
                },
            }
        })
        .collect()
}
