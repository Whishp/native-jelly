//! Videolibarr online actions & playback glue for `DetailScreen`.
//! Kept out of `screens/detail/mod.rs` for minimal upstream merge diff and clean
//! portability to Plex (`plyn`).

use super::*;
use crate::metadata::Episode;
use crate::screens::registry::OnlineCmd;
use crate::ui::widgets::PosterMark;

impl DetailScreen {
    pub(super) fn online(&self) -> bool {
        crate::online::is_online_server(self.sid)
    }

    pub(super) fn online_in_lib_opt(&self, meta: crate::metadata::MetadataView<'_>) -> Option<bool> {
        if !self.online() {
            return None;
        }
        let in_lib = self.online_in_lib
            || self
                .detail(meta)
                .and_then(|d| d.online.as_ref())
                .is_some_and(|o| o.in_watchlist);
        Some(in_lib)
    }

    pub(super) fn poll_online_grab<H: ContentLike>(&mut self, fx: &mut Effects<'_, H>) {
        if let Some(rx) = &self.online_grab_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.online_grab_rx = None;
                    if res.is_ok() {
                        self.online_in_lib = true;
                    }
                    fx.invalidate(Provenance::Landing(fx.from()));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.online_grab_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn online_hero_flags(d: &Detail) -> (bool, bool, PosterMark, bool, bool, bool, bool) {
        let has_local = d
            .online
            .as_ref()
            .and_then(|o| o.library_item_id.as_deref())
            .is_some_and(|id| !id.is_empty());
        (
            hero::has_restart(hero::hero_resume_ns(d)),
            false,
            hero::hero_mark(d),
            true,  // "Раздачи" pill
            false,
            true,  // "Скачать" / "В библиотеке" pill
            has_local,
        )
    }

    pub(super) fn activate_online_episode_text<H: ContentLike>(
        &self,
        i: usize,
        fx: &mut Effects<'_, H>,
        meta: crate::metadata::MetadataView<'_>,
    ) {
        if let Some(ep) = self.detail(meta).and_then(|d| d.episodes.get(i)) {
            if !ep.rk.is_empty() {
                self.content(
                    fx,
                    ContentReq::Push(ContentArg::Detail {
                        sid: self.sid,
                        rk: ep.rk.clone(),
                    }),
                );
            }
        }
    }

    pub(super) fn activate_online_download<H: ContentLike>(
        &mut self,
        fx: &mut Effects<'_, H>,
        meta: crate::metadata::MetadataView<'_>,
    ) {
        if self.online_grab_rx.is_some() {
            return;
        }
        if let Some(d) = self.detail(meta) {
            if let Some(card) = d.online_card() {
                let season = d
                    .is_show
                    .then(|| {
                        d.seasons
                            .get(d.cur_season)
                            .map(|s| s.index as i32)
                            .filter(|&n| n > 0)
                    })
                    .flatten();
                let (reply, rx) = std::sync::mpsc::channel();
                self.online_grab_rx = Some(rx);
                fx.push(Fx::App(AppFx::Online(OnlineCmd::AddAndGrab {
                    card,
                    season,
                    reply,
                })));
            }
        }
    }

    pub(super) fn activate_online_alt_or_version<H: ContentLike>(
        &self,
        ctl: hero::HeroCtl,
        fx: &mut Effects<'_, H>,
        meta: crate::metadata::MetadataView<'_>,
    ) {
        if ctl == hero::HeroCtl::Alt {
            let local_id = self
                .detail(meta)
                .and_then(|d| d.online.as_ref())
                .and_then(|o| o.library_item_id.clone());
            let local_sid = crate::catalog::server_ids()
                .into_iter()
                .find(|&sid| crate::catalog::client_for(sid).is_some_and(|c| c.jf().is_some()));
            if let (Some(sid), Some(guid)) = (local_sid, local_id) {
                let rk = crate::jf::ids::rating_key(&guid);
                if !rk.is_empty() {
                    self.content(fx, ContentReq::Push(ContentArg::Detail { sid, rk }));
                }
            }
        } else if ctl == hero::HeroCtl::Version {
            let (season, episode) = self
                .detail(meta)
                .map(|d| {
                    if d.kind == "episode" {
                        (
                            (d.season > 0).then_some(d.season as i32),
                            (d.index > 0).then_some(d.index as i32),
                        )
                    } else if d.is_show {
                        (
                            d.seasons
                                .get(d.cur_season)
                                .map(|s| s.index as i32)
                                .filter(|&n| n > 0),
                            None,
                        )
                    } else {
                        (None, None)
                    }
                })
                .unwrap_or((None, None));
            let resume_ms = self
                .detail(meta)
                .map(|d| hero::hero_resume_ns(d) / 1_000_000)
                .unwrap_or(0);
            self.content(
                fx,
                ContentReq::Panel(ContentPanel::OnlineReleases {
                    season,
                    episode,
                    auto_play: false,
                    resume_ms,
                }),
            );
        }
    }

    pub(super) fn activate_online_mark<H: ContentLike>(
        &self,
        ctl: hero::HeroCtl,
        fx: &mut Effects<'_, H>,
        meta: crate::metadata::MetadataView<'_>,
    ) {
        if let Some(d) = self.detail(meta) {
            if let Some(card) = d.online_card() {
                let watched = ctl == hero::HeroCtl::MarkWatched;
                let prev = crate::online::progress::get(&d.rk);
                let entry = crate::online::OnlineProgressEntry {
                    key: d.rk.clone(),
                    kind: card.kind,
                    tmdb_id: card.tmdb_id,
                    title: card.title,
                    title_ru: card.title_ru,
                    year: card.year,
                    poster: card.poster,
                    backdrop: card.backdrop,
                    overview: d.summary.clone(),
                    position_ms: if watched { d.dur_ms } else { 0 },
                    duration_ms: d.dur_ms,
                    watched,
                    updated_at: crate::online::progress::now_unix_secs(),
                    ..prev.unwrap_or_default()
                };
                crate::online::progress::record(entry);
                fx.push(Fx::App(AppFx::Store(
                    StoreId::Metadata,
                    StoreCmd::Metadata(MetadataCmd::SetWatchedLocal {
                        sid: d.sid,
                        rk: d.rk.clone(),
                        on: watched,
                    }),
                )));
            }
        }
    }

    pub(super) fn play_online_hero<H: ContentLike>(
        &self,
        d: &Detail,
        from_start: bool,
        fx: &mut Effects<'_, H>,
    ) -> bool {
        let (season, episode, ep_title, ep_still) = if d.kind == "episode" {
            (
                (d.season > 0).then_some(d.season as i32),
                (d.index > 0).then_some(d.index as i32),
                d.title.clone(),
                d.thumb.clone(),
            )
        } else if d.is_show {
            let ep = hero::hero_episode(d).or_else(|| d.episodes.first());
            match ep {
                Some(e) => (
                    Some(e.season as i32),
                    Some(e.index as i32),
                    e.title.clone(),
                    e.thumb.clone(),
                ),
                None => (
                    d.seasons.get(d.cur_season).map(|s| s.index as i32).or(Some(1)),
                    Some(1),
                    String::new(),
                    String::new(),
                ),
            }
        } else {
            (None, None, String::new(), String::new())
        };
        let prog_key = if d.kind == "episode" && !d.show_rk.is_empty() {
            d.show_rk.clone()
        } else {
            d.rk.clone()
        };
        let resume_ms = if from_start {
            0
        } else {
            hero::hero_resume_ns(d) / 1_000_000
        };
        // Instant resume if we already have a cached TorrServer stream URL for this exact movie/episode!
        if let Some(prog) = crate::online::progress::get(&prog_key) {
            let same_target = (!d.is_show && d.kind != "episode")
                || (prog.season == season && prog.episode == episode);
            if same_target && !prog.stream_url.is_empty() {
                let decl = serde_json::from_str::<serde_json::Value>(&prog.release_json)
                    .ok()
                    .and_then(|v| crate::online::OnlineRelease::from_json(&v))
                    .map(|r| r.playback_decl())
                    .unwrap_or(crate::online::PlaybackDecl {
                        vcodec: "hevc".into(),
                        acodec: "ac3".into(),
                        is_4k: false,
                        dovi_profile: 0,
                        atmos: false,
                    });
                let ctx = match (season, episode) {
                    (Some(s), Some(e)) if !ep_title.is_empty() => format!("S{s:02}E{e:02} \u{b7} {ep_title}"),
                    (Some(s), Some(e)) => format!("S{s:02}E{e:02}"),
                    _ => prog.release_title.clone(),
                };
                let card = d.online_card().unwrap_or_default();
                let meta_play = crate::online::OnlinePlayMeta {
                    key: prog_key,
                    kind: card.kind,
                    tmdb_id: card.tmdb_id,
                    title: card.title,
                    title_ru: card.title_ru,
                    year: card.year,
                    poster: card.poster,
                    backdrop: card.backdrop,
                    overview: if !d.summary.is_empty() { d.summary.clone() } else { prog.overview },
                    season,
                    episode,
                    episode_title: ep_title,
                    still: ep_still,
                    resume_ms,
                    torrent_hash: prog.torrent_hash,
                    file_id: prog.file_id,
                    stream_url: prog.stream_url.clone(),
                    release_title: prog.release_title,
                    release_json: prog.release_json,
                };
                let play_title = if d.kind == "episode" && !d.show_title.is_empty() {
                    d.show_title.clone()
                } else {
                    d.title.clone()
                };
                self.content(
                    fx,
                    ContentReq::PlayOnline {
                        title: play_title,
                        ctx,
                        url: prog.stream_url,
                        decl,
                        meta: meta_play,
                    },
                );
                return true;
            }
        }
        self.content(
            fx,
            ContentReq::Panel(ContentPanel::OnlineReleases {
                season,
                episode,
                auto_play: true,
                resume_ms,
            }),
        );
        true
    }

    pub(super) fn play_online_episode<H: ContentLike>(
        &self,
        ep: &Episode,
        from_start: bool,
        fx: &mut Effects<'_, H>,
    ) -> bool {
        self.content(
            fx,
            ContentReq::Panel(ContentPanel::OnlineReleases {
                season: Some(ep.season as i32),
                episode: Some(ep.index as i32),
                auto_play: false,
                resume_ms: if from_start { 0 } else { ep.resume_ms },
            }),
        );
        true
    }
}
