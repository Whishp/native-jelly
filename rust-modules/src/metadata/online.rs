//! Videolibarr online metadata adapter: builds native `Detail`, `Season`, and `Episode`
//! records from `crate::online` responses. Kept out of `metadata.rs` for minimal upstream diff
//! and clean portability to Plex (`plyn`).

use super::*;

/// Extra Videolibarr metadata carried by an online `Detail` (`sid == online::POSTER_SERVER_ID`).
/// Kept off the wire when `None` so recorded Plex/Jellyfin `Detail` fixtures round-trip unchanged.
#[derive(Clone, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct OnlineDetailMeta {
    pub(crate) tmdb_id: i64,
    pub(crate) is_series: bool,
    pub(crate) title_orig: String,
    pub(crate) in_watchlist: bool,
    #[serde(default, alias = "jellyfin_item_id")]
    pub(crate) library_item_id: Option<String>,
    pub(crate) status: String,
}

impl Detail {
    pub(crate) fn is_online(&self) -> bool {
        self.online.is_some() || crate::online::is_online_server(self.sid)
    }

    pub(crate) fn online_card(&self) -> Option<crate::online::OnlineCard> {
        let meta = self.online.as_ref()?;
        let kind = if meta.is_series || self.is_show || self.kind == "episode" {
            crate::online::OnlineKind::Series
        } else {
            crate::online::OnlineKind::Movie
        };
        let display_ru = if self.kind == "episode" && !self.show_title.is_empty() {
            self.show_title.clone()
        } else {
            self.title.clone()
        };
        Some(crate::online::OnlineCard {
            tmdb_id: meta.tmdb_id,
            kind,
            title: if meta.title_orig.is_empty() {
                display_ru.clone()
            } else {
                meta.title_orig.clone()
            },
            title_ru: display_ru,
            year: (self.year > 0).then_some(self.year as i32),
            poster: self.thumb.clone(),
            backdrop: self.art.clone(),
            rating: self
                .ratings
                .iter()
                .find(|r| matches!(r.art, RatingArt::Tmdb | RatingArt::Imdb))
                .map(|r| r.value as f32)
                .unwrap_or(0.0),
            overview: self.summary.clone(),
            in_library: meta.library_item_id.is_some(),
        })
    }
}

static ONLINE_SEASONS_CACHE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<i64, Vec<crate::online::OnlineSeason>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn online_episode_to_meta(
    tmdb_id: i64,
    season_num: i32,
    e: &crate::online::OnlineEpisode,
    progress: Option<&crate::online::OnlineProgressEntry>,
) -> Episode {
    let ep_resume_ms = progress
        .filter(|p| p.season == Some(season_num) && p.episode == Some(e.episode) && p.is_in_progress())
        .map(|p| p.position_ms)
        .unwrap_or(0);
    Episode {
        rk: format!("ep:{tmdb_id}:{season_num}:{}", e.episode),
        index: i64::from(e.episode),
        season: i64::from(season_num),
        title: if e.title.is_empty() {
            format!("Эпизод {}", e.episode)
        } else {
            e.title.clone()
        },
        summary: e.overview.clone(),
        aired: e.air_date.clone(),
        dur_ms: e.runtime.map(|m| i64::from(m) * 60_000).unwrap_or(0),
        thumb: e.still.clone(),
        resume_ms: ep_resume_ms,
        watched: e.have,
        part: "online".to_owned(),
        rating: String::new(),
        vcodec: String::new(),
        acodec: String::new(),
    }
}

pub(super) fn fetch_online_episodes(season_rk: &str) -> Option<Vec<Episode>> {
    // Format: "season:<tmdb_id>:<season_num>"
    let rest = season_rk.strip_prefix("season:")?;
    let (id_str, sn_str) = rest.split_once(':')?;
    let tmdb_id = id_str.parse::<i64>().ok()?;
    let season_num = sn_str.parse::<i32>().ok()?;
    let cached = ONLINE_SEASONS_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&tmdb_id)
        .cloned();
    let all = match cached {
        Some(v) => v,
        None => {
            let v = crate::online::seasons(tmdb_id).ok()?;
            ONLINE_SEASONS_CACHE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(tmdb_id, v.clone());
            v
        }
    };
    let prog = crate::online::progress::get(&crate::online::format_rk(
        crate::online::OnlineKind::Series,
        tmdb_id,
    ));
    let season = all.iter().find(|s| s.season == season_num)?;
    Some(
        season
            .episodes
            .iter()
            .map(|e| online_episode_to_meta(tmdb_id, season_num, e, prog.as_ref()))
            .collect(),
    )
}

fn online_card_to_related(card: &crate::online::OnlineCard, sid: crate::catalog::ServerId) -> Related {
    crate::catalog_fetch::PmsMovie {
        sid,
        rk: crate::online::format_rk(card.kind, card.tmdb_id),
        title: card.display_title().to_owned(),
        year: card.year.unwrap_or(0),
        thumb: card.poster.clone(),
        art: card.backdrop.clone(),
        summary: card.overview.clone(),
        kind: match card.kind {
            crate::online::OnlineKind::Movie => 0,
            crate::online::OnlineKind::Series => 1,
        },
        unwatched: true,
        ..Default::default()
    }
}

fn fetch_online_episode_detail(
    sid: crate::catalog::ServerId,
    rk: &str,
) -> Option<Detail> {
    // Format: "ep:<tmdb_id>:<season>:<episode>"
    let rest = rk.strip_prefix("ep:")?;
    let mut it = rest.split(':');
    let tmdb_id = it.next()?.parse::<i64>().ok()?;
    let season_num = it.next()?.parse::<i32>().ok()?;
    let ep_num = it.next()?.parse::<i32>().ok()?;
    let (det_res, seasons_opt) = std::thread::scope(|s| {
        let cached = ONLINE_SEASONS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&tmdb_id)
            .cloned();
        let sh = nj_base::task::beside(s, "online-ep-seasons", move || {
            cached.or_else(|| {
                let v = crate::online::seasons(tmdb_id).ok()?;
                ONLINE_SEASONS_CACHE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(tmdb_id, v.clone());
                Some(v)
            })
        });
        (crate::online::details(crate::online::OnlineKind::Series, tmdb_id), sh.finish())
    });
    let det = det_res.ok()?;
    let ep = seasons_opt
        .as_ref()?
        .iter()
        .find(|s| s.season == season_num)
        .and_then(|s| s.episodes.iter().find(|e| e.episode == ep_num))?;
    let show_rk = crate::online::format_rk(crate::online::OnlineKind::Series, tmdb_id);
    let show_title = det.card.display_title().to_owned();
    let prog = crate::online::progress::get(&show_rk);
    let resume_ms = prog
        .as_ref()
        .filter(|p| p.season == Some(season_num) && p.episode == Some(ep_num) && p.is_in_progress())
        .map(|p| p.position_ms)
        .unwrap_or(0);
    let ep_title = if ep.title.is_empty() {
        format!("Эпизод {ep_num}")
    } else {
        ep.title.clone()
    };
    let dur_ms = ep.runtime.map(|m| i64::from(m) * 60_000).unwrap_or(0);
    let cast: Vec<Cast> = det
        .cast
        .iter()
        .map(|c| Cast {
            tag: c.name.clone(),
            role: c.character.clone(),
            thumb: c.profile.clone(),
            id: 0,
            tag_key: String::new(),
        })
        .collect();
    Some(Detail {
        sid,
        rk: rk.to_owned(),
        guid: format!("tmdb://episode:{tmdb_id}:{season_num}:{ep_num}"),
        is_show: false,
        kind: "episode".to_owned(),
        title: ep_title,
        show_title,
        show_rk,
        season: i64::from(season_num),
        index: i64::from(ep_num),
        year: i64::from(det.card.year.unwrap_or(0)),
        aired: ep.air_date.clone(),
        summary: ep.overview.clone(),
        dur_ms,
        resume_ms,
        watched: ep.have,
        part: "online".to_owned(),
        thumb: ep.still.clone(),
        art: if !ep.still.is_empty() {
            ep.still.clone()
        } else {
            det.card.backdrop.clone()
        },
        genres: det.genres,
        cast,
        online: Some(OnlineDetailMeta {
            tmdb_id,
            is_series: true,
            title_orig: det.card.title.clone(),
            in_watchlist: det.in_watchlist,
            library_item_id: det.library_item_id,
            status: det.status,
        }),
        ..Default::default()
    })
}

pub(super) fn fetch_online_full(
    sid: crate::catalog::ServerId,
    rk: &str,
    season_hint: Option<&OpenSeason>,
) -> Option<Detail> {
    if rk.starts_with("ep:") {
        return fetch_online_episode_detail(sid, rk);
    }
    let (kind, tmdb_id) = crate::online::parse_rk(rk)?;
    let (details_res, seasons_opt) = if kind == crate::online::OnlineKind::Series {
        std::thread::scope(|s| {
            let sh = nj_base::task::beside(s, "online-seasons", || crate::online::seasons(tmdb_id).ok());
            (crate::online::details(kind, tmdb_id), sh.finish())
        })
    } else {
        (crate::online::details(kind, tmdb_id), None)
    };
    let det = details_res.ok()?;
    let prog = crate::online::progress::get(rk);

    let mut ratings = Vec::new();
    if let Some(imdb) = det.imdb_rating.filter(|&r| r > 0.0) {
        ratings.push(Rating {
            art: RatingArt::Imdb,
            value: f64::from(imdb),
            critic: false,
        });
    }
    if let Some(rt) = det.tomato_rating.filter(|&r| r > 0) {
        ratings.push(Rating {
            art: if rt >= 60 {
                RatingArt::TomatoFresh
            } else {
                RatingArt::TomatoRotten
            },
            value: f64::from(rt) / 10.0,
            critic: true,
        });
    }
    if det.vote_average > 0.0 {
        ratings.push(Rating {
            art: RatingArt::Tmdb,
            value: f64::from(det.vote_average),
            critic: false,
        });
    }

    let cast: Vec<Cast> = det
        .cast
        .iter()
        .map(|c| Cast {
            tag: c.name.clone(),
            role: c.character.clone(),
            thumb: c.profile.clone(),
            id: 0,
            tag_key: String::new(),
        })
        .collect();

    let related: Vec<Related> = det
        .recommendations
        .iter()
        .take(RELATED_MAX)
        .map(|c| online_card_to_related(c, sid))
        .collect();

    let mut seasons_meta = Vec::new();
    let mut episodes_meta = Vec::new();
    let mut cur_season = 0usize;
    let mut listed = String::new();
    let mut on_deck: Option<Episode> = None;

    if let Some(all_seasons) = seasons_opt {
        ONLINE_SEASONS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(tmdb_id, all_seasons.clone());
        for s in &all_seasons {
            seasons_meta.push(Season {
                rk: format!("season:{tmdb_id}:{}", s.season),
                index: i64::from(s.season),
                title: s.name.clone(),
                leaf_count: s.episodes.len() as i64,
                viewed_leaf_count: s.episodes.iter().filter(|e| e.have).count() as i64,
            });
        }
        // Choose initial season: explicit hint -> saved progress season -> first season.
        let want_idx = match season_hint {
            Some(OpenSeason::Number(n)) => seasons_meta.iter().position(|s| s.index == *n),
            Some(OpenSeason::Key(k)) => seasons_meta.iter().position(|s| s.rk == *k),
            None => prog
                .as_ref()
                .and_then(|p| p.season)
                .and_then(|sn| seasons_meta.iter().position(|s| s.index == i64::from(sn))),
        }
        .unwrap_or(0);
        if let Some(s) = all_seasons.get(want_idx) {
            cur_season = want_idx;
            listed = format!("season:{tmdb_id}:{}", s.season);
            episodes_meta = s
                .episodes
                .iter()
                .map(|e| online_episode_to_meta(tmdb_id, s.season, e, prog.as_ref()))
                .collect();
        }
        if let Some(ref p) = prog {
            if p.is_in_progress() {
                if let (Some(sn), Some(en)) = (p.season, p.episode) {
                    on_deck = all_seasons
                        .iter()
                        .find(|s| s.season == sn)
                        .and_then(|s| s.episodes.iter().find(|e| e.episode == en))
                        .map(|e| online_episode_to_meta(tmdb_id, sn, e, Some(p)));
                }
            }
        }
    }

    let is_show = kind == crate::online::OnlineKind::Series;
    let dur_ms = det
        .runtime
        .map(|m| i64::from(m) * 60_000)
        .or_else(|| prog.as_ref().map(|p| p.duration_ms).filter(|&d| d > 0))
        .unwrap_or(0);
    let resume_ms = if is_show {
        on_deck.as_ref().map(|e| e.resume_ms).unwrap_or(0)
    } else {
        prog.as_ref()
            .filter(|p| p.is_in_progress())
            .map(|p| p.position_ms)
            .unwrap_or(0)
    };
    let watched = prog.as_ref().is_some_and(|p| p.watched);

    Some(Detail {
        sid,
        rk: rk.to_owned(),
        guid: format!("tmdb://{}:{tmdb_id}", kind.as_str()),
        is_show,
        kind: if is_show { "show" } else { "movie" }.to_owned(),
        title: det.card.display_title().to_owned(),
        year: i64::from(det.card.year.unwrap_or(0)),
        summary: det.card.overview.clone(),
        tagline: det.tagline.clone(),
        dur_ms,
        resume_ms,
        watched,
        part: if is_show { String::new() } else { "online".to_owned() },
        art: det.card.backdrop.clone(),
        thumb: det.card.poster.clone(),
        genres: det.genres,
        cast,
        seasons: seasons_meta,
        episodes: episodes_meta,
        on_deck,
        cur_season,
        related,
        ratings,
        listed,
        online: Some(OnlineDetailMeta {
            tmdb_id,
            is_series: is_show,
            title_orig: det.card.title.clone(),
            in_watchlist: det.in_watchlist,
            library_item_id: det.library_item_id,
            status: det.status,
        }),
        ..Default::default()
    })
}
