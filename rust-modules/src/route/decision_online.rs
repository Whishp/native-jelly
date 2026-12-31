//! Direct external HTTP stream routing (Videolibarr / TorrServer) & online Continue Watching
//! persistence. Kept out of `route/decision.rs` for minimal upstream merge diff and clean
//! portability to Plex (`plyn`).

use super::*;

pub(crate) fn is_direct_external(ps: &PlaybackSession) -> bool {
    ps.direct_external
}

/// Seed initial active audio track for a direct external stream once FFmpeg discovers tracks.
pub(crate) fn seed_direct_audio(ps: &mut PlaybackSession, audio: CarriedAudio) {
    if ps.direct_external && ps.cur_audio.is_none() {
        ps.cur_audio = Some(audio);
    }
}

/// Start a direct HTTP stream (used by Videolibarr / TorrServer online playback).
///
/// Clears any prior media-server session state so timeline reporting, scrobbling, and
/// server transcode stops never fire for an external stream, installs HUD title/context,
/// declares video/audio/raster metadata for Starfish, and publishes the stream URL.
pub(crate) fn request_play_direct(
    ps: &mut PlaybackSession,
    meta: &mut crate::stores::metadata::MetadataStore,
    title: &str,
    ctx: &str,
    url: &str,
    decl: &crate::online::PlaybackDecl,
    online_meta: crate::online::OnlinePlayMeta,
) -> bool {
    if url.is_empty() {
        return false;
    }
    let resume_ns = online_meta.resume_ms.max(0).saturating_mul(1_000_000);
    {
        let s = &mut *ps;
        s.cinema = None;
        s.request = None;
        s.direct_external = true;
        s.requested_resume_ns = resume_ns;
        s.cur_rk = online_meta.key.clone();
        s.cur_sid = crate::online::POSTER_SERVER_ID;
        s.online_play = Some(online_meta);
        s.tsession.clear();
        s.cur_audio = None;
        s.cur_sub_sid = 0;
        s.cur_sub_sidecar = false;
        s.cur_sub_delivery = None;
        s.cur_enhancement = EnhancementOutcome::Off;
        s.up_next = None;
        s.queue = SharedQueue::EMPTY;
        s.play_verdict = None;
        s.jail_load_blocked = false;
        s.native_start_refused = None;
        s.finished = false;
        s.engine_failure = None;
        s.resolve_failed = None;
        unsafe {
            set_c(s.title.as_mut_ptr(), s.title.len(), title);
            set_c(s.ctxline.as_mut_ptr(), s.ctxline.len(), ctx);
        }
    }
    meta.run(crate::stores::metadata::MetadataCmd::RetirePlayingItem);
    meta.run(crate::stores::metadata::MetadataCmd::SetNowPlaying(None));
    crate::player::reset_audio_track();
    crate::player::reset_subtitle();

    let dovi = if decl.dovi_profile > 0 {
        crate::metadata::Dovi {
            present: true,
            profile: i64::from(decl.dovi_profile),
            bl_compat: match decl.dovi_profile {
                8 => 1,
                7 => 6,
                _ => 0,
            },
            el_present: decl.dovi_profile == 7,
            ..Default::default()
        }
    } else {
        crate::metadata::Dovi::default()
    };
    let vcodec = if decl.vcodec.is_empty() { "h264" } else { decl.vcodec.as_str() };
    let acodec = if decl.acodec.is_empty() { "aac" } else { decl.acodec.as_str() };
    let fps = 24.0;
    let (width, height) = if decl.is_4k { (3840u16, 2160u16) } else { (1920u16, 1080u16) };

    if !set_stream_declaration(ps, vcodec, acodec, fps, dovi, decl.atmos) {
        // Fallback without DV if the panel declines a DV profile declaration (e.g. P7).
        if !set_stream_declaration(ps, vcodec, acodec, fps, crate::metadata::Dovi::default(), decl.atmos) {
            return false;
        }
    }
    set_stream_source_raster(ps, width, height);
    set_url(ps, url);
    true
}

/// Persist Continue Watching progress for an active direct Videolibarr / TorrServer stream.
/// Safe to call periodically during playback and on pause/stop/EOS.
pub(crate) fn save_online_progress(ps: &PlaybackSession, pos_ns: i64, dur_ns: i64, finished: bool) {
    if !ps.direct_external {
        return;
    }
    let Some(meta) = &ps.online_play else {
        return;
    };
    if meta.key.is_empty() {
        return;
    }
    let pos_ms = (pos_ns / 1_000_000).max(0);
    let dur_ms = (dur_ns / 1_000_000).max(0);
    if pos_ms < 15_000 && !finished {
        return;
    }
    let watched = finished || (dur_ms > 0 && pos_ms >= dur_ms * 9 / 10);
    let entry = crate::online::OnlineProgressEntry {
        key: meta.key.clone(),
        kind: meta.kind,
        tmdb_id: meta.tmdb_id,
        title: meta.title.clone(),
        title_ru: meta.title_ru.clone(),
        year: meta.year,
        poster: meta.poster.clone(),
        backdrop: meta.backdrop.clone(),
        overview: meta.overview.clone(),
        season: meta.season,
        episode: meta.episode,
        episode_title: meta.episode_title.clone(),
        still: meta.still.clone(),
        position_ms: if watched { 0 } else { pos_ms },
        duration_ms: dur_ms,
        watched,
        torrent_hash: meta.torrent_hash.clone(),
        file_id: meta.file_id,
        stream_url: meta.stream_url.clone(),
        release_title: meta.release_title.clone(),
        release_json: meta.release_json.clone(),
        updated_at: crate::online::progress::now_unix_secs(),
    };
    crate::online::progress::record(entry);
}

pub(super) fn scrobble_stop_external(
    ps: &mut PlaybackSession,
    final_report: &Option<(String, i64, i64)>,
    mark_played: bool,
) {
    if let Some((_, pos_ms, dur_ms)) = final_report {
        save_online_progress(
            ps,
            pos_ms.saturating_mul(1_000_000),
            dur_ms.saturating_mul(1_000_000),
            mark_played,
        );
    }
    ps.tsession.clear();
    ps.cur_contract.remux = false;
}
