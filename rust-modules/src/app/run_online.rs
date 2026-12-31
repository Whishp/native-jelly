//! Per-frame direct external playback (TorrServer) track sync & Continue Watching checkpoint.
//! Kept out of `app/run.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::*;

pub(super) fn tick_direct_external(app: &mut App, now: u32) {
    if !crate::route::is_direct_external(&app.player.session) {
        return;
    }
    if let Some(tracks) = crate::player::take_discovered_tracks() {
        if let Some(ord) = tracks.active_audio_ordinal {
            if let Some(st) = tracks.audio.get(ord) {
                crate::route::seed_direct_audio(
                    &mut app.player.session,
                    crate::route::CarriedAudio::from_stream(st, ord as i32),
                );
            }
        }
        let item = crate::metadata::PlayingItem {
            sid: crate::online::POSTER_SERVER_ID,
            rk: crate::route::cur_rk(&app.player.session),
            part: String::new(),
            audio: tracks.audio,
            subs: tracks.subs,
            video_fps: 0.0,
            width: 0,
            height: 0,
            bitrate: 0,
            dovi: Default::default(),
            markers: Vec::new(),
            chapters: Vec::new(),
            blur: None,
        };
        app.bridge.metadata_mut().run(
            crate::stores::metadata::MetadataCmd::InstallPlaying(Some(item)),
        );
        nj_machine::idle::invalidate();
    }
    // Periodic 15 s Continue Watching checkpoint during active online playback.
    static LAST_ONLINE_PROG_MS: std::sync::atomic::AtomicU32 =
        std::sync::atomic::AtomicU32::new(0);
    let last = LAST_ONLINE_PROG_MS.load(std::sync::atomic::Ordering::Relaxed);
    if !paused() && now.wrapping_sub(last) >= 15_000 {
        LAST_ONLINE_PROG_MS.store(now, std::sync::atomic::Ordering::Relaxed);
        let pos = playpos();
        let dur_ns = dur();
        if pos > 0 && dur_ns > 0 {
            crate::route::save_online_progress(&app.player.session, pos, dur_ns, false);
        }
    }
}
