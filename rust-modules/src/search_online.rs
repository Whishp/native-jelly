//! Videolibarr online search projection into unified Search shelves.
//! Kept out of `search.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::*;

pub(super) fn search_and_project(q: &str) -> Option<(Projection, bool)> {
    let cards = crate::online::search(q).ok()?;
    let mut out: Projection = Default::default();
    let sid = crate::online::POSTER_SERVER_ID;
    let movie_k = KINDS.iter().position(|x| *x == Kind::OnlineMovie);
    let show_k = KINDS.iter().position(|x| *x == Kind::OnlineShow);
    for card in &cards {
        let (slot, kind_id) = match card.kind {
            crate::online::OnlineKind::Movie => (movie_k, 0),
            crate::online::OnlineKind::Series => (show_k, 1),
        };
        let Some(k) = slot else { continue };
        out[k].push(Item::Media(PmsMovie {
            sid,
            rk: crate::online::format_rk(card.kind, card.tmdb_id),
            title: card.display_title().to_owned(),
            year: card.year.unwrap_or(0),
            part: if card.in_library { "in_library".to_owned() } else { String::new() },
            thumb: card.poster.clone(),
            art: card.backdrop.clone(),
            summary: card.overview.clone(),
            kind: kind_id,
            unwatched: true,
            ..Default::default()
        }));
    }
    Some((out, false))
}
