//! Background command dispatcher for `OnlineCmd` (Videolibarr API).
//! Kept out of `app/bridge.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use crate::screens::registry::OnlineCmd;

pub(super) fn execute(cmd: OnlineCmd) {
    match cmd {
        OnlineCmd::LoadShelves { source, reply } => {
            nj_base::task::spawn_small("online-shelves", move || {
                let res = crate::online::home_shelves(source);
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::LoadShelfPage { source, key, page, reply } => {
            nj_base::task::spawn_small("online-shelf-page", move || {
                let res = crate::online::shelf_page(source, &key, page);
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::SearchReleases { card, season, episode, reply } => {
            nj_base::task::spawn_small("online-releases", move || {
                let res = crate::online::search_releases(&card, season, episode);
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::FetchVoices { index, release, reply } => {
            nj_base::task::spawn_small("online-voices", move || {
                let res = crate::online::fetch_release_voices(&release);
                let _ = reply.send((index, res));
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::PrepareStream { release, kind, title, season, episode, reply } => {
            nj_base::task::spawn_small("online-prepare", move || {
                let res = crate::online::prepare_stream(&release, kind, &title, season, episode);
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::DownloadRelease { card, release, season, episode, reply } => {
            nj_base::task::spawn_small("online-download", move || {
                let res = crate::online::download_release(&card, &release, season, episode);
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::AddAndGrab { card, season, reply } => {
            nj_base::task::spawn_small("online-grab", move || {
                let res = crate::online::add_to_watchlist(&card).and_then(|id| {
                    let _ = crate::online::grab_watchlist(id, season);
                    Ok(id)
                });
                let _ = reply.send(res);
                nj_machine::idle::invalidate();
            });
        }
        OnlineCmd::SaveAndTest { url, api_key, default_source, reply } => {
            nj_base::task::spawn_small("online-test", move || {
                let cfg = crate::online::OnlineConfig { url, api_key, default_source };
                if let Err(err) = crate::online::save_config(cfg) {
                    let _ = reply.send(Err(err));
                } else {
                    match crate::online::status(None) {
                        Ok(st) => {
                            crate::online::progress::spawn_refresh_from_server();
                            let _ = reply.send(Ok(st));
                        }
                        Err(e) => {
                            let _ = reply.send(Err(e.message().to_owned()));
                        }
                    }
                }
                nj_machine::idle::invalidate();
            });
        }
    }
}
