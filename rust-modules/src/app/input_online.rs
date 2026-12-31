//! Online item-menu actions (mark watched/unwatched, play from start) for Videolibarr titles.
//! Kept out of `app/input.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::*;

pub(super) fn mark_watched(rk: &str, watched: bool, item: Option<&crate::catalog_fetch::PmsMovie>) {
    if !watched {
        crate::online::progress::remove(rk);
    } else if let Some(mut entry) = crate::online::progress::get(rk) {
        entry.watched = true;
        entry.position_ms = 0;
        crate::online::progress::record(entry);
    } else if let Some((kind, tmdb_id)) = crate::online::parse_rk(rk) {
        let entry = crate::online::OnlineProgressEntry {
            key: rk.to_owned(),
            kind,
            tmdb_id,
            title: item.map(|m| m.title.clone()).unwrap_or_default(),
            watched: true,
            updated_at: crate::online::progress::now_unix_secs(),
            ..Default::default()
        };
        crate::online::progress::record(entry);
    }
}

pub(super) unsafe fn play_from_start<R: super::super::playback::PlaybackResources>(
    ps: &mut crate::route::PlaybackSession,
    pa: &mut crate::player::adapter::PlayerAdapter,
    pages: &mut crate::ui::dispatch::Dispatcher<super::super::bridge::AppHost>,
    bridge: &mut super::super::bridge::Bridge,
    playback: &mut R,
    sid: crate::catalog::ServerId,
    rk: &str,
) {
    if let Some(prog) = crate::online::progress::get(rk).filter(|p| !p.stream_url.is_empty()) {
        let (title, ctx, url, decl, meta) = prog.into_direct_play(0);
        let mounted = super::super::bridge::player(pages).is_some();
        if super::super::content::clear_engine_for_play(ps, pa, mounted)
            && crate::route::request_play_direct(
                ps,
                bridge.metadata_mut(),
                &title,
                &ctx,
                &url,
                &decl,
                meta,
            )
        {
            super::super::playback::start_playback_with(
                ps,
                pa,
                0,
                Origin::Here,
                HUD_LINGER_MS,
                None,
                pages,
                bridge,
                playback,
            );
            return;
        }
    }
    super::super::bridge::open_detail(pages, bridge, sid, rk, None, None);
}
