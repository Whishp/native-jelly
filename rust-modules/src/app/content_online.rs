//! Videolibarr online playback launch and Home Continue Watching activation helpers.
//! Kept out of `app/content.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::*;

pub(super) fn play_online(
    app: &mut App,
    source: MachineId,
    entry: EntryId,
    ret: ReturnState<u32, PageMemory>,
    title: String,
    ctx: String,
    url: String,
    decl: crate::online::PlaybackDecl,
    meta: crate::online::OnlinePlayMeta,
) {
    let resume_ns = meta.resume_ms.max(0).saturating_mul(1_000_000);
    let mounted = bridge::player(&app.pages).is_some();
    HELD_FEATURE.with(|slot| *slot.borrow_mut() = None);
    if !clear_engine_for_play(&mut app.player.session, &mut app.adapters.player, mounted) {
        return;
    }
    if !crate::route::request_play_direct(
        &mut app.player.session,
        app.bridge.metadata_mut(),
        &title,
        &ctx,
        &url,
        &decl,
        meta,
    ) {
        return;
    }
    let is_surface = app.pages.nav.is_surface(entry);
    if is_surface {
        app.pages.request(source, NavOp::Dismiss(entry));
    }
    start_playback(
        &mut app.player.session,
        &mut app.adapters.player,
        resume_ns,
        super::super::playback::Origin::Here,
        page_play_hud_ms(),
        (!is_surface).then_some(ret),
        &mut app.pages,
        &mut app.bridge,
    );
}

pub(super) fn activate_home_online(
    app: &mut App,
    source: MachineId,
    sid: crate::catalog::ServerId,
    rk: &str,
    resume_ns: Option<i64>,
    ret: ReturnState<u32, PageMemory>,
) {
    if let Some(resume_ns) = resume_ns {
        if let Some(prog) = crate::online::progress::get(rk).filter(|p| !p.stream_url.is_empty()) {
            let resume_ms = if resume_ns > 0 { resume_ns / 1_000_000 } else { prog.position_ms };
            let (title, ctx, url, decl, meta) = prog.into_direct_play(resume_ms);
            let mounted = bridge::player(&app.pages).is_some();
            if clear_engine_for_play(&mut app.player.session, &mut app.adapters.player, mounted)
                && crate::route::request_play_direct(
                    &mut app.player.session,
                    app.bridge.metadata_mut(),
                    &title,
                    &ctx,
                    &url,
                    &decl,
                    meta,
                )
            {
                start_playback(
                    &mut app.player.session,
                    &mut app.adapters.player,
                    resume_ms.max(0).saturating_mul(1_000_000),
                    super::super::playback::Origin::Here,
                    HUD_LINGER_MS,
                    Some(ret),
                    &mut app.pages,
                    &mut app.bridge,
                );
                return;
            }
        } else if let Some(prog) = crate::online::progress::get(rk) {
            // No cached stream_url yet (e.g. synced from another device) — open Releases modal
            // in auto_play mode directly over Home so 1-click Continue picks & plays the best release!
            let resume_ms = if resume_ns > 0 { resume_ns / 1_000_000 } else { prog.position_ms };
            if let MachineId::Instance(instance) = source {
                bridge::open_content_panel(
                    &mut app.pages,
                    instance,
                    Some((sid, rk)),
                    crate::screens::registry::ContentPanel::OnlineReleases {
                        season: prog.season,
                        episode: prog.episode,
                        auto_play: true,
                        resume_ms,
                    },
                );
                return;
            }
        }
    }
    bridge::open_detail(&mut app.pages, &mut app.bridge, sid, rk, None, Some(ret));
}
