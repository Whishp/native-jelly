//! Online title detail page (`AppArg::OnlineDetail`): cinema-grade hero matching `screens::detail`
//! (full-bleed TMDB backdrop + atmospheric scrim, title, genres/year/runtime, ratings, full
//! synopsis with tagline, cast column, and native hero action buttons) followed by:
//! - Series season strip & episode filmstrip (with TMDB stills and disk badges)
//! - Multi-file TorrServer picker (when a season pack or multi-file torrent is prepared)
//! - Smart Release Picker: quick filter chips (Все / Живые / 4K / 1080p / DV·HDR), live inspector
//!   card (full title, Videolibarr custom formats, codecs, LG TV compatibility verdict), and
//!   structured scannable release rows with aligned size/seeders/score columns
//! - Cast circular portrait shelf & Similar/Recommendations poster shelf
use std::borrow::Cow;
use std::ffi::CString;
use std::os::raw::c_int;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::online::{
    ApiError, OnlineCard, OnlineCredit, OnlineDetails, OnlineEpisode, OnlineKind, OnlineRelease,
    OnlineSeason, PlaybackDecl, PreparedStream, TvBadgeTone,
};
use crate::screens::registry::{
    AppFx, AppLike, ContentArg, ContentReq, OnlineCmd, OnlineDetailArg,
};
use crate::ui::card_row::{self, CardRow, RowStyle, TileLabel};
use crate::ui::consts::{CARD_H, CARD_W, K_SCROLL, MARGIN_X, MARGIN_Y, SCR_H, SCR_W};
use crate::ui::detail_layout::{self, HERO_TEXT_W, PEOPLE_LEAD, PEOPLE_W, TITLE_BOTTOM, TOP_MARGIN};
use crate::ui::frame::Budget;
use crate::ui::icons::Icon;
use crate::ui::label::HAlign;
use crate::ui::screen::{
    Activate, At, AxisMask, Dir, DrawFrame, EdgeRule, ElemKind, FocusSource, FocusTarget,
    Focusable, GroupKind, GroupSpec, HitSource, Hover, Placed, RenderStrategy, Screen, ScreenEvent,
    Seat, Step, Stop,
};
use crate::ui::text_view::TextView;
use crate::ui::theme::{self, space};
use crate::ui::tile::{TileFacts, TileKind};
use crate::ui::widgets::{
    self, AmbientWash, Art, BadgeStyle, Button, CircleButton, ControlGround, ControlPalette,
    ControlStyle, RatingCell, StatusOverlay, WashArt, WashRamp,
};
use crate::ui::{hero_synopsis, on_axis, Env, Painter, Rect, Spring, View};
use nj_machine::machine::{
    Canon, Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind, Key,
    LogicalState, Machine, Measure,
};
use nj_machine::present::Provenance;

pub(crate) const NAME: &str = "onlinedetail";
pub(crate) const SHAPE: &str =
    "OnlineDetail{tmdb_id:i64,releases:u32,files:u32,busy:bool,sel:u32}";

// ---- Focus groups & element ranges --------------------------------------------------------------

const HERO_GROUP: GroupId = GroupId(0x4F44_0001);
const SEASON_GROUP: GroupId = GroupId(0x4F44_0002);
const EPISODE_GROUP: GroupId = GroupId(0x4F44_0003);
const FILES_GROUP: GroupId = GroupId(0x4F44_0004);
const FILTER_GROUP: GroupId = GroupId(0x4F44_0005);
const RELEASE_GROUP: GroupId = GroupId(0x4F44_0006);
const CAST_GROUP: GroupId = GroupId(0x4F44_0007);
const SIMILAR_GROUP: GroupId = GroupId(0x4F44_0008);

const ELEM_PLAY: u32 = 1;
const ELEM_RELEASES: u32 = 2;
const ELEM_JELLYFIN: u32 = 3;
const ELEM_WATCHLIST: u32 = 4;
const ELEM_REFRESH: u32 = 5;

const ELEM_SEASON_BASE: u32 = 100;
const ELEM_SEASON_END: u32 = 200;
const ELEM_EPISODE_BASE: u32 = 1000;
const ELEM_EPISODE_END: u32 = 2000;
const ELEM_FILE_BASE: u32 = 2000;
const ELEM_FILE_END: u32 = 3000;
const ELEM_FILTER_BASE: u32 = 3000;
const ELEM_FILTER_END: u32 = 3010;
const ELEM_RELEASE_BASE: u32 = 4000;
const ELEM_RELEASE_END: u32 = 4100;
const ELEM_CAST_BASE: u32 = 5000;
const ELEM_CAST_END: u32 = 5100;
const ELEM_SIMILAR_BASE: u32 = 6000;
const ELEM_SIMILAR_END: u32 = 6100;

const MAX_RELEASE_ROWS: usize = 30;
const CONTENT_W: f32 = SCR_W - 2.0 * MARGIN_X;
const HERO_FADE: f32 = 400.0;
const CTRL_H: f32 = StatusOverlay::CTRL_H;
const CTRL_GAP: f32 = widgets::CTRL_GAP;
const HEAD_GAP: f32 = 52.0;

const SEASON_PILL_H: f32 = 52.0;
const SEASON_PILL_GAP: f32 = 14.0;
const FILTER_CHIP_H: f32 = 48.0;
const FILTER_CHIP_GAP: f32 = 12.0;
const INSPECTOR_H: f32 = 146.0;
const RELEASE_ROW_H: f32 = 94.0;
const RELEASE_ROW_GAP: f32 = 12.0;
const FILE_ROW_H: f32 = 72.0;
const FILE_ROW_GAP: f32 = 10.0;

const CAST_SLOT: f32 = 230.0;
const CAST_UNDER_H: f32 = 112.0;
const EP_UNDER_H: f32 = 148.0;

// ---- Release filter -----------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseFilter {
    All,
    Live,
    Uhd4k,
    Fhd1080,
    HdrDv,
}

impl ReleaseFilter {
    fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Live => 1,
            Self::Uhd4k => 2,
            Self::Fhd1080 => 3,
            Self::HdrDv => 4,
        }
    }

    fn from_elem(elem: u32) -> Option<Self> {
        match elem.checked_sub(ELEM_FILTER_BASE)? {
            0 => Some(Self::All),
            1 => Some(Self::Live),
            2 => Some(Self::Uhd4k),
            3 => Some(Self::Fhd1080),
            4 => Some(Self::HdrDv),
            _ => None,
        }
    }

    fn elem(self) -> u32 {
        ELEM_FILTER_BASE + self.index() as u32
    }

    fn matches(self, r: &OnlineRelease) -> bool {
        match self {
            Self::All => true,
            Self::Live => r.is_live(),
            Self::Uhd4k => r.is_4k(),
            Self::Fhd1080 => r.is_1080p(),
            Self::HdrDv => r.has_hdr(),
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::All => "Все",
            Self::Live => "Живые",
            Self::Uhd4k => "4K",
            Self::Fhd1080 => "1080p",
            Self::HdrDv => "DV / HDR",
        }
    }
}

// ---- Helpers ------------------------------------------------------------------------------------

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn fmt_size(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let gb = (bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        let mb = (bytes as f64) / (1024.0 * 1024.0);
        format!("{mb:.0} MB")
    }
}

fn fmt_runtime(mins: i32) -> String {
    if mins <= 0 {
        return String::new();
    }
    let h = mins / 60;
    let m = mins % 60;
    if h > 0 && m > 0 {
        format!("{h} ч {m} мин")
    } else if h > 0 {
        format!("{h} ч")
    } else {
        format!("{m} мин")
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

fn card_facts<'a>(card: &'a OnlineCard, srv: u16) -> TileFacts<'a> {
    TileFacts {
        owner: card as *const OnlineCard as usize,
        src: srv,
        kind: match card.kind {
            OnlineKind::Movie => TileKind::Movie,
            OnlineKind::Series => TileKind::Show,
        },
        title: card.display_title(),
        show_title: "",
        thumb: &card.poster,
        still: &card.backdrop,
        art: &card.backdrop,
        year: card.year.unwrap_or(0),
        ..TileFacts::default()
    }
}

fn hero_alpha(scroll: f32) -> f32 {
    (1.0 - scroll / HERO_FADE).clamp(0.0, 1.0)
}

fn pill_width(label: &str, sz: c_int, has_icon: bool, has_trailing: bool, measure: &dyn Measure) -> f32 {
    let icon_d = (sz as f32 * 1.15).round();
    let icon_gap = 12.0;
    let mut inner = measure.width_str(label, sz, true);
    if has_icon {
        inner += icon_d + icon_gap;
    }
    if has_trailing {
        inner += icon_d + icon_gap;
    }
    (inner + widgets::BTN_PILL_AIR).max(120.0)
}

fn poster_style() -> RowStyle {
    RowStyle {
        w: CARD_W,
        h: CARD_H,
        circular: false,
        ..RowStyle::HOME
    }
}

fn episode_style() -> RowStyle {
    RowStyle {
        focus_scale: theme::EP_CARD_FOCUS_SCALE,
        ..RowStyle::EPISODE
    }
}

// ---- Section layout snapshot --------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct SectionLayout {
    content_top: f32,
    seasons_y: Option<f32>,
    episodes_y: Option<f32>,
    files_y: Option<f32>,
    releases_y: f32,
    filters_y: Option<f32>,
    inspector_y: Option<f32>,
    release_list_y: f32,
    cast_y: Option<f32>,
    similar_y: Option<f32>,
    total_h: f32,
}

// ---- Logical state (keeps SHAPE pin intact) -----------------------------------------------------

struct DetailState {
    tmdb_id: i64,
    sel: u32,
    releases_count: u32,
    files_count: u32,
    busy: bool,
}

impl LogicalState for DetailState {
    fn write(&self, w: &mut Canon) {
        w.u64(self.tmdb_id as u64)
            .u32(self.releases_count)
            .u32(self.files_count)
            .bool(self.busy)
            .u32(self.sel);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "online-detail id={} releases={} files={} busy={} sel={}",
            self.tmdb_id, self.releases_count, self.files_count, self.busy, self.sel
        ));
    }
}

// ---- Screen -------------------------------------------------------------------------------------

pub(crate) struct OnlineDetailScreen {
    entry: EntryId,
    card: OnlineCard,
    details: Option<OnlineDetails>,
    seasons: Vec<OnlineSeason>,
    selected_season: Option<usize>,
    selected_episode: Option<i32>,
    releases: Vec<OnlineRelease>,
    filter: ReleaseFilter,
    /// Indices into `self.releases` matching `self.filter` (capped at `MAX_RELEASE_ROWS`).
    filtered: Vec<usize>,
    /// Index into `self.releases` of the release highlighted / chosen for quick Play.
    inspected_release: Option<usize>,
    prepared: Option<(PreparedStream, PlaybackDecl)>,
    details_rx: Option<Receiver<Result<OnlineDetails, ApiError>>>,
    seasons_rx: Option<Receiver<Result<Vec<OnlineSeason>, ApiError>>>,
    releases_rx: Option<Receiver<Result<Vec<OnlineRelease>, ApiError>>>,
    prepare_rx: Option<(PlaybackDecl, Receiver<Result<PreparedStream, ApiError>>)>,
    watchlist_rx: Option<Receiver<Result<i64, ApiError>>>,
    status_line: String,
    watchlist_added: bool,
    scroll: Spring,
    scroll_target: f32,
    episodes_row: CardRow,
    cast_row: CardRow,
    similar_row: CardRow,
    ground: AmbientWash,
    state: DetailState,
}

impl OnlineDetailScreen {
    pub(crate) fn new(entry: EntryId, card: OnlineCard) -> Self {
        let tmdb_id = card.tmdb_id;
        Self {
            entry,
            card,
            details: None,
            seasons: Vec::new(),
            selected_season: None,
            selected_episode: None,
            releases: Vec::new(),
            filter: ReleaseFilter::All,
            filtered: Vec::new(),
            inspected_release: None,
            prepared: None,
            details_rx: None,
            seasons_rx: None,
            releases_rx: None,
            prepare_rx: None,
            watchlist_rx: None,
            status_line: "Поиск раздач на трекерах…".into(),
            watchlist_added: false,
            scroll: Spring::at(0.0),
            scroll_target: 0.0,
            episodes_row: CardRow::new(),
            cast_row: CardRow::new(),
            similar_row: CardRow::new(),
            ground: AmbientWash::flat(theme::SURFACE_APP),
            state: DetailState {
                tmdb_id,
                sel: ELEM_PLAY,
                releases_count: 0,
                files_count: 0,
                busy: true,
            },
        }
    }

    fn key(&self, elem: u32) -> FocusKey<u32> {
        FocusKey {
            entry: self.entry,
            elem,
        }
    }

    fn jellyfin_server(&self) -> Option<crate::catalog::ServerId> {
        crate::catalog::client_opt()
            .filter(|c| c.jf().is_some())
            .map(|c| c.id())
    }

    fn has_jellyfin_local(&self) -> bool {
        self.details
            .as_ref()
            .and_then(|d| d.jellyfin_item_id.as_ref())
            .is_some()
            && self.jellyfin_server().is_some()
    }

    fn in_watchlist(&self) -> bool {
        self.watchlist_added || self.details.as_ref().is_some_and(|d| d.in_watchlist)
    }

    fn active_season_num(&self) -> Option<i32> {
        self.selected_season
            .and_then(|idx| self.seasons.get(idx))
            .map(|s| s.season)
    }

    fn active_episodes(&self) -> &[OnlineEpisode] {
        self.selected_season
            .and_then(|idx| self.seasons.get(idx))
            .map(|s| s.episodes.as_slice())
            .unwrap_or(&[])
    }

    fn active_cast(&self) -> &[OnlineCredit] {
        self.details
            .as_ref()
            .map(|d| d.cast.as_slice())
            .unwrap_or(&[])
    }

    fn active_similar(&self) -> &[OnlineCard] {
        self.details
            .as_ref()
            .map(|d| d.recommendations.as_slice())
            .unwrap_or(&[])
    }

    fn overview_text(&self) -> &str {
        if let Some(ref d) = self.details {
            if !d.card.overview.is_empty() {
                return &d.card.overview;
            }
        }
        &self.card.overview
    }

    fn tagline_text(&self) -> &str {
        self.details
            .as_ref()
            .map(|d| d.tagline.as_str())
            .unwrap_or("")
    }

    fn backdrop_path(&self) -> &str {
        if let Some(ref d) = self.details {
            if !d.card.backdrop.is_empty() {
                return &d.card.backdrop;
            }
        }
        if !self.card.backdrop.is_empty() {
            return &self.card.backdrop;
        }
        if let Some(ref d) = self.details {
            if !d.card.poster.is_empty() {
                return &d.card.poster;
            }
        }
        &self.card.poster
    }

    fn has_ratings(&self) -> bool {
        if let Some(ref d) = self.details {
            d.imdb_rating.is_some() || d.tomato_rating.is_some() || d.vote_average > 0.0
        } else {
            self.card.rating > 0.0
        }
    }

    fn has_people(&self) -> bool {
        !self.active_cast().is_empty()
            || self
                .details
                .as_ref()
                .is_some_and(|d| !d.status.is_empty())
    }

    fn best_release(&self) -> Option<&OnlineRelease> {
        self.inspected_release
            .and_then(|i| self.releases.get(i))
            .or_else(|| self.releases.first())
    }

    fn available_filters(&self) -> Vec<(ReleaseFilter, usize)> {
        if self.releases.is_empty() {
            return Vec::new();
        }
        let all = self.releases.len();
        let live = self.releases.iter().filter(|r| r.is_live()).count();
        let uhd = self.releases.iter().filter(|r| r.is_4k()).count();
        let fhd = self.releases.iter().filter(|r| r.is_1080p()).count();
        let hdr = self.releases.iter().filter(|r| r.has_hdr()).count();

        let mut out = vec![(ReleaseFilter::All, all)];
        if live > 0 && live < all {
            out.push((ReleaseFilter::Live, live));
        }
        if uhd > 0 {
            out.push((ReleaseFilter::Uhd4k, uhd));
        }
        if fhd > 0 {
            out.push((ReleaseFilter::Fhd1080, fhd));
        }
        if hdr > 0 {
            out.push((ReleaseFilter::HdrDv, hdr));
        }
        out
    }

    fn rebuild_filtered(&mut self) {
        let mut list: Vec<usize> = self
            .releases
            .iter()
            .enumerate()
            .filter(|(_, r)| self.filter.matches(r))
            .map(|(i, _)| i)
            .take(MAX_RELEASE_ROWS)
            .collect();
        if list.is_empty() && self.filter != ReleaseFilter::All && !self.releases.is_empty() {
            self.filter = ReleaseFilter::All;
            list = (0..self.releases.len().min(MAX_RELEASE_ROWS)).collect();
        }
        self.filtered = list;
        if self
            .inspected_release
            .is_none_or(|idx| !self.filtered.contains(&idx))
        {
            self.inspected_release = self.filtered.first().copied();
        }
        self.sync_state();
    }

    fn sync_state(&mut self) {
        self.state.releases_count = self.releases.len() as u32;
        self.state.files_count = self
            .prepared
            .as_ref()
            .map_or(0, |(p, _)| p.files.len() as u32);
        self.state.busy =
            self.details_rx.is_some() || self.releases_rx.is_some() || self.prepare_rx.is_some();
    }

    // ---- Layout math ----------------------------------------------------------------------------

    fn hero_chain(&self, measure: &dyn Measure) -> detail_layout::HeroChain {
        let syn_h = if self.overview_text().is_empty() {
            34.0
        } else {
            hero_synopsis(self.overview_text(), self.tagline_text())
                .with_measure(measure)
                .measure_h(HERO_TEXT_W)
        };
        detail_layout::hero_chain(syn_h, self.has_ratings(), measure)
    }

    fn hero_buttons(&self, measure: &dyn Measure) -> Vec<(u32, String, Option<Icon>, Option<Icon>, bool, Rect)> {
        let chain = self.hero_chain(measure);
        let y = chain.btn_y;
        let mut x = MARGIN_X;
        let mut out = Vec::new();

        // 1. Primary Play pill
        let play_label = if self.prepare_rx.is_some() {
            "Подготовка…".to_owned()
        } else if let (Some(s), Some(e)) = (self.active_season_num(), self.selected_episode) {
            format!("Смотреть S{s:02}E{e:02}")
        } else {
            "Смотреть".to_owned()
        };
        let pw = pill_width(&play_label, theme::size::BODY, true, false, measure).max(176.0);
        out.push((
            ELEM_PLAY,
            play_label,
            Some(Icon::Play),
            None,
            false,
            Rect::new(x, y, pw, CTRL_H),
        ));
        x += pw + CTRL_GAP;

        // 2. Releases jump pill
        let rel_label = if self.releases_rx.is_some() {
            "Раздачи…".to_owned()
        } else if !self.releases.is_empty() {
            format!("Раздачи ({})", self.releases.len())
        } else {
            "Раздачи".to_owned()
        };
        let rw = pill_width(&rel_label, theme::size::BODY, false, true, measure);
        out.push((
            ELEM_RELEASES,
            rel_label,
            None,
            Some(Icon::ChevronDown),
            false,
            Rect::new(x, y, rw, CTRL_H),
        ));
        x += rw + CTRL_GAP;

        // 3. Watch from local Jellyfin disk (when available)
        if self.has_jellyfin_local() {
            let lbl = "С диска".to_owned();
            let w = pill_width(&lbl, theme::size::BODY, true, false, measure);
            out.push((
                ELEM_JELLYFIN,
                lbl,
                Some(Icon::Show),
                None,
                false,
                Rect::new(x, y, w, CTRL_H),
            ));
            x += w + CTRL_GAP;
        }

        // 4. Add to Videolibarr watchlist / In library
        let in_wl = self.in_watchlist();
        let wl_label = if in_wl {
            "В библиотеке".to_owned()
        } else {
            "Скачать".to_owned()
        };
        let wl_icon = if in_wl { Some(Icon::Check) } else { None };
        let ww = pill_width(&wl_label, theme::size::BODY, wl_icon.is_some(), false, measure);
        out.push((
            ELEM_WATCHLIST,
            wl_label,
            wl_icon,
            None,
            false,
            Rect::new(x, y, ww, CTRL_H),
        ));
        x += ww + CTRL_GAP;

        // 5. Refresh disc button
        out.push((
            ELEM_REFRESH,
            String::new(),
            Some(Icon::Restart),
            None,
            true,
            Rect::new(x, y, CTRL_H, CTRL_H),
        ));

        out
    }

    fn section_layout(&self, measure: &dyn Measure) -> SectionLayout {
        let chain = self.hero_chain(measure);
        let content_top = (chain.btn_y + CTRL_H + space::XL).max(900.0);
        let mut y = content_top;

        // Series seasons & episodes
        let mut seasons_y = None;
        let mut episodes_y = None;
        if self.card.kind == OnlineKind::Series && !self.seasons.is_empty() {
            seasons_y = Some(y);
            y += HEAD_GAP + SEASON_PILL_H + space::MD;
            if !self.active_episodes().is_empty() {
                episodes_y = Some(y);
                let ep_style = episode_style();
                y += ep_style.h + EP_UNDER_H + space::LG;
            } else {
                y += space::SM;
            }
        }

        // Multi-file TorrServer list (when prepared)
        let mut files_y = None;
        if let Some((ref prep, _)) = self.prepared {
            if !prep.files.is_empty() {
                files_y = Some(y);
                let n = prep.files.len() as f32;
                y += HEAD_GAP + n * (FILE_ROW_H + FILE_ROW_GAP) + space::LG;
            }
        }

        // Releases section (always present: shows status/empty or full Smart Release Picker)
        let releases_y = y;
        y += HEAD_GAP;

        let filters = self.available_filters();
        let filters_y = if filters.len() > 1 {
            let fy = y;
            y += FILTER_CHIP_H + space::MD;
            Some(fy)
        } else {
            None
        };

        let inspector_y = if !self.filtered.is_empty() {
            let iy = y;
            y += INSPECTOR_H + space::MD;
            Some(iy)
        } else {
            None
        };

        let release_list_y = y;
        if !self.filtered.is_empty() {
            let n = self.filtered.len() as f32;
            y += n * (RELEASE_ROW_H + RELEASE_ROW_GAP) + space::LG;
        } else {
            y += 96.0 + space::LG;
        }

        // Cast shelf
        let cast_y = if !self.active_cast().is_empty() {
            let cy = y;
            y += HEAD_GAP + RowStyle::CAST.h + CAST_UNDER_H + space::LG;
            Some(cy)
        } else {
            None
        };

        // Similar / Recommendations shelf
        let similar_y = if !self.active_similar().is_empty() {
            let sy = y;
            y += HEAD_GAP + CARD_H + card_row::UNDER_LABEL_H + space::XL;
            Some(sy)
        } else {
            None
        };

        SectionLayout {
            content_top,
            seasons_y,
            episodes_y,
            files_y,
            releases_y,
            filters_y,
            inspector_y,
            release_list_y,
            cast_y,
            similar_y,
            total_h: y + MARGIN_Y,
        }
    }

    fn season_rects(&self, top: f32, measure: &dyn Measure) -> Vec<(u32, Rect)> {
        let mut x = MARGIN_X;
        let mut out = Vec::new();
        for (i, s) in self.seasons.iter().enumerate() {
            let label = format!("{} ({})", s.name, s.episodes.len());
            let w = (measure.width_str(&label, theme::size::LABEL, true) + 44.0).max(120.0);
            if x + w > SCR_W - MARGIN_X && !out.is_empty() {
                break;
            }
            out.push((ELEM_SEASON_BASE + i as u32, Rect::new(x, top, w, SEASON_PILL_H)));
            x += w + SEASON_PILL_GAP;
        }
        out
    }

    fn filter_rects(&self, top: f32, measure: &dyn Measure) -> Vec<(ReleaseFilter, String, Rect)> {
        let mut x = MARGIN_X;
        let mut out = Vec::new();
        for (flt, count) in self.available_filters() {
            let label = format!("{} ({count})", flt.title());
            let w = (measure.width_str(&label, theme::size::LABEL, true) + 40.0).max(108.0);
            out.push((flt, label, Rect::new(x, top, w, FILTER_CHIP_H)));
            x += w + FILTER_CHIP_GAP;
        }
        out
    }

    fn episode_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        let st = episode_style();
        card_row::tile_rect(
            index,
            MARGIN_X,
            st.w + st.gap,
            self.episodes_row.scroll_x(),
            row_y - scroll_y,
            (st.w, st.h),
        )
    }

    fn cast_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        card_row::tile_rect(
            index,
            MARGIN_X,
            CAST_SLOT,
            self.cast_row.scroll_x(),
            row_y - scroll_y,
            (RowStyle::CAST.w, RowStyle::CAST.h),
        )
    }

    fn similar_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        let st = poster_style();
        card_row::tile_rect(
            index,
            MARGIN_X,
            st.w + st.gap,
            self.similar_row.scroll_x(),
            row_y - scroll_y,
            (st.w, st.h),
        )
    }

    fn scroll_y(&self, at: At) -> f32 {
        if at == At::Drawn {
            self.scroll.pos
        } else {
            self.scroll_target
        }
    }

    fn reveal_elem(&mut self, elem: u32, measure: &dyn Measure) {
        if (ELEM_PLAY..=ELEM_REFRESH).contains(&elem) {
            self.scroll_target = 0.0;
            return;
        }
        let lay = self.section_layout(measure);
        let max_scroll = (lay.total_h - SCR_H).max(0.0);

        let target = if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&elem) {
            lay.seasons_y.map(|y| y - TOP_MARGIN)
        } else if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&elem) {
            lay.episodes_y.map(|y| y - TOP_MARGIN - 20.0)
        } else if (ELEM_FILE_BASE..ELEM_FILE_END).contains(&elem) {
            let idx = (elem - ELEM_FILE_BASE) as usize;
            lay.files_y.map(|y| {
                let row_top = y + HEAD_GAP + idx as f32 * (FILE_ROW_H + FILE_ROW_GAP);
                card_row::reveal(
                    self.scroll_target,
                    row_top + FILE_ROW_H - (SCR_H - MARGIN_Y),
                    row_top - TOP_MARGIN - HEAD_GAP,
                    max_scroll,
                )
            })
        } else if (ELEM_FILTER_BASE..ELEM_FILTER_END).contains(&elem) {
            Some(lay.releases_y - TOP_MARGIN)
        } else if (ELEM_RELEASE_BASE..ELEM_RELEASE_END).contains(&elem) {
            let idx = (elem - ELEM_RELEASE_BASE) as usize;
            if let Some(&rel_idx) = self.filtered.get(idx) {
                self.inspected_release = Some(rel_idx);
            }
            if idx == 0 {
                // Keep heading + filters + live inspector card visible on top row!
                Some(lay.releases_y - TOP_MARGIN)
            } else {
                let row_top = lay.release_list_y + idx as f32 * (RELEASE_ROW_H + RELEASE_ROW_GAP);
                let top_anchor = lay.inspector_y.map_or(TOP_MARGIN, |_| TOP_MARGIN + INSPECTOR_H + space::MD);
                Some(card_row::reveal(
                    self.scroll_target,
                    row_top + RELEASE_ROW_H + space::MD - (SCR_H - MARGIN_Y),
                    row_top - top_anchor,
                    max_scroll,
                ))
            }
        } else if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&elem) {
            lay.cast_y.map(|y| y - TOP_MARGIN)
        } else if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&elem) {
            lay.similar_y.map(|y| y - TOP_MARGIN)
        } else {
            None
        };

        if let Some(t) = target {
            self.scroll_target = t.clamp(0.0, max_scroll);
        }
    }

    // ---- Async commands -------------------------------------------------------------------------

    fn request_initial<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if self.details_rx.is_none() && self.details.is_none() {
            let (reply, rx) = mpsc::channel();
            self.details_rx = Some(rx);
            fx.push(Fx::App(AppFx::Online(OnlineCmd::LoadDetails {
                kind: self.card.kind,
                tmdb_id: self.card.tmdb_id,
                reply,
            })));
        }
        if self.card.kind == OnlineKind::Series
            && self.seasons_rx.is_none()
            && self.seasons.is_empty()
        {
            let (reply, rx) = mpsc::channel();
            self.seasons_rx = Some(rx);
            fx.push(Fx::App(AppFx::Online(OnlineCmd::LoadSeasons {
                tmdb_id: self.card.tmdb_id,
                reply,
            })));
        }
        if self.releases_rx.is_none() && self.releases.is_empty() {
            self.request_releases(fx);
        }
    }

    fn request_releases<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        let (reply, rx) = mpsc::channel();
        self.releases_rx = Some(rx);
        self.status_line = "Поиск раздач на трекерах…".into();
        let season = self.active_season_num();
        let episode = self.selected_episode;
        fx.push(Fx::App(AppFx::Online(OnlineCmd::SearchReleases {
            card: self.card.clone(),
            season,
            episode,
            reply,
        })));
        self.sync_state();
    }

    fn prepare_release<H: AppLike>(&mut self, rel: OnlineRelease, fx: &mut Effects<'_, H>) {
        if self.prepare_rx.is_some() {
            return;
        }
        let decl = rel.playback_decl();
        let (reply, rx) = mpsc::channel();
        self.prepare_rx = Some((decl, rx));
        self.status_line = format!("Подготовка в TorrServer: {}…", rel.compact_summary());
        fx.push(Fx::App(AppFx::Online(OnlineCmd::PrepareStream {
            release: rel,
            kind: self.card.kind,
            title: self.card.display_title().to_owned(),
            season: self.active_season_num(),
            episode: self.selected_episode,
            reply,
        })));
        self.sync_state();
    }

    fn launch_file<H: AppLike>(
        &self,
        stream_url: String,
        file_name: &str,
        decl: PlaybackDecl,
        fx: &mut Effects<'_, H>,
    ) {
        let title = self.card.display_title().to_owned();
        let ctx = if !file_name.is_empty() {
            format!("Online · {}", truncate_chars(file_name, 56))
        } else {
            "Online".to_owned()
        };
        fx.push(Fx::App(AppFx::Content(ContentReq::PlayOnline {
            title,
            ctx,
            url: stream_url,
            decl,
        })));
    }

    fn activate<H: AppLike>(&mut self, elem: u32, measure: &dyn Measure, fx: &mut Effects<'_, H>) {
        match elem {
            ELEM_PLAY => {
                if let Some(rel) = self.best_release().cloned() {
                    self.prepare_release(rel, fx);
                    fx.invalidate(Provenance::Input);
                } else if self.releases_rx.is_none() {
                    self.request_releases(fx);
                    fx.invalidate(Provenance::Input);
                }
            }
            ELEM_RELEASES => {
                let target = if !self.filtered.is_empty() {
                    ELEM_RELEASE_BASE
                } else if !self.available_filters().is_empty() {
                    ELEM_FILTER_BASE
                } else {
                    return;
                };
                self.reveal_elem(target, measure);
                fx.seat(FocusTarget::Elem(self.key(target)));
                fx.invalidate(Provenance::Input);
            }
            ELEM_JELLYFIN => {
                if let (Some(sid), Some(rk)) = (
                    self.jellyfin_server(),
                    self.details
                        .as_ref()
                        .and_then(|d| d.jellyfin_item_id.clone()),
                ) {
                    fx.push(Fx::App(AppFx::Content(ContentReq::Push(
                        ContentArg::Detail { sid, rk },
                    ))));
                }
            }
            ELEM_WATCHLIST => {
                if self.watchlist_rx.is_some() || self.in_watchlist() {
                    return;
                }
                let (reply, rx) = mpsc::channel();
                self.watchlist_rx = Some(rx);
                self.status_line = "Добавление в библиотеку Videolibarr…".into();
                fx.push(Fx::App(AppFx::Online(OnlineCmd::AddToWatchlist {
                    card: self.card.clone(),
                    reply,
                })));
                self.sync_state();
                fx.invalidate(Provenance::Input);
            }
            ELEM_REFRESH => {
                self.prepared = None;
                self.request_releases(fx);
                fx.invalidate(Provenance::Input);
            }
            e if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) => {
                let idx = (e - ELEM_SEASON_BASE) as usize;
                if idx < self.seasons.len() {
                    self.selected_season = Some(idx);
                    self.selected_episode = None;
                    self.prepared = None;
                    self.episodes_row = CardRow::new();
                    self.request_releases(fx);
                    fx.invalidate(Provenance::Input);
                }
            }
            e if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) => {
                let idx = (e - ELEM_EPISODE_BASE) as usize;
                if let Some(ep) = self.active_episodes().get(idx) {
                    let ep_num = ep.episode;
                    if self.selected_episode == Some(ep_num) {
                        // Second press on already selected episode plays its top release!
                        if let Some(rel) = self.best_release().cloned() {
                            self.prepare_release(rel, fx);
                            fx.invalidate(Provenance::Input);
                            return;
                        }
                    }
                    self.selected_episode = Some(ep_num);
                    self.prepared = None;
                    self.request_releases(fx);
                    fx.invalidate(Provenance::Input);
                }
            }
            e if (ELEM_FILE_BASE..ELEM_FILE_END).contains(&e) => {
                let idx = (e - ELEM_FILE_BASE) as usize;
                if let Some((ref prep, ref decl)) = self.prepared {
                    if let Some(f) = prep.files.get(idx) {
                        self.launch_file(f.stream_url.clone(), &f.name, decl.clone(), fx);
                    }
                }
            }
            e if (ELEM_FILTER_BASE..ELEM_FILTER_END).contains(&e) => {
                if let Some(flt) = ReleaseFilter::from_elem(e) {
                    self.filter = flt;
                    self.rebuild_filtered();
                    fx.invalidate(Provenance::Input);
                }
            }
            e if (ELEM_RELEASE_BASE..ELEM_RELEASE_END).contains(&e) => {
                let pos = (e - ELEM_RELEASE_BASE) as usize;
                if let Some(&rel_idx) = self.filtered.get(pos) {
                    if let Some(rel) = self.releases.get(rel_idx).cloned() {
                        self.inspected_release = Some(rel_idx);
                        self.prepare_release(rel, fx);
                        fx.invalidate(Provenance::Input);
                    }
                }
            }
            e if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) => {
                let idx = (e - ELEM_SIMILAR_BASE) as usize;
                if let Some(card) = self.active_similar().get(idx).cloned() {
                    fx.push(Fx::App(AppFx::Content(ContentReq::OpenOnlineDetail(
                        OnlineDetailArg { card },
                    ))));
                }
            }
            _ => {}
        }
    }

    fn poll<H: AppLike>(&mut self, measure: &dyn Measure, fx: &mut Effects<'_, H>) {
        let mut dirty = false;

        if let Some(rx) = &self.details_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.details_rx = None;
                    if let Ok(det) = res {
                        if !det.card.title.is_empty() {
                            self.card = det.card.clone();
                        }
                        self.watchlist_added |= det.in_watchlist;
                        self.details = Some(det);
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.details_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.seasons_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.seasons_rx = None;
                    if let Ok(seasons) = res {
                        self.seasons = seasons;
                        if !self.seasons.is_empty() && self.selected_season.is_none() {
                            self.selected_season = Some(0);
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.seasons_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.releases_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.releases_rx = None;
                    match res {
                        Ok(list) => {
                            let n = list.len();
                            let live = list.iter().filter(|r| r.is_live()).count();
                            self.releases = list;
                            self.status_line = if n == 0 {
                                "Раздачи не найдены".into()
                            } else if live < n {
                                format!("Найдено раздач: {n} (живых: {live})")
                            } else {
                                format!("Найдено раздач: {n}")
                            };
                            self.rebuild_filtered();
                        }
                        Err(e) => {
                            self.status_line = format!("Ошибка поиска: {}", e.message());
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.releases_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.watchlist_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.watchlist_rx = None;
                    match res {
                        Ok(_) => {
                            self.watchlist_added = true;
                            self.status_line = "Добавлено в библиотеку Videolibarr".into();
                        }
                        Err(e) => {
                            self.status_line = format!("Ошибка добавления: {}", e.message());
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.watchlist_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        let mut launch_now: Option<(String, String, PlaybackDecl)> = None;
        let mut seat_file: Option<usize> = None;
        if let Some((_, rx)) = &self.prepare_rx {
            match rx.try_recv() {
                Ok(res) => {
                    let (decl, _) = self.prepare_rx.take().unwrap();
                    match res {
                        Ok(prep) => {
                            if prep.files.len() == 1 {
                                let f = &prep.files[0];
                                self.status_line = "Запуск плеера…".into();
                                launch_now = Some((f.stream_url.clone(), f.name.clone(), decl));
                            } else if self.selected_episode.is_some()
                                && prep.recommended_file_id.is_some()
                            {
                                // When user specifically picked an episode and TorrServer matched it,
                                // launch immediately!
                                if let Some(f) = prep
                                    .files
                                    .iter()
                                    .find(|f| Some(f.id) == prep.recommended_file_id)
                                {
                                    self.status_line = "Запуск выбранной серии…".into();
                                    launch_now =
                                        Some((f.stream_url.clone(), f.name.clone(), decl));
                                } else {
                                    self.prepared = Some((prep, decl));
                                    seat_file = Some(0);
                                }
                            } else if !prep.files.is_empty() {
                                let rec_idx = prep
                                    .recommended_file_id
                                    .and_then(|id| prep.files.iter().position(|f| f.id == id))
                                    .unwrap_or(0);
                                self.status_line = format!(
                                    "Готово ({} файлов) — выберите файл ниже",
                                    prep.files.len()
                                );
                                self.prepared = Some((prep, decl));
                                seat_file = Some(rec_idx);
                            } else {
                                self.status_line =
                                    "TorrServer не нашёл видеофайлов в этой раздаче".into();
                            }
                        }
                        Err(e) => {
                            self.status_line = format!("Ошибка TorrServer: {}", e.message());
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.prepare_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if dirty {
            self.sync_state();
            if let Some(fi) = seat_file {
                let target = ELEM_FILE_BASE + fi as u32;
                self.reveal_elem(target, measure);
                fx.seat(FocusTarget::Elem(self.key(target)));
            }
            fx.invalidate(Provenance::Landing(fx.from()));
        }
        if let Some((url, name, decl)) = launch_now {
            self.launch_file(url, &name, decl, fx);
        }
    }

    // ---- Drawing --------------------------------------------------------------------------------

    fn draw_backdrop(&self, p: Painter, lay: SectionLayout) {
        let sf = (self.scroll.pos / (lay.content_top - TOP_MARGIN).max(1.0)).clamp(0.0, 1.0);
        let art_alpha = 1.0 - sf;
        let path = self.backdrop_path();
        let srv = crate::online::server_id().raw();
        let (texture, width, height) = if art_alpha > 0.01 && !path.is_empty() {
            widgets::resolve_tex_wh_on(srv, path, 1920, 1080, 0)
        } else {
            (0, 0.0, 0.0)
        };
        let art = WashArt {
            tex: texture,
            rect: Rect::FULL.cover(width, height),
            uv: nj_gfx::gfx::UV_FULL,
            tint: theme::with_a(theme::dim(theme::TINT_WHITE, 1.0 - sf * 0.55), art_alpha),
        };
        let visible = hero_alpha(self.scroll.pos);
        let ramp = (visible > 0.01).then(|| {
            let y0 = widgets::HERO_BASE_SCRIM_Y0;
            let foot = detail_layout::base_scrim_a(SCR_H, visible);
            WashRamp {
                ink: theme::scrim(1.0),
                stops: [(y0, 0.0), (SCR_H, foot), (SCR_H, foot)],
            }
        });
        let ramp_in_ground = self.ground.draw_ground(p, Rect::FULL, Some(art), ramp);
        if let Some(ramp) = ramp.filter(|_| !ramp_in_ground) {
            let y0 = ramp.stops[0].0;
            p.rect(
                Rect::new(0.0, y0, SCR_W, SCR_H - y0),
                0.0,
                theme::scrim(0.0),
                theme::scrim(ramp.stops[1].1),
                0.0,
            );
        }
        if visible > 0.01 {
            widgets::hero_scrim(p, visible, self.has_people());
        }
    }

    fn draw_pinned_header(&self, p: Painter, lay: SectionLayout) {
        let a = ((self.scroll.pos - HERO_FADE * 0.65)
            / (lay.content_top - TOP_MARGIN - HERO_FADE * 0.65).max(120.0))
            .clamp(0.0, 1.0);
        if a <= 0.01 {
            return;
        }
        let hp = p.alpha(a);
        let solid_h = TOP_MARGIN - 28.0;
        hp.rect(
            Rect::new(0.0, 0.0, SCR_W, solid_h),
            0.0,
            theme::SURFACE_APP,
            theme::SURFACE_APP,
            0.0,
        );
        hp.rect(
            Rect::new(0.0, solid_h, SCR_W, 28.0),
            0.0,
            theme::SURFACE_APP,
            theme::with_a(theme::SURFACE_APP, 0.0),
            0.0,
        );
        let mut header = self.card.display_title().to_owned();
        if let Some(s) = self.active_season_num() {
            if let Some(e) = self.selected_episode {
                header.push_str(&format!(" · S{s:02}E{e:02}"));
            } else {
                header.push_str(&format!(" · Сезон {s}"));
            }
        }
        let title_c = cstr(&truncate_chars(&header, 64));
        hp.text(
            title_c.as_ptr(),
            MARGIN_X,
            MARGIN_Y + 8.0,
            theme::size::TITLE,
            theme::TEXT_PRIMARY,
            0,
            1,
        );
    }

    fn draw_hero<H: AppLike>(&self, p: Painter, f: &mut DrawFrame<'_, '_, H>) {
        let visible = hero_alpha(self.scroll.pos);
        if visible <= 0.01 {
            return;
        }
        let hp = p.alpha(visible).translate(0.0, -self.scroll.pos);
        let measure = f.measure;
        let chain = self.hero_chain(measure);

        // 1. Hero display title (1-2 lines, anchored cleanly above TITLE_BOTTOM)
        let title_view = TextView::new(self.card.display_title(), theme::size::HERO, theme::TEXT_PRIMARY)
            .bold()
            .with_measure(measure)
            .leading(82.0)
            .max_lines(2);
        let title_h = title_view.measure_h(HERO_TEXT_W).max(76.0);
        title_view.draw(
            hp,
            Rect::new(MARGIN_X, (TITLE_BOTTOM - title_h).max(MARGIN_Y + 12.0), HERO_TEXT_W, 0.0),
        );

        // 2. Identity line: Kind · Genres · Year · Runtime + Quality Badges from best release
        let mut meta_parts: Vec<String> = Vec::new();
        meta_parts.push(match self.card.kind {
            OnlineKind::Movie => "Фильм".to_owned(),
            OnlineKind::Series => "Сериал".to_owned(),
        });
        if let Some(ref d) = self.details {
            for g in d.genres.iter().take(2) {
                meta_parts.push(g.clone());
            }
        }
        if let Some(y) = self.card.year {
            meta_parts.push(y.to_string());
        }
        if let Some(rt) = self.details.as_ref().and_then(|d| d.runtime) {
            let s = fmt_runtime(rt);
            if !s.is_empty() {
                meta_parts.push(s);
            }
        }
        if self.card.kind == OnlineKind::Series && !self.seasons.is_empty() {
            meta_parts.push(format!("Сезонов: {}", self.seasons.len()));
        }
        let refs: Vec<&str> = meta_parts.iter().map(String::as_str).collect();
        let mut x = MARGIN_X
            + widgets::dotted_run(
                hp,
                &refs,
                MARGIN_X,
                chain.meta_y,
                theme::size::BODY,
                theme::TEXT_SECONDARY,
                space::SM,
            );
        if x > MARGIN_X {
            x += space::SM;
        }
        let cy = chain.meta_y + widgets::BADGE_H * 0.5;
        if let Some(best) = self.best_release() {
            if let Some(q) = best.quality_badge() {
                x += widgets::badge(hp, x, cy, q, None, BadgeStyle::Filled, measure) + space::XS;
            }
            let hdr = best.hdr_badge();
            if !hdr.is_empty() {
                x += widgets::keyline_chip(hp, x, cy, &hdr, theme::TEXT_SECONDARY, measure) + space::XS;
            }
            if let Some(src) = best.source_badge() {
                x += widgets::keyline_chip(hp, x, cy, src, theme::TEXT_SECONDARY, measure) + space::XS;
            }
        }
        if self.has_jellyfin_local() {
            let _ = widgets::keyline_chip(hp, x, cy, "На диске", theme::DIAG_LINK_SUSTAINS, measure);
        }

        // 3. Ratings row (IMDb, Rotten Tomatoes, TMDB)
        if self.has_ratings() {
            let rcy = chain.ratings_y + widgets::RATING_MARK_D * 0.5;
            let mut rx = MARGIN_X;
            if let Some(imdb) = self.details.as_ref().and_then(|d| d.imdb_rating) {
                let val = format!("{imdb:.1}");
                let cells = [RatingCell {
                    mark: &[],
                    value: &val,
                    suffix: "/10",
                }];
                rx += widgets::rating_group(hp, rx, rcy, "IMDb", &cells, measure) + 32.0;
            }
            if let Some(rt) = self.details.as_ref().and_then(|d| d.tomato_rating) {
                let val = format!("{rt}%");
                let mark: &[(Icon, [f32; 4])] = if rt >= 75 {
                    &[(Icon::Tomato, theme::RATING_CERTIFIED), (Icon::TomatoCalyx, theme::RATING_LEAF)]
                } else if rt >= 60 {
                    &[(Icon::Tomato, theme::RATING_FRESH), (Icon::TomatoCalyx, theme::RATING_LEAF)]
                } else {
                    &[(Icon::TomatoHollow, theme::RATING_MUTED), (Icon::TomatoCalyx, theme::RATING_MUTED)]
                };
                let cells = [RatingCell {
                    mark,
                    value: &val,
                    suffix: "",
                }];
                rx += widgets::rating_group(hp, rx, rcy, "Rotten Tomatoes", &cells, measure) + 32.0;
            }
            let tmdb_score = self
                .details
                .as_ref()
                .map(|d| d.vote_average)
                .unwrap_or(self.card.rating);
            if tmdb_score > 0.0 {
                let val = format!("{tmdb_score:.1}");
                let cells = [RatingCell {
                    mark: &[],
                    value: &val,
                    suffix: "/10",
                }];
                let _ = widgets::rating_group(hp, rx, rcy, "TMDB", &cells, measure);
            }
        }

        // 4. Full Synopsis with Tagline lead (exact same widget as DetailScreen!)
        let overview = self.overview_text();
        if !overview.is_empty() {
            hero_synopsis(overview, self.tagline_text())
                .with_measure(measure)
                .draw(hp, Rect::new(MARGIN_X, chain.syn_y, HERO_TEXT_W, 0.0));
        }

        // 5. Facts line: active / best release summary or live status
        let facts_line = if self.prepare_rx.is_some() || self.releases_rx.is_some() {
            self.status_line.clone()
        } else if let Some(best) = self.best_release() {
            let prefix = if self.inspected_release.is_some_and(|i| i != 0) {
                "Выбрана раздача"
            } else {
                "Лучшая по скорингу"
            };
            format!("{prefix}: {}", best.compact_summary())
        } else {
            self.status_line.clone()
        };
        let facts_col = if self.prepare_rx.is_some() {
            theme::CAUTION
        } else {
            detail_layout::FACTS_INK
        };
        let fc = cstr(&truncate_chars(&facts_line, 98));
        hp.text(
            fc.as_ptr(),
            MARGIN_X,
            chain.facts_y,
            theme::size::CAPTION,
            facts_col,
            0,
            0,
        );

        // 6. Right-hand People column (anchored above button row, matching DetailScreen)
        let cast = self.active_cast();
        if !cast.is_empty() {
            let names: Vec<&str> = cast.iter().take(4).map(|c| c.name.as_str()).collect();
            let joined = names.join(", ");
            let px = SCR_W - MARGIN_X - PEOPLE_W;
            let py = detail_layout::people_top(chain.btn_y, 2);
            let lbl = cstr("В ролях");
            hp.text(lbl.as_ptr(), px, py, theme::size::CAPTION, theme::TEXT_TERTIARY, 0, 0);
            TextView::new(&joined, theme::size::CAPTION, detail_layout::PEOPLE_INK)
                .with_measure(measure)
                .leading(PEOPLE_LEAD)
                .max_lines(2)
                .draw(hp, Rect::new(px, py + PEOPLE_LEAD, PEOPLE_W, 0.0));
        }

        // 7. Hero action buttons
        let focused_elem = f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let btns = self.hero_buttons(measure);
        for (elem, label, icon, trailing, is_disc, rect) in btns {
            let is_focused = focused_elem == Some(elem);
            let scale = if is_focused {
                let press = if f.press.scale > 0.0 { f.press.scale } else { 1.0 };
                widgets::CTRL_FOCUS_SCALE * press
            } else {
                1.0
            };
            if is_disc {
                let mut cb = CircleButton::new(c"".as_ptr())
                    .frame(rect)
                    .focused(is_focused)
                    .style(ControlStyle::Accent)
                    .ground(ControlGround::Keyed)
                    .palette(ControlPalette::default())
                    .scale(scale);
                if let Some(ic) = icon {
                    cb = cb.icon(ic);
                }
                cb.draw(&Env::inert(), hp);
            } else {
                let lc = cstr(&label);
                let mut b = Button::new(lc.as_ptr(), theme::size::BODY, rect)
                    .focused(is_focused)
                    .style(ControlStyle::Accent)
                    .ground(ControlGround::Keyed)
                    .palette(ControlPalette::default())
                    .scale(scale);
                if let Some(ic) = icon {
                    b = b.icon(ic);
                }
                if let Some(tr) = trailing {
                    b = b.trailing_icon(tr);
                }
                b.draw(&Env::inert(), hp);
            }
            if f.records_stops() {
                let screen_rect = Rect::new(rect.x, rect.y - self.scroll.pos, rect.w, rect.h);
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect: screen_rect,
                        rest_rect: screen_rect,
                        clip: Rect::FULL,
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    fn draw_seasons_and_episodes<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(seasons_y) = lay.seasons_y else {
            return;
        };
        let focused_elem = f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let sy = seasons_y - self.scroll.pos;
        if on_axis(sy, HEAD_GAP + SEASON_PILL_H, SCR_H, 60.0) {
            let heading = if let (Some(s), Some(e)) = (self.active_season_num(), self.selected_episode) {
                format!("Сезоны и серии · выбрано S{s:02}E{e:02}")
            } else if let Some(s) = self.active_season_num() {
                format!("Сезоны и серии · Сезон {s}")
            } else {
                "Сезоны и серии".to_owned()
            };
            let hc = cstr(&heading);
            p.text(hc.as_ptr(), MARGIN_X, sy, theme::size::HEADLINE, theme::TEXT_HEADING, 0, 1);

            let pills = self.season_rects(sy + HEAD_GAP, f.measure);
            for (i, (elem, rect)) in pills.into_iter().enumerate() {
                let is_focused = focused_elem == Some(elem);
                let is_active = self.selected_season == Some(i);
                let s = &self.seasons[i];
                let label = format!("{} ({})", s.name, s.episodes.len());
                self.draw_chip(p, rect, &label, is_active, is_focused, f.measure);
                if f.records_stops() {
                    f.stop(
                        p,
                        Stop {
                            key: self.key(elem),
                            rect,
                            rest_rect: rect,
                            clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                            hover: Hover::Focus,
                            activate: Activate::Press,
                        },
                    );
                }
            }
        }

        let Some(ep_y) = lay.episodes_y else {
            return;
        };
        let eps = self.active_episodes();
        let row_y = ep_y - self.scroll.pos;
        let st = episode_style();
        if !on_axis(row_y, st.h + EP_UNDER_H, SCR_H, 80.0) {
            return;
        }
        let srv = crate::online::server_id().raw();
        let focused_ep = focused_elem
            .and_then(|e| e.checked_sub(ELEM_EPISODE_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < eps.len());

        for (i, ep) in eps.iter().enumerate() {
            let elem = ELEM_EPISODE_BASE + i as u32;
            let rest = self.episode_rect(i, ep_y, self.scroll.pos);
            let is_focused = focused_ep == Some(i);
            let is_selected = self.selected_episode == Some(ep.episode);
            let scale = self.episodes_row.scale(i);
            let rect = rest.scaled(scale);
            if on_axis(rect.x, rect.w, SCR_W, 40.0) {
                let still_key = if !ep.still.is_empty() {
                    ep.still.as_str()
                } else {
                    self.backdrop_path()
                };
                let art = Art::Thumb {
                    sid: srv,
                    key: still_key,
                    res: (640, 360),
                };
                card_row::draw_tile(p, art, rect, scale, &st, None);
                if is_focused {
                    p.rring(rect, 12.0, 3.0, theme::ACCENT);
                } else if is_selected {
                    p.rring(rect, 12.0, 2.5, theme::PASS_GOLD);
                }

                // Badge overlay on top-left of episode still
                let ep_tag = format!("E{:02}", ep.episode);
                let tag_col = if is_selected {
                    theme::PASS_GOLD
                } else {
                    theme::SURFACE_PANEL
                };
                let tag_ink = if is_selected {
                    theme::PASS_GOLD_INK
                } else {
                    theme::TEXT_PRIMARY
                };
                let tw = f.measure.width_str(&ep_tag, theme::size::CAPTION, true) + 20.0;
                let cap_c = f.measure.cap_h(theme::size::CAPTION);
                let tag_rect = Rect::new(rect.x + 12.0, rect.y + 12.0, tw, 30.0);
                p.rrect(tag_rect, 8.0, 8.0, tag_col);
                let tc = cstr(&ep_tag);
                p.text(
                    tc.as_ptr(),
                    tag_rect.cx(),
                    tag_rect.y + (tag_rect.h - cap_c) * 0.5 - 2.0,
                    theme::size::CAPTION,
                    tag_ink,
                    1,
                    1,
                );

                if ep.have {
                    let dw = f.measure.width_str("На диске", theme::size::MICRO, true) + 18.0;
                    let cap_m = f.measure.cap_h(theme::size::MICRO);
                    let drect = Rect::new(rect.x + rect.w - dw - 12.0, rect.y + 12.0, dw, 28.0);
                    p.rrect(
                        drect,
                        8.0,
                        8.0,
                        theme::with_a(theme::DIAG_LINK_SUSTAINS, 0.90),
                    );
                    let dc = cstr("На диске");
                    p.text(
                        dc.as_ptr(),
                        drect.cx(),
                        drect.y + (drect.h - cap_m) * 0.5 - 2.0,
                        theme::size::MICRO,
                        theme::ACCENT_INK,
                        1,
                        1,
                    );
                }

                // Episode title & sub-info below still
                let title_str = if ep.title.is_empty() {
                    format!("Серия {}", ep.episode)
                } else {
                    ep.title.clone()
                };
                let tcol = if is_focused || is_selected {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_SECONDARY
                };
                let t_c = cstr(&truncate_chars(&title_str, 32));
                p.text(
                    t_c.as_ptr(),
                    rest.x,
                    rest.y + rest.h + 14.0,
                    theme::size::LABEL,
                    tcol,
                    0,
                    if is_focused { 1 } else { 0 },
                );
                let mut sub = Vec::new();
                if let Some(rt) = ep.runtime {
                    sub.push(fmt_runtime(rt));
                }
                if !ep.air_date.is_empty() {
                    sub.push(ep.air_date.clone());
                }
                if is_selected {
                    sub.push("выбрана — OK для запуска".to_owned());
                }
                if !sub.is_empty() {
                    let sc = cstr(&truncate_chars(&sub.join(" · "), 42));
                    p.text(
                        sc.as_ptr(),
                        rest.x,
                        rest.y + rest.h + 46.0,
                        theme::size::CAPTION,
                        theme::TEXT_TERTIARY,
                        0,
                        0,
                    );
                }
                if !ep.overview.is_empty() {
                    TextView::new(&ep.overview, theme::size::CAPTION, theme::TEXT_SECONDARY)
                        .with_measure(f.measure)
                        .leading(26.0)
                        .max_lines(2)
                        .draw(p, Rect::new(rest.x, rest.y + rest.h + 74.0, rest.w, 0.0));
                }
            }
            if f.records_stops() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect,
                        rest_rect: rest,
                        clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    fn draw_files<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(files_y) = lay.files_y else {
            return;
        };
        let Some((ref prep, _)) = self.prepared else {
            return;
        };
        let focused_elem = f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let sy = files_y - self.scroll.pos;
        if on_axis(sy, HEAD_GAP, SCR_H, 40.0) {
            let hc = cstr(&format!(
                "Файлы раздачи ({}) — нажмите OK для воспроизведения",
                prep.files.len()
            ));
            p.text(hc.as_ptr(), MARGIN_X, sy, theme::size::HEADLINE, theme::PASS_GOLD, 0, 1);
        }

        for (i, file) in prep.files.iter().enumerate() {
            let elem = ELEM_FILE_BASE + i as u32;
            let ry = sy + HEAD_GAP + i as f32 * (FILE_ROW_H + FILE_ROW_GAP);
            let rect = Rect::new(MARGIN_X, ry, CONTENT_W, FILE_ROW_H);
            if on_axis(ry, FILE_ROW_H, SCR_H, 40.0) {
                let is_focused = focused_elem == Some(elem);
                let is_rec = prep.recommended_file_id == Some(file.id);
                let bg = if is_focused {
                    theme::with_a(theme::ACCENT, 0.16)
                } else {
                    theme::CONTROL_IDLE_FILL
                };
                p.rrect_sheened(rect, 14.0, bg);
                if is_focused {
                    p.rring(rect, 14.0, 2.5, theme::ACCENT);
                } else {
                    p.rring(rect, 14.0, 1.0, theme::GLASS_RIM);
                }

                let mut lx = rect.x + 24.0;
                if let (Some(s), Some(e)) = (file.season, file.episode) {
                    let tag = format!("S{s:02}E{e:02}");
                    lx += widgets::badge(
                        p,
                        lx,
                        rect.cy(),
                        &tag,
                        None,
                        BadgeStyle::Filled,
                        f.measure,
                    ) + space::SM;
                }
                if is_rec {
                    lx += widgets::keyline_chip(
                        p,
                        lx,
                        rect.cy(),
                        "Рекомендуемый",
                        theme::DIAG_LINK_SUSTAINS,
                        f.measure,
                    ) + space::SM;
                }
                let name_c = cstr(&truncate_chars(&file.name, 78));
                p.text(
                    name_c.as_ptr(),
                    lx,
                    rect.y + 22.0,
                    theme::size::BODY,
                    theme::TEXT_PRIMARY,
                    0,
                    if is_focused { 1 } else { 0 },
                );
                let sz = fmt_size(file.size);
                if !sz.is_empty() {
                    let sc = cstr(&sz);
                    p.text(
                        sc.as_ptr(),
                        rect.x + rect.w - 24.0,
                        rect.y + 22.0,
                        theme::size::BODY,
                        theme::TEXT_SECONDARY,
                        2,
                        1,
                    );
                }
            }
            if f.records_stops() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect,
                        rest_rect: rect,
                        clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    fn draw_chip(
        &self,
        p: Painter,
        rect: Rect,
        label: &str,
        active: bool,
        focused: bool,
        measure: &dyn Measure,
    ) {
        let rad = rect.h * 0.5;
        let (fill, ink, rim) = if focused {
            (theme::ACCENT, theme::ACCENT_INK, Some(theme::ACCENT))
        } else if active {
            (theme::with_a(theme::ACCENT, 0.22), theme::TEXT_PRIMARY, Some(theme::GLASS_RIM_LIGHT))
        } else {
            (theme::CONTROL_IDLE_FILL, theme::TEXT_SECONDARY, Some(theme::GLASS_RIM))
        };
        p.rrect(rect, rad, rad, fill);
        if let Some(rc) = rim {
            p.rring(rect, rad, if focused { 2.0 } else { 1.0 }, rc);
        }
        let cap = measure.cap_h(theme::size::LABEL);
        let lc = cstr(label);
        p.text(
            lc.as_ptr(),
            rect.cx(),
            rect.y + (rect.h - cap) * 0.5 - 3.0,
            theme::size::LABEL,
            ink,
            1,
            if active || focused { 1 } else { 0 },
        );
    }

    fn draw_releases<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let focused_elem = f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let sy = lay.releases_y - self.scroll.pos;

        // Heading
        if on_axis(sy, HEAD_GAP, SCR_H, 40.0) {
            let scope = match (self.active_season_num(), self.selected_episode) {
                (Some(s), Some(e)) => format!(" · S{s:02}E{e:02}"),
                (Some(s), None) => format!(" · Сезон {s}"),
                _ => String::new(),
            };
            let title = if self.releases_rx.is_some() {
                format!("Раздачи{scope} (поиск на трекерах…)")
            } else if self.releases.is_empty() {
                format!("Раздачи{scope}")
            } else {
                format!("Выбор раздачи{scope} · {}", self.filtered.len())
            };
            let hc = cstr(&title);
            p.text(hc.as_ptr(), MARGIN_X, sy, theme::size::HEADLINE, theme::TEXT_HEADING, 0, 1);

            let hint = "Сортировка: живые → скоринг Videolibarr → LG TV";
            let htc = cstr(hint);
            p.text(
                htc.as_ptr(),
                SCR_W - MARGIN_X,
                sy + 10.0,
                theme::size::CAPTION,
                theme::TEXT_TERTIARY,
                2,
                0,
            );
        }

        // Quick Filter Chips
        if let Some(fy) = lay.filters_y {
            let fsy = fy - self.scroll.pos;
            if on_axis(fsy, FILTER_CHIP_H, SCR_H, 40.0) {
                let chips = self.filter_rects(fsy, f.measure);
                for (flt, label, rect) in chips {
                    let elem = flt.elem();
                    let is_focused = focused_elem == Some(elem);
                    let is_active = self.filter == flt;
                    self.draw_chip(p, rect, &label, is_active, is_focused, f.measure);
                    if f.records_stops() {
                        f.stop(
                            p,
                            Stop {
                                key: self.key(elem),
                                rect,
                                rest_rect: rect,
                                clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                                hover: Hover::Focus,
                                activate: Activate::Press,
                            },
                        );
                    }
                }
            }
        }

        // Empty / Loading card
        if self.filtered.is_empty() {
            let ey = lay.release_list_y - self.scroll.pos;
            if on_axis(ey, 96.0, SCR_H, 40.0) {
                let rect = Rect::new(MARGIN_X, ey, CONTENT_W, 88.0);
                p.rrect_sheened(rect, 16.0, theme::CONTROL_IDLE_FILL);
                p.rring(rect, 16.0, 1.0, theme::GLASS_RIM);
                let msg = cstr(&self.status_line);
                p.text(
                    msg.as_ptr(),
                    rect.x + 28.0,
                    rect.y + 30.0,
                    theme::size::BODY,
                    theme::TEXT_SECONDARY,
                    0,
                    0,
                );
            }
            return;
        }

        // Live Inspector Card for the focused / active release
        if let Some(iy) = lay.inspector_y {
            let isy = iy - self.scroll.pos;
            if on_axis(isy, INSPECTOR_H, SCR_H, 40.0) {
                if let Some(rel) = self.best_release() {
                    self.draw_inspector_card(p, Rect::new(MARGIN_X, isy, CONTENT_W, INSPECTOR_H), rel, f.measure);
                }
            }
        }

        // Structured Release Rows
        for (pos, &rel_idx) in self.filtered.iter().enumerate() {
            let Some(rel) = self.releases.get(rel_idx) else {
                continue;
            };
            let elem = ELEM_RELEASE_BASE + pos as u32;
            let ry = lay.release_list_y - self.scroll.pos + pos as f32 * (RELEASE_ROW_H + RELEASE_ROW_GAP);
            let rect = Rect::new(MARGIN_X, ry, CONTENT_W, RELEASE_ROW_H);
            if on_axis(ry, RELEASE_ROW_H, SCR_H, 60.0) {
                let is_focused = focused_elem == Some(elem);
                let is_best = rel_idx == 0 && rel.is_live();
                self.draw_release_row(p, rect, rel, rel_idx + 1, is_best, is_focused, f.measure);
            }
            if f.records_stops() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect,
                        rest_rect: rect,
                        clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    fn draw_inspector_card(
        &self,
        p: Painter,
        rect: Rect,
        rel: &OnlineRelease,
        measure: &dyn Measure,
    ) {
        p.rrect_sheened(rect, 18.0, theme::PANEL_TOP);
        p.rring(rect, 18.0, 1.25, theme::GLASS_RIM_LIGHT);

        let pad_x = 26.0;
        let inner_w = rect.w - 2.0 * pad_x;

        // Top 2 lines: Full original release title (never clipped!)
        TextView::new(&rel.title, theme::size::LABEL, theme::TEXT_PRIMARY)
            .bold()
            .with_measure(measure)
            .leading(30.0)
            .max_lines(2)
            .draw(p, Rect::new(rect.x + pad_x, rect.y + 16.0, inner_w, 0.0));

        // Row 3: Scoring & matched Custom Formats
        let mut fmt_parts: Vec<String> = Vec::new();
        if rel.score != 0 {
            fmt_parts.push(format!("Скоринг {:+}", rel.score));
        }
        if !rel.matched_formats.is_empty() {
            let joined: Vec<&str> = rel.matched_formats.iter().take(6).map(String::as_str).collect();
            fmt_parts.push(joined.join(" · "));
        }
        if fmt_parts.is_empty() {
            let cs = rel.codec_summary();
            if !cs.is_empty() {
                fmt_parts.push(cs);
            }
        }
        let fmt_line = truncate_chars(&fmt_parts.join("  —  "), 118);
        let fc = cstr(&fmt_line);
        p.text(
            fc.as_ptr(),
            rect.x + pad_x,
            rect.y + 82.0,
            theme::size::CAPTION,
            theme::PASS_GOLD,
            0,
            0,
        );

        // Row 4: Tech details (left) + LG TV compatibility verdict (right)
        let mut tech: Vec<String> = Vec::new();
        let cs = rel.codec_summary();
        if !cs.is_empty() {
            tech.push(cs);
        }
        let sz = rel.size_label();
        if !sz.is_empty() {
            tech.push(sz);
        }
        tech.push(format!("Сиды: {} / Личи: {}", rel.seeders, rel.leechers));
        if !rel.indexer.is_empty() {
            tech.push(rel.indexer.clone());
        }
        let tech_c = cstr(&tech.join(" · "));
        p.text(
            tech_c.as_ptr(),
            rect.x + pad_x,
            rect.y + 112.0,
            theme::size::CAPTION,
            theme::TEXT_SECONDARY,
            0,
            0,
        );

        let verdict = rel.tv_warning_summary().unwrap_or_else(|| {
            let decl = rel.playback_decl();
            if decl.dovi_profile > 0 {
                format!("LG TV: прямое воспроизведение (Dolby Vision Profile {})", decl.dovi_profile)
            } else {
                "LG TV: прямое воспроизведение (Direct Play)".to_owned()
            }
        });
        let (_, tone) = rel.tv_badge();
        let vcol = match tone {
            TvBadgeTone::Ok => theme::DIAG_LINK_SUSTAINS,
            TvBadgeTone::Warn => theme::CAUTION,
            TvBadgeTone::Danger => theme::DANGER,
        };
        let vc = cstr(&verdict);
        p.text(
            vc.as_ptr(),
            rect.x + rect.w - pad_x,
            rect.y + 112.0,
            theme::size::CAPTION,
            vcol,
            2,
            1,
        );
    }

    fn draw_release_row(
        &self,
        p: Painter,
        rect: Rect,
        rel: &OnlineRelease,
        rank: usize,
        is_best: bool,
        focused: bool,
        measure: &dyn Measure,
    ) {
        let dead = !rel.is_live();
        let rp = if dead && !focused { p.alpha(0.55) } else { p };

        let bg = if focused {
            theme::with_a(theme::ACCENT, 0.16)
        } else if is_best {
            theme::with_a(theme::SURFACE_PANEL, 0.96)
        } else {
            theme::CONTROL_IDLE_FILL
        };
        rp.rrect_sheened(rect, 16.0, bg);
        if focused {
            rp.rring(rect, 16.0, 2.5, theme::ACCENT);
        } else if is_best {
            rp.rring(rect, 16.0, 1.5, theme::with_a(theme::PASS_GOLD, 0.65));
        } else {
            rp.rring(rect, 16.0, 1.0, theme::GLASS_RIM);
        }

        // Left Rank column
        let rank_str = if is_best {
            "★ #1".to_owned()
        } else {
            format!("#{rank}")
        };
        let rank_col = if is_best {
            theme::PASS_GOLD
        } else if focused {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_TERTIARY
        };
        let rc = cstr(&rank_str);
        rp.text(
            rc.as_ptr(),
            rect.x + 22.0,
            rect.y + 32.0,
            theme::size::LABEL,
            rank_col,
            0,
            if is_best || focused { 1 } else { 0 },
        );

        // Top band: Structured quality badges
        let mut bx = rect.x + 110.0;
        let top_cy = rect.y + 30.0;
        if let Some(q) = rel.quality_badge() {
            let is_4k = q == "4K";
            let bw = measure.width_str(q, theme::size::CAPTION, true) + 22.0;
            let cap_q = measure.cap_h(theme::size::CAPTION);
            let br = Rect::new(bx, top_cy - 15.0, bw, 30.0);
            let (bf, bi) = if is_4k {
                (theme::PASS_GOLD, theme::PASS_GOLD_INK)
            } else {
                (theme::with_a(theme::ACCENT, 0.22), theme::TEXT_PRIMARY)
            };
            rp.rrect(br, 8.0, 8.0, bf);
            let qc = cstr(q);
            rp.text(
                qc.as_ptr(),
                br.cx(),
                br.y + (br.h - cap_q) * 0.5 - 2.0,
                theme::size::CAPTION,
                bi,
                1,
                1,
            );
            bx += bw + space::XS;
        }
        if let Some(src) = rel.source_badge() {
            bx += widgets::keyline_chip(rp, bx, top_cy, src, theme::TEXT_PRIMARY, measure) + space::XS;
        }
        let hdr = rel.hdr_badge();
        if !hdr.is_empty() {
            let hdr_col = if hdr.contains("DV") {
                theme::CAUTION
            } else {
                theme::TEXT_READING
            };
            bx += widgets::keyline_chip(rp, bx, top_cy, &hdr, hdr_col, measure) + space::XS;
        }
        let (tv_lbl, tv_tone) = rel.tv_badge();
        let tv_col = match tv_tone {
            TvBadgeTone::Ok => theme::DIAG_LINK_SUSTAINS,
            TvBadgeTone::Warn => theme::CAUTION,
            TvBadgeTone::Danger => theme::DANGER,
        };
        let _ = widgets::keyline_chip(rp, bx, top_cy, tv_lbl, tv_col, measure);

        // Right-aligned metric columns (subpixel-aligned across all rows via align=2!)
        let right_edge = rect.x + rect.w - 24.0;

        // Col 3: Score (far right)
        if rel.score != 0 {
            let sc_str = format!("{:+}", rel.score);
            let sc_col = if rel.score > 0 {
                theme::PASS_GOLD
            } else {
                theme::TEXT_TERTIARY
            };
            let scc = cstr(&sc_str);
            rp.text(
                scc.as_ptr(),
                right_edge,
                rect.y + 18.0,
                theme::size::LABEL,
                sc_col,
                2,
                1,
            );
        }

        // Col 2: Seeders (left of score)
        let seed_str = format!("▲ {}", rel.seeders);
        let seed_col = if rel.seeders >= 10 {
            theme::DIAG_LINK_SUSTAINS
        } else if rel.seeders > 0 {
            theme::CAUTION
        } else {
            theme::DANGER
        };
        let sdc = cstr(&seed_str);
        rp.text(
            sdc.as_ptr(),
            right_edge - 115.0,
            rect.y + 18.0,
            theme::size::LABEL,
            seed_col,
            2,
            1,
        );

        // Col 1: Size (left of seeders)
        let sz = rel.size_label();
        if !sz.is_empty() {
            let szc = cstr(&sz);
            rp.text(
                szc.as_ptr(),
                right_edge - 245.0,
                rect.y + 16.0,
                theme::size::BODY,
                theme::TEXT_PRIMARY,
                2,
                1,
            );
        }

        // Bottom band: Voices / studios (left) + Tracker & Codec (right)
        let voices = truncate_chars(&rel.voices_line(), 74);
        let vc = cstr(&voices);
        rp.text(
            vc.as_ptr(),
            rect.x + 110.0,
            rect.y + 56.0,
            theme::size::LABEL,
            if !rel.ru_groups.is_empty() {
                theme::TEXT_READING
            } else {
                theme::TEXT_SECONDARY
            },
            0,
            0,
        );

        let mut meta_right: Vec<String> = Vec::new();
        let cs = rel.codec_summary();
        if !cs.is_empty() {
            meta_right.push(cs);
        }
        if !rel.indexer.is_empty() {
            meta_right.push(rel.indexer.clone());
        }
        if !meta_right.is_empty() {
            let mr = meta_right.join(" · ");
            let mrc = cstr(&mr);
            rp.text(
                mrc.as_ptr(),
                right_edge,
                rect.y + 58.0,
                theme::size::CAPTION,
                theme::TEXT_TERTIARY,
                2,
                0,
            );
        }
    }

    fn draw_cast<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(cast_y) = lay.cast_y else {
            return;
        };
        let cast = self.active_cast();
        let sy = cast_y - self.scroll.pos;
        if !on_axis(sy, HEAD_GAP + RowStyle::CAST.h + CAST_UNDER_H, SCR_H, 80.0) {
            return;
        }
        let hc = cstr("В ролях");
        p.text(hc.as_ptr(), MARGIN_X, sy, theme::size::HEADLINE, theme::TEXT_HEADING, 0, 1);

        let row_y = sy + HEAD_GAP;
        let focused_idx = f
            .cx
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| k.elem.checked_sub(ELEM_CAST_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < cast.len());
        let srv = crate::online::server_id().raw();

        card_row::strip(
            p,
            &self.cast_row,
            cast.len(),
            focused_idx.map(|i| i as i32).unwrap_or(-1),
            row_y,
            (RowStyle::CAST.w, RowStyle::CAST.h),
            CAST_SLOT,
            &RowStyle::CAST,
            SCR_W,
            |i| Art::Person {
                sid: srv,
                key: cast[i].profile.as_str(),
                res: (300, 300),
            },
            |_| None,
            |_| TileLabel::default(),
            |p, i, x, is_focused| {
                let c = &cast[i];
                let cx_mid = x + RowStyle::CAST.w * 0.5;
                let w = CAST_SLOT - space::SM;
                let left = cx_mid - w * 0.5;
                let top = row_y + RowStyle::CAST.h + space::MD;
                let name = nj_gfx::text::elide_by(&c.name, w, false, |t| {
                    f.measure.width_str(t, theme::size::LABEL, is_focused)
                });
                let nc = cstr(&name);
                p.text(
                    nc.as_ptr(),
                    cx_mid,
                    top,
                    theme::size::LABEL,
                    if is_focused { theme::TEXT_PRIMARY } else { theme::TEXT_SECONDARY },
                    1,
                    if is_focused { 1 } else { 0 },
                );
                if !c.character.is_empty() {
                    TextView::new(&c.character, theme::size::CAPTION, theme::TEXT_TERTIARY)
                        .with_measure(f.measure)
                        .h(HAlign::Center)
                        .leading(24.0)
                        .max_lines(2)
                        .draw(p, Rect::new(left, top + 30.0, w, 0.0));
                }
            },
            f.measure,
        );

        if f.records_stops() {
            for i in 0..cast.len() {
                let elem = ELEM_CAST_BASE + i as u32;
                let rest = self.cast_rect(i, cast_y + HEAD_GAP, self.scroll.pos);
                let rect = rest.scaled(self.cast_row.scale(i));
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect,
                        rest_rect: rest,
                        clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    fn draw_similar<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(sim_y) = lay.similar_y else {
            return;
        };
        let similar = self.active_similar();
        let sy = sim_y - self.scroll.pos;
        if !on_axis(sy, HEAD_GAP + CARD_H + card_row::UNDER_LABEL_H, SCR_H, 80.0) {
            return;
        }
        let hc = cstr("Похожие");
        p.text(hc.as_ptr(), MARGIN_X, sy, theme::size::HEADLINE, theme::TEXT_HEADING, 0, 1);

        let st = poster_style();
        let srv = crate::online::server_id().raw();
        let focused_idx = f
            .cx
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| k.elem.checked_sub(ELEM_SIMILAR_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < similar.len());

        for (i, card) in similar.iter().enumerate() {
            let elem = ELEM_SIMILAR_BASE + i as u32;
            let rest = self.similar_rect(i, sim_y + HEAD_GAP, self.scroll.pos);
            let is_focused = focused_idx == Some(i);
            let scale = self.similar_row.scale(i);
            let rect = rest.scaled(scale);
            if on_axis(rect.x, rect.w, SCR_W, 40.0) {
                let art = Art::Poster(Some(card_facts(card, srv)));
                if is_focused {
                    let mut sub = Vec::new();
                    if let Some(y) = card.year {
                        sub.push(y.to_string());
                    }
                    if card.rating > 0.0 {
                        sub.push(format!("{:.1}", card.rating));
                    }
                    let sub_s = sub.join(" · ");
                    let label = TileLabel {
                        title: Some(cstr(card.display_title())),
                        caption: (!sub_s.is_empty()).then(|| cstr(&sub_s)),
                        ..Default::default()
                    };
                    card_row::draw_focused(p, art, rect, scale, &st, None, &label, f.measure);
                } else {
                    card_row::draw_tile(p, art, rect, scale, &st, None);
                }
            }
            if f.records_stops() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect,
                        rest_rect: rest,
                        clip: Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN),
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }
}

// ---- Machine ------------------------------------------------------------------------------------

impl<H: AppLike> Machine<H> for OnlineDetailScreen {
    type Ev = ScreenEvent<H>;

    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, H>, fx: &mut Effects<'_, H>) -> Handled {
        match ev {
            ScreenEvent::Mount | ScreenEvent::Enter(_) => {
                self.request_initial(fx);
                Handled::Yes
            }
            ScreenEvent::Tick(t) => {
                self.poll(cx.measure, fx);
                let dt = t.dt();
                let focus_elem = cx
                    .focus
                    .current
                    .filter(|k| k.entry == self.entry)
                    .map(|k| k.elem);

                let ep_focus = focus_elem
                    .and_then(|e| e.checked_sub(ELEM_EPISODE_BASE))
                    .map(|i| i as usize)
                    .filter(|&i| i < self.active_episodes().len());
                self.episodes_row
                    .update(self.active_episodes().len(), ep_focus, &episode_style(), dt);

                let cast_focus = focus_elem
                    .and_then(|e| e.checked_sub(ELEM_CAST_BASE))
                    .map(|i| i as usize)
                    .filter(|&i| i < self.active_cast().len());
                self.cast_row
                    .update(self.active_cast().len(), cast_focus, &RowStyle::CAST, dt);

                let sim_focus = focus_elem
                    .and_then(|e| e.checked_sub(ELEM_SIMILAR_BASE))
                    .map(|i| i as usize)
                    .filter(|&i| i < self.active_similar().len());
                self.similar_row
                    .update(self.active_similar().len(), sim_focus, &poster_style(), dt);

                let mut present = fx.present();
                nj_machine::motion::spring(
                    &mut self.scroll.pos,
                    &mut self.scroll.vel,
                    self.scroll_target,
                    K_SCROLL,
                    *t,
                    &mut present,
                );
                Handled::Yes
            }
            ScreenEvent::FocusMoved { to, .. } => {
                if to.entry == self.entry {
                    self.state.sel = to.elem;
                    self.reveal_elem(to.elem, cx.measure);
                    fx.invalidate(Provenance::Input);
                }
                Handled::Yes
            }
            ScreenEvent::Activate(elem) => {
                self.activate(*elem, cx.measure, fx);
                Handled::Yes
            }
            ScreenEvent::PressCommit(_) => {
                if let Some(key) = cx.focus.current.filter(|k| k.entry == self.entry) {
                    self.activate(key.elem, cx.measure, fx);
                }
                Handled::Yes
            }
            ScreenEvent::Input(InputEvent {
                kind:
                    InputKind::Key {
                        key: Key::Back,
                        edge: Edge::Down,
                        ..
                    },
                ..
            }) => {
                fx.push(Fx::App(AppFx::Content(ContentReq::Back)));
                Handled::Yes
            }
            _ => Handled::No,
        }
    }
}

// ---- Focusable ----------------------------------------------------------------------------------

impl<H: AppLike> Focusable<H> for OnlineDetailScreen {
    fn groups(&self, cx: &Cx<'_, H>, out: &mut Vec<GroupSpec>) {
        let lay = self.section_layout(cx.measure);
        let sy = self.scroll_y(At::SpringTarget);

        // 1. Hero button row
        let btns = self.hero_buttons(cx.measure);
        if let (Some(first), Some(last)) = (btns.first(), btns.last()) {
            out.push(GroupSpec {
                id: HERO_GROUP,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::First,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Stop,
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: Rect::new(
                    first.5.x,
                    first.5.y - sy,
                    (last.5.x + last.5.w) - first.5.x,
                    CTRL_H,
                ),
                len: btns.len(),
                elem: ElemKind::Bare,
            });
        }

        // 2. Seasons
        if let Some(seasons_y) = lay.seasons_y {
            let pills = self.season_rects(seasons_y + HEAD_GAP - sy, cx.measure);
            if let (Some(first), Some(last)) = (pills.first(), pills.last()) {
                out.push(GroupSpec {
                    id: SEASON_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::First,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: Rect::new(
                        first.1.x,
                        first.1.y,
                        (last.1.x + last.1.w) - first.1.x,
                        SEASON_PILL_H,
                    ),
                    len: pills.len(),
                    elem: ElemKind::Bare,
                });
            }
        }

        // 3. Episodes filmstrip
        if let Some(ep_y) = lay.episodes_y {
            let eps = self.active_episodes();
            if !eps.is_empty() {
                out.push(GroupSpec {
                    id: EPISODE_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Projected,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: self.episode_rect(0, ep_y, sy),
                    len: eps.len(),
                    elem: ElemKind::Card,
                });
            }
        }

        // 4. Prepared files list
        if let Some(files_y) = lay.files_y {
            if let Some((ref prep, _)) = self.prepared {
                if !prep.files.is_empty() {
                    let h = prep.files.len() as f32 * (FILE_ROW_H + FILE_ROW_GAP);
                    out.push(GroupSpec {
                        id: FILES_GROUP,
                        kind: GroupKind::Column,
                        seat: Seat::First,
                        reachable: AxisMask::BOTH,
                        edge: [
                            EdgeRule::Geometric,
                            EdgeRule::Geometric,
                            EdgeRule::Stop,
                            EdgeRule::Stop,
                        ],
                        extent: Rect::new(MARGIN_X, files_y + HEAD_GAP - sy, CONTENT_W, h),
                        len: prep.files.len(),
                        elem: ElemKind::Bare,
                    });
                }
            }
        }

        // 5. Filter chips
        if let Some(fy) = lay.filters_y {
            let chips = self.filter_rects(fy - sy, cx.measure);
            if let (Some(first), Some(last)) = (chips.first(), chips.last()) {
                out.push(GroupSpec {
                    id: FILTER_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::First,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: Rect::new(
                        first.2.x,
                        first.2.y,
                        (last.2.x + last.2.w) - first.2.x,
                        FILTER_CHIP_H,
                    ),
                    len: chips.len(),
                    elem: ElemKind::Bare,
                });
            }
        }

        // 6. Release rows
        if !self.filtered.is_empty() {
            let h = self.filtered.len() as f32 * (RELEASE_ROW_H + RELEASE_ROW_GAP);
            out.push(GroupSpec {
                id: RELEASE_GROUP,
                kind: GroupKind::Column,
                seat: Seat::First,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: Rect::new(MARGIN_X, lay.release_list_y - sy, CONTENT_W, h),
                len: self.filtered.len(),
                elem: ElemKind::Bare,
            });
        }

        // 7. Cast shelf
        if let Some(cast_y) = lay.cast_y {
            let cast = self.active_cast();
            if !cast.is_empty() {
                out.push(GroupSpec {
                    id: CAST_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Projected,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: self.cast_rect(0, cast_y + HEAD_GAP, sy),
                    len: cast.len(),
                    elem: ElemKind::Card,
                });
            }
        }

        // 8. Similar shelf
        if let Some(sim_y) = lay.similar_y {
            let sim = self.active_similar();
            if !sim.is_empty() {
                out.push(GroupSpec {
                    id: SIMILAR_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Projected,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: self.similar_rect(0, sim_y + HEAD_GAP, sy),
                    len: sim.len(),
                    elem: ElemKind::Card,
                });
            }
        }
    }

    fn group_of(&self, key: &u32, cx: &Cx<'_, H>) -> Option<GroupId> {
        let e = *key;
        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            let btns = self.hero_buttons(cx.measure);
            return btns.iter().any(|b| b.0 == e).then_some(HERO_GROUP);
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            let i = (e - ELEM_SEASON_BASE) as usize;
            return (i < self.seasons.len()).then_some(SEASON_GROUP);
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            let i = (e - ELEM_EPISODE_BASE) as usize;
            return (i < self.active_episodes().len()).then_some(EPISODE_GROUP);
        }
        if (ELEM_FILE_BASE..ELEM_FILE_END).contains(&e) {
            let i = (e - ELEM_FILE_BASE) as usize;
            let n = self.prepared.as_ref().map_or(0, |(p, _)| p.files.len());
            return (i < n).then_some(FILES_GROUP);
        }
        if (ELEM_FILTER_BASE..ELEM_FILTER_END).contains(&e) {
            let flt = ReleaseFilter::from_elem(e)?;
            let filters = self.available_filters();
            return (filters.len() > 1 && filters.iter().any(|(f, _)| *f == flt))
                .then_some(FILTER_GROUP);
        }
        if (ELEM_RELEASE_BASE..ELEM_RELEASE_END).contains(&e) {
            let i = (e - ELEM_RELEASE_BASE) as usize;
            return (i < self.filtered.len()).then_some(RELEASE_GROUP);
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            let i = (e - ELEM_CAST_BASE) as usize;
            return (i < self.active_cast().len()).then_some(CAST_GROUP);
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            let i = (e - ELEM_SIMILAR_BASE) as usize;
            return (i < self.active_similar().len()).then_some(SIMILAR_GROUP);
        }
        None
    }

    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, H>) -> Step<u32> {
        let e = key.elem;
        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            let btns = self.hero_buttons(cx.measure);
            let Some(pos) = btns.iter().position(|b| b.0 == e) else {
                return Step::Edge;
            };
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right => Some(pos + 1),
                _ => None,
            };
            return next
                .and_then(|i| btns.get(i))
                .map_or(Step::Edge, |b| Step::Move(self.key(b.0)));
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            let lay = self.section_layout(cx.measure);
            let pills = lay
                .seasons_y
                .map(|y| self.season_rects(y + HEAD_GAP, cx.measure))
                .unwrap_or_default();
            let Some(pos) = pills.iter().position(|(id, _)| *id == e) else {
                return Step::Edge;
            };
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right => Some(pos + 1),
                _ => None,
            };
            return next
                .and_then(|i| pills.get(i))
                .map_or(Step::Edge, |(id, _)| Step::Move(self.key(*id)));
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            let pos = (e - ELEM_EPISODE_BASE) as usize;
            let len = self.active_episodes().len();
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right if pos + 1 < len => Some(pos + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_EPISODE_BASE + i as u32)));
        }
        if (ELEM_FILE_BASE..ELEM_FILE_END).contains(&e) {
            let pos = (e - ELEM_FILE_BASE) as usize;
            let len = self.prepared.as_ref().map_or(0, |(p, _)| p.files.len());
            let next = match dir {
                Dir::Up => pos.checked_sub(1),
                Dir::Down if pos + 1 < len => Some(pos + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_FILE_BASE + i as u32)));
        }
        if (ELEM_FILTER_BASE..ELEM_FILTER_END).contains(&e) {
            let filters = self.available_filters();
            let Some(pos) = filters.iter().position(|(f, _)| f.elem() == e) else {
                return Step::Edge;
            };
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right => Some(pos + 1),
                _ => None,
            };
            return next
                .and_then(|i| filters.get(i))
                .map_or(Step::Edge, |(f, _)| Step::Move(self.key(f.elem())));
        }
        if (ELEM_RELEASE_BASE..ELEM_RELEASE_END).contains(&e) {
            let pos = (e - ELEM_RELEASE_BASE) as usize;
            let len = self.filtered.len();
            let next = match dir {
                Dir::Up => pos.checked_sub(1),
                Dir::Down if pos + 1 < len => Some(pos + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_RELEASE_BASE + i as u32)));
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            let pos = (e - ELEM_CAST_BASE) as usize;
            let len = self.active_cast().len();
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right if pos + 1 < len => Some(pos + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_CAST_BASE + i as u32)));
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            let pos = (e - ELEM_SIMILAR_BASE) as usize;
            let len = self.active_similar().len();
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right if pos + 1 < len => Some(pos + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_SIMILAR_BASE + i as u32)));
        }
        Step::Edge
    }

    fn place(&self, key: &u32, cx: &Cx<'_, H>, at: At) -> Option<Placed> {
        let e = *key;
        let lay = self.section_layout(cx.measure);
        let sy = self.scroll_y(at);
        let content_clip = Rect::new(0.0, TOP_MARGIN, SCR_W, SCR_H - TOP_MARGIN);

        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            let btns = self.hero_buttons(cx.measure);
            let (idx, b) = btns.iter().enumerate().find(|(_, b)| b.0 == e)?;
            let rect = Rect::new(b.5.x, b.5.y - sy, b.5.w, b.5.h);
            return Some(Placed {
                rect,
                rest_rect: rect,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            let top = lay.seasons_y? + HEAD_GAP - sy;
            let pills = self.season_rects(top, cx.measure);
            let (idx, (_, rect)) = pills.iter().enumerate().find(|(_, (id, _))| *id == e)?;
            return Some(Placed {
                rect: *rect,
                rest_rect: *rect,
                clip: content_clip,
                index: Some(idx as u32),
            });
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            let i = (e - ELEM_EPISODE_BASE) as usize;
            if i >= self.active_episodes().len() {
                return None;
            }
            let rest = self.episode_rect(i, lay.episodes_y?, sy);
            let rect = if at == At::Drawn {
                rest.scaled(self.episodes_row.scale(i))
            } else {
                rest
            };
            return Some(Placed {
                rect,
                rest_rect: rest,
                clip: content_clip,
                index: Some(i as u32),
            });
        }
        if (ELEM_FILE_BASE..ELEM_FILE_END).contains(&e) {
            let i = (e - ELEM_FILE_BASE) as usize;
            let n = self.prepared.as_ref().map_or(0, |(p, _)| p.files.len());
            if i >= n {
                return None;
            }
            let ry = lay.files_y? + HEAD_GAP - sy + i as f32 * (FILE_ROW_H + FILE_ROW_GAP);
            let rect = Rect::new(MARGIN_X, ry, CONTENT_W, FILE_ROW_H);
            return Some(Placed {
                rect,
                rest_rect: rect,
                clip: content_clip,
                index: Some(i as u32),
            });
        }
        if (ELEM_FILTER_BASE..ELEM_FILTER_END).contains(&e) {
            let top = lay.filters_y? - sy;
            let chips = self.filter_rects(top, cx.measure);
            let (idx, (_, _, rect)) = chips
                .iter()
                .enumerate()
                .find(|(_, (f, _, _))| f.elem() == e)?;
            return Some(Placed {
                rect: *rect,
                rest_rect: *rect,
                clip: content_clip,
                index: Some(idx as u32),
            });
        }
        if (ELEM_RELEASE_BASE..ELEM_RELEASE_END).contains(&e) {
            let i = (e - ELEM_RELEASE_BASE) as usize;
            if i >= self.filtered.len() {
                return None;
            }
            let ry = lay.release_list_y - sy + i as f32 * (RELEASE_ROW_H + RELEASE_ROW_GAP);
            let rect = Rect::new(MARGIN_X, ry, CONTENT_W, RELEASE_ROW_H);
            return Some(Placed {
                rect,
                rest_rect: rect,
                clip: content_clip,
                index: Some(i as u32),
            });
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            let i = (e - ELEM_CAST_BASE) as usize;
            if i >= self.active_cast().len() {
                return None;
            }
            let rest = self.cast_rect(i, lay.cast_y? + HEAD_GAP, sy);
            let rect = if at == At::Drawn {
                rest.scaled(self.cast_row.scale(i))
            } else {
                rest
            };
            return Some(Placed {
                rect,
                rest_rect: rest,
                clip: content_clip,
                index: Some(i as u32),
            });
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            let i = (e - ELEM_SIMILAR_BASE) as usize;
            if i >= self.active_similar().len() {
                return None;
            }
            let rest = self.similar_rect(i, lay.similar_y? + HEAD_GAP, sy);
            let rect = if at == At::Drawn {
                rest.scaled(self.similar_row.scale(i))
            } else {
                rest
            };
            return Some(Placed {
                rect,
                rest_rect: rest,
                clip: content_clip,
                index: Some(i as u32),
            });
        }
        None
    }

    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, H>) -> FocusKey<u32> {
        if want.entry == self.entry && self.group_of(&want.elem, cx).is_some() {
            return want;
        }
        self.key(ELEM_PLAY)
    }

    fn seat(&self, group: GroupId, from: Placed, cx: &Cx<'_, H>) -> FocusKey<u32> {
        if group == HERO_GROUP {
            return self.key(ELEM_PLAY);
        }
        if group == SEASON_GROUP {
            let idx = self.selected_season.unwrap_or(0);
            return self.key(ELEM_SEASON_BASE + idx as u32);
        }
        if group == EPISODE_GROUP {
            let len = self.active_episodes().len();
            if len > 0 {
                let st = episode_style();
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    st.w + st.gap,
                    st.w,
                    self.episodes_row.scroll_x(),
                    len,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_EPISODE_BASE + col.min(len - 1) as u32);
            }
        }
        if group == FILES_GROUP {
            return self.key(ELEM_FILE_BASE);
        }
        if group == FILTER_GROUP {
            let filters = self.available_filters();
            if let Some((f, _)) = filters.iter().find(|(f, _)| *f == self.filter).or_else(|| filters.first()) {
                return self.key(f.elem());
            }
        }
        if group == RELEASE_GROUP {
            let len = self.filtered.len();
            if len > 0 {
                // If arriving from below (e.g. Cast), land on the last release; from above, first.
                let lay = self.section_layout(cx.measure);
                let sy = self.scroll_y(At::SpringTarget);
                let list_bot = lay.release_list_y - sy + len as f32 * (RELEASE_ROW_H + RELEASE_ROW_GAP);
                let idx = if from.rect.y >= list_bot - RELEASE_ROW_H {
                    len - 1
                } else {
                    0
                };
                return self.key(ELEM_RELEASE_BASE + idx as u32);
            }
        }
        if group == CAST_GROUP {
            let len = self.active_cast().len();
            if len > 0 {
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    CAST_SLOT,
                    RowStyle::CAST.w,
                    self.cast_row.scroll_x(),
                    len,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_CAST_BASE + col.min(len - 1) as u32);
            }
        }
        if group == SIMILAR_GROUP {
            let len = self.active_similar().len();
            if len > 0 {
                let st = poster_style();
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    st.w + st.gap,
                    st.w,
                    self.similar_row.scroll_x(),
                    len,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_SIMILAR_BASE + col.min(len - 1) as u32);
            }
        }
        self.key(ELEM_PLAY)
    }
}

// ---- Screen -------------------------------------------------------------------------------------

impl<H: AppLike> Screen<H> for OnlineDetailScreen {
    fn name(&self) -> &'static str {
        NAME
    }
    fn state(&self) -> &dyn LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, H>) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed("Online"))
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, H>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, H>) {
        nj_gfx::gfx::frame_clear(theme::CLEAR_RGB.0, theme::CLEAR_RGB.1, theme::CLEAR_RGB.2);
        let p = Painter::root().alpha(f.page_alpha);
        let lay = self.section_layout(f.measure);

        self.draw_backdrop(p, lay);
        self.draw_hero(p, f);

        // Below-hero scrolling content clipped cleanly below the pinned header when scrolled
        let clipped = self.scroll.pos > 16.0;
        if clipped {
            p.clip(Rect::new(0.0, TOP_MARGIN - 8.0, SCR_W, SCR_H - (TOP_MARGIN - 8.0)));
        }
        self.draw_seasons_and_episodes(p, lay, f);
        self.draw_files(p, lay, f);
        self.draw_releases(p, lay, f);
        self.draw_cast(p, lay, f);
        self.draw_similar(p, lay, f);
        if clipped {
            p.clip_clear();
        }

        self.draw_pinned_header(p, lay);
    }
    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }
    fn focus_source(&self) -> FocusSource {
        FocusSource::Engine
    }
    fn hit_source(&self) -> HitSource {
        HitSource::Engine
    }
}
