//! Online title detail page (`AppArg::OnlineDetail`): pixel-faithful to `screens::detail`
//! (full-bleed TMDB backdrop + `AmbientWash` + `hero_scrim`, title, dotted identity line +
//! monochrome badges, `rating_group`, `hero_synopsis`, quiet `FACTS_INK` facts line, right-aligned
//! `Starring` column, `ControlPalette::ambient` hero buttons with `CtlPop` + unfurling
//! `CircleButton` discs, `compact_title_alpha`, plated `TabStrip` seasons, `draw_card_peaked` +
//! `still_line` + `text_lift` episode filmstrip, `related` shelf, circular `cast` shelf, and
//! `about` footer) paired with a Native Jelly `VersionsScreen`-style frosted `TableView` sheet
//! for selecting torrent releases & multi-file season packs.
use std::borrow::Cow;
use std::ffi::{CStr, CString};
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
use crate::ui::label::{HAlign, Label, VAlign};
use crate::ui::popover::{Popover, K_APPEAR};
use crate::ui::screen::{
    Activate, At, AxisMask, By, Dir, DrawFrame, EdgeRule, ElemKind, FocusSource, FocusTarget,
    Focusable, GroupKind, GroupSpec, HitSource, Hover, Placed, RenderStrategy, Screen, ScreenEvent,
    Seat, Step, Stop,
};
use crate::ui::table::{Badge, Row as TableRow, Section as TableSection, TableView, CONTENT_X};
use crate::ui::text_lift::{self, TextLift, CENTRE, TOP_CENTRE};
use crate::ui::text_view::TextView;
use crate::ui::theme::{self, space};
use crate::ui::tile::{TileFacts, TileKind};
use crate::ui::widgets::{
    self, AmbientWash, Art, BadgeStyle, Button, CircleButton, ControlGround, ControlPalette,
    CtlPop, PosterMark, RatingCell, SelMark, Spinner, StatusOverlay, StripLay, TabGround, TabStrip,
    WashArt, WashRamp,
};
use crate::ui::{hero_synopsis, on_axis, Env, Painter, Rect, Spring, View};
use nj_machine::machine::{
    Canon, Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind, Key,
    LogicalState, Machine, Measure,
};
use nj_machine::present::{PresentEvent, Provenance};

pub(crate) const NAME: &str = "onlinedetail";
pub(crate) const SHAPE: &str =
    "OnlineDetail{tmdb_id:i64,releases:u32,files:u32,busy:bool,sel:u32}";

// ---- Focus groups & element ranges --------------------------------------------------------------

const HERO_GROUP: GroupId = GroupId(0x4F44_0001);
const SEASON_GROUP: GroupId = GroupId(0x4F44_0002);
const EPISODE_GROUP: GroupId = GroupId(0x4F44_0003);
const SIMILAR_GROUP: GroupId = GroupId(0x4F44_0004);
const CAST_GROUP: GroupId = GroupId(0x4F44_0005);
const ABOUT_GROUP: GroupId = GroupId(0x4F44_0006);

const SHEET_FILTER_GROUP: GroupId = GroupId(0x4F44_0010);
const SHEET_LIST_GROUP: GroupId = GroupId(0x4F44_0011);

const ELEM_PLAY: u32 = 1;
const ELEM_RELEASES: u32 = 2;
const ELEM_WATCHLIST: u32 = 3;
const ELEM_JELLYFIN: u32 = 4;
const ELEM_REFRESH: u32 = 5;

const ELEM_SEASON_BASE: u32 = 100;
const ELEM_SEASON_END: u32 = 200;
const ELEM_EPISODE_BASE: u32 = 1000;
const ELEM_EPISODE_END: u32 = 2000;
const ELEM_SIMILAR_BASE: u32 = 2000;
const ELEM_SIMILAR_END: u32 = 2200;
const ELEM_CAST_BASE: u32 = 3000;
const ELEM_CAST_END: u32 = 3200;
const ELEM_ABOUT_CARD: u32 = 3500;

const ELEM_SHEET_FILTER_BASE: u32 = 4000;
const ELEM_SHEET_FILTER_END: u32 = 4010;
const ELEM_SHEET_ROW_BASE: u32 = 4100;
const ELEM_SHEET_ROW_END: u32 = 4400;

// ---- Shared DetailScreen geometry constants -----------------------------------------------------

const MAX_RELEASE_ROWS: usize = 40;
const HERO_FADE: f32 = 400.0;
const COMPACT_TITLE_FADE: f32 = 200.0;
const SECTION_GAP: f32 = space::XL;
const TAB_EP_GAP: f32 = space::MD;
const CTRL_H: f32 = StatusOverlay::CTRL_H;
const CTRL_GAP: f32 = widgets::CTRL_GAP;
const K_TAB_SCROLL: f32 = 240.0;
const K_UNFURL: f32 = 260.0;

// Episode filmstrip constants (matching `screens/detail/episodes.rs`)
const EP_STYLE: RowStyle = RowStyle {
    focus_scale: theme::EP_CARD_FOCUS_SCALE,
    ..RowStyle::EPISODE
};
const EP_W: f32 = EP_STYLE.w;
const EP_H: f32 = EP_STYLE.h;
const EP_GAP: f32 = EP_STYLE.gap;
const EP_META_TOP: f32 = 30.0;
const EP_TITLE_DY: f32 = 40.0;
const EP_TITLE_LEAD: f32 = 34.0;
const EP_SUMMARY_LEAD: f32 = 30.0;
const EP_CARD_RADIUS: f32 = 12.0;
const EP_PLATTER_PAD: f32 = space::MD;
const EP_TEXT_W: f32 = EP_W - 2.0 * EP_PLATTER_PAD;
const EP_BLOCK_UNDER: f32 = 244.0;

// Cast & Related constants (matching `screens/detail/cast.rs` & `related.rs`)
const SHELF_LABEL_H: f32 = crate::ui::consts::TITLE_DY + crate::ui::consts::CARD_DY;
const CAST_SLOT: f32 = 230.0;
const CAST_NAME_GAP: f32 = space::MD + space::XS;
const CAST_ROLE_LEAD: f32 = theme::size::CAPTION as f32 + space::XS;
const CAST_UNDER_H: f32 = CAST_NAME_GAP
    + theme::size::LABEL as f32
    + space::XS
    + CAST_ROLE_LEAD * 2.0
    + RowStyle::CAST.h * (RowStyle::CAST.focus_scale - 1.0) * 0.5;

// About constants (matching `screens/detail/about.rs`)
const ABOUT_CARD_W: f32 = 640.0;
const ABOUT_CARD_Y: f32 = 50.0;
const ABOUT_CARD_PAD: f32 = 30.0;
const ABOUT_LIFT_RAD: f32 = 14.0;

// Frosted TableView release sheet constants (matching `screens/versions.rs`)
const SHEET_RAD: f32 = 20.0;
const SHEET_W: f32 = 1140.0;
const SHEET_MARGIN_Y: f32 = 64.0;
const SHEET_HEADER_H: f32 = 68.0;
const SHEET_FILTER_H: f32 = 56.0;
const SHEET_FOOTER_H: f32 = 88.0;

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
        match elem.checked_sub(ELEM_SHEET_FILTER_BASE)? {
            0 => Some(Self::All),
            1 => Some(Self::Live),
            2 => Some(Self::Uhd4k),
            3 => Some(Self::Fhd1080),
            4 => Some(Self::HdrDv),
            _ => None,
        }
    }

    fn elem(self) -> u32 {
        ELEM_SHEET_FILTER_BASE + self.index() as u32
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SheetMode {
    Closed,
    Releases,
    Files,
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

fn hero_vis(scroll: f32) -> f32 {
    crate::ui::hero_alpha(scroll, HERO_FADE)
}

fn compact_title_alpha(scroll: f32, first_top: f32, hero_visible: f32) -> f32 {
    let hide_at = (first_top - TOP_MARGIN).max(0.0);
    let travelled = ((scroll - hide_at) / COMPACT_TITLE_FADE).clamp(0.0, 1.0);
    ((1.0 - hero_visible) * (1.0 - travelled)).clamp(0.0, 1.0)
}

fn pill_width(
    label: &str,
    sz: c_int,
    has_icon: bool,
    has_trailing: bool,
    measure: &dyn Measure,
) -> f32 {
    let icon_d = (sz as f32 * 1.15).round();
    let icon_gap = 12.0;
    let mut inner = measure.width_str(label, sz, true);
    if has_icon {
        inner += icon_d + icon_gap;
    }
    if has_trailing {
        inner += icon_d + icon_gap;
    }
    (inner + widgets::BTN_PILL_AIR).max(152.0)
}

// ---- Section layout snapshot (pure cinema below hero — exact DetailScreen flow) -----------------

#[derive(Clone, Copy, Default)]
struct SectionLayout {
    content_top: f32,
    seasons_y: Option<f32>,
    episodes_y: Option<f32>,
    similar_y: Option<f32>,
    cast_y: Option<f32>,
    about_y: Option<f32>,
    first_below: f32,
    total_h: f32,
}

// ---- Logical state ------------------------------------------------------------------------------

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
    filtered: Vec<usize>,
    inspected_release: Option<usize>,
    prepared: Option<(PreparedStream, PlaybackDecl)>,

    // Async receivers
    details_rx: Option<Receiver<Result<OnlineDetails, ApiError>>>,
    seasons_rx: Option<Receiver<Result<Vec<OnlineSeason>, ApiError>>>,
    releases_rx: Option<Receiver<Result<Vec<OnlineRelease>, ApiError>>>,
    prepare_rx: Option<(PlaybackDecl, Receiver<Result<PreparedStream, ApiError>>)>,
    watchlist_rx: Option<Receiver<Result<i64, ApiError>>>,
    status_line: String,
    watchlist_added: bool,

    // DetailScreen-identical motion & chrome
    scroll: Spring,
    scroll_target: f32,
    pointer_focus: bool,
    ctl_pop: CtlPop<5>,
    disc_unfurl: [Spring; 3], // 0=Watchlist, 1=Jellyfin, 2=Refresh
    season_tabs: TabStrip,
    season_pop: CtlPop<1>,
    season_lays: Vec<StripLay>,
    tab_scroll: Spring,
    tab_scroll_target: f32,
    episodes_row: CardRow,
    cast_row: CardRow,
    similar_row: CardRow,
    about_lift: TextLift,
    ground: AmbientWash,

    // Native Jelly frosted TableView sheet (Releases / Files)
    sheet: SheetMode,
    sheet_appear: Spring,
    sheet_table: TableView,
    sheet_filters: Vec<(ReleaseFilter, String)>,
    sheet_filter_tabs: TabStrip,
    sheet_filter_pop: CtlPop<1>,
    sheet_filter_lays: Vec<StripLay>,
    sheet_return_elem: u32,

    state: DetailState,
}

impl OnlineDetailScreen {
    pub(crate) fn new(entry: EntryId, card: OnlineCard) -> Self {
        let tmdb_id = card.tmdb_id;
        let mut sheet_table = TableView::new();
        sheet_table.compact = false;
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
            status_line: "Поиск раздач…".into(),
            watchlist_added: false,
            scroll: Spring::at(0.0),
            scroll_target: 0.0,
            pointer_focus: false,
            ctl_pop: CtlPop::new(),
            disc_unfurl: [Spring::at(0.0); 3],
            season_tabs: TabStrip::new(),
            season_pop: CtlPop::new(),
            season_lays: Vec::new(),
            tab_scroll: Spring::at(0.0),
            tab_scroll_target: 0.0,
            episodes_row: CardRow::new(),
            cast_row: CardRow::new(),
            similar_row: CardRow::new(),
            about_lift: TextLift::new(),
            ground: AmbientWash::flat(theme::SURFACE_APP),
            sheet: SheetMode::Closed,
            sheet_appear: Spring::at(0.0),
            sheet_table,
            sheet_filters: Vec::new(),
            sheet_filter_tabs: TabStrip::new(),
            sheet_filter_pop: CtlPop::new(),
            sheet_filter_lays: Vec::new(),
            sheet_return_elem: ELEM_RELEASES,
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

    fn sheet_open(&self) -> bool {
        self.sheet != SheetMode::Closed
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
    }

    fn best_release(&self) -> Option<&OnlineRelease> {
        self.inspected_release
            .and_then(|i| self.releases.get(i))
            .or_else(|| self.releases.first())
    }

    // ---- Sheet model (Releases / Files in Native Jelly TableView) -------------------------------

    fn available_filters(&self) -> Vec<(ReleaseFilter, String)> {
        if self.releases.is_empty() {
            return Vec::new();
        }
        let all = self.releases.len();
        let live = self.releases.iter().filter(|r| r.is_live()).count();
        let uhd = self.releases.iter().filter(|r| r.is_4k()).count();
        let fhd = self.releases.iter().filter(|r| r.is_1080p()).count();
        let hdr = self.releases.iter().filter(|r| r.has_hdr()).count();

        let mut out = vec![(ReleaseFilter::All, format!("{} ({all})", ReleaseFilter::All.title()))];
        if live > 0 && live < all {
            out.push((
                ReleaseFilter::Live,
                format!("{} ({live})", ReleaseFilter::Live.title()),
            ));
        }
        if uhd > 0 {
            out.push((
                ReleaseFilter::Uhd4k,
                format!("{} ({uhd})", ReleaseFilter::Uhd4k.title()),
            ));
        }
        if fhd > 0 {
            out.push((
                ReleaseFilter::Fhd1080,
                format!("{} ({fhd})", ReleaseFilter::Fhd1080.title()),
            ));
        }
        if hdr > 0 {
            out.push((
                ReleaseFilter::HdrDv,
                format!("{} ({hdr})", ReleaseFilter::HdrDv.title()),
            ));
        }
        out
    }

    fn rebuild_filtered(&mut self) {
        self.sheet_filters = self.available_filters();
        if !self.sheet_filters.iter().any(|(f, _)| *f == self.filter) {
            self.filter = ReleaseFilter::All;
        }
        self.filtered = self
            .releases
            .iter()
            .enumerate()
            .filter(|(_, r)| self.filter.matches(r))
            .map(|(i, _)| i)
            .take(MAX_RELEASE_ROWS)
            .collect();
        if let Some(cur) = self.inspected_release {
            if cur >= self.releases.len() {
                self.inspected_release = self.filtered.first().copied();
            }
        } else {
            self.inspected_release = self.filtered.first().copied();
        }
        if self.sheet == SheetMode::Releases {
            self.rebuild_sheet_table(false);
        }
    }

    fn rebuild_sheet_table(&mut self, slide: bool) {
        match self.sheet {
            SheetMode::Closed => {}
            SheetMode::Releases => {
                let mut sec = TableSection::new("");
                let active_idx = self.inspected_release.or_else(|| self.filtered.first().copied());
                let mut sel_row = 0i32;

                if self.filtered.is_empty() {
                    sec = sec.row(TableRow::note(&self.status_line));
                } else {
                    for (pos, &rel_idx) in self.filtered.iter().enumerate() {
                        let Some(rel) = self.releases.get(rel_idx) else {
                            continue;
                        };
                        let checked = active_idx == Some(rel_idx);
                        if checked {
                            sel_row = pos as i32;
                        }
                        // Clean, font-safe Native Jelly row label (no unsupported glyphs!)
                        let mut label_parts: Vec<String> = Vec::new();
                        if let Some(src) = rel.source_badge() {
                            label_parts.push(src.to_owned());
                        }
                        let voices = rel.voices_line();
                        if !voices.is_empty() {
                            label_parts.push(voices);
                        }
                        let label = if label_parts.is_empty() {
                            truncate_chars(&rel.title, 58)
                        } else {
                            label_parts.join(" \u{b7} ")
                        };

                        // Clean sub-line: codecs · tracker · score · LG TV verdict
                        let mut detail_parts: Vec<String> = Vec::new();
                        let cs = rel.codec_summary();
                        if !cs.is_empty() {
                            detail_parts.push(cs);
                        }
                        if !rel.indexer.is_empty() {
                            detail_parts.push(rel.indexer.clone());
                        }
                        if rel.score != 0 {
                            detail_parts.push(format!("{:+}", rel.score));
                        }
                        let (tv_lbl, _) = rel.tv_badge();
                        detail_parts.push(tv_lbl.to_owned());
                        let detail = detail_parts.join(" \u{b7} ");

                        // Right-aligned value: size · seeders
                        let mut val_parts: Vec<String> = Vec::new();
                        let sz = rel.size_label();
                        if !sz.is_empty() {
                            val_parts.push(sz);
                        }
                        val_parts.push(format!("S:{}", rel.seeders));
                        let value = val_parts.join(" \u{b7} ");

                        let mut row = TableRow::new(label)
                            .server_label()
                            .detail(detail)
                            .server_detail()
                            .value(value)
                            .server_value()
                            .checked(checked)
                            .dim(!rel.is_live());

                        if let Some(q) = rel.quality_badge() {
                            row = row.badge(Badge::Text(q.to_owned()));
                        }
                        let hdr = rel.hdr_badge();
                        if !hdr.is_empty() {
                            row = row.badge(Badge::Text(hdr));
                        }
                        sec = sec.row(row);
                    }
                }
                self.sheet_table.compact = false;
                self.sheet_table.set_sections(vec![sec], sel_row, slide);
            }
            SheetMode::Files => {
                let mut sec = TableSection::new("");
                let mut sel_row = 0i32;
                if let Some((ref prep, _)) = self.prepared {
                    for (i, f) in prep.files.iter().enumerate() {
                        let is_rec = prep.recommended_file_id == Some(f.id);
                        if is_rec {
                            sel_row = i as i32;
                        }
                        let label = match (f.season, f.episode) {
                            (Some(s), Some(e)) => format!("S{s:02}E{e:02} \u{b7} {}", f.name),
                            _ => f.name.clone(),
                        };
                        let mut row = TableRow::new(label).server_label().checked(is_rec);
                        let sz = fmt_size(f.size);
                        if !sz.is_empty() {
                            row = row.value(sz).server_value();
                        }
                        if is_rec {
                            row = row.badge(Badge::Text("Рекомендуемый".into()));
                        }
                        sec = sec.row(row);
                    }
                }
                self.sheet_table.compact = false;
                self.sheet_table.set_sections(vec![sec], sel_row, slide);
            }
        }
    }

    fn open_sheet<H: AppLike>(&mut self, mode: SheetMode, return_elem: u32, fx: &mut Effects<'_, H>) {
        self.sheet = mode;
        self.sheet_return_elem = return_elem;
        self.rebuild_sheet_table(false);
        let first_focus = if self.sheet_table.n_rows() > 0 && self.sheet_table.next_selectable(0, 0).is_some() {
            ELEM_SHEET_ROW_BASE + self.sheet_table.sel.max(0) as u32
        } else if !self.sheet_filters.is_empty() && mode == SheetMode::Releases {
            self.sheet_filters[0].0.elem()
        } else {
            return;
        };
        fx.seat(FocusTarget::Elem(self.key(first_focus)));
        fx.invalidate(Provenance::Input);
    }

    fn close_sheet<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if self.sheet == SheetMode::Files {
            self.prepared = None;
            if !self.releases.is_empty() {
                self.open_sheet(SheetMode::Releases, self.sheet_return_elem, fx);
                return;
            }
        }
        self.sheet = SheetMode::Closed;
        let back = self.sheet_return_elem;
        fx.seat(FocusTarget::Elem(self.key(back)));
        fx.invalidate(Provenance::Input);
    }

    fn sheet_panel_rect(&self) -> Rect {
        let header_h = SHEET_HEADER_H
            + if self.sheet == SheetMode::Releases && self.sheet_filters.len() > 1 {
                SHEET_FILTER_H
            } else {
                0.0
            };
        let footer_h = if self.sheet == SheetMode::Releases || self.prepare_rx.is_some() {
            SHEET_FOOTER_H
        } else {
            0.0
        };
        let list_h = self.sheet_table.measured_height().clamp(160.0, 620.0);
        let total_h = (header_h + list_h + footer_h).min(SCR_H - 2.0 * SHEET_MARGIN_Y);
        let x = ((SCR_W - SHEET_W) * 0.5).round();
        let y = ((SCR_H - total_h) * 0.5).round();
        Rect::new(x, y, SHEET_W, total_h)
    }

    fn sheet_table_rect(&self, panel: Rect) -> Rect {
        let top = panel.y
            + SHEET_HEADER_H
            + if self.sheet == SheetMode::Releases && self.sheet_filters.len() > 1 {
                SHEET_FILTER_H
            } else {
                0.0
            };
        let footer_h = if self.sheet == SheetMode::Releases || self.prepare_rx.is_some() {
            SHEET_FOOTER_H
        } else {
            0.0
        };
        Rect::new(panel.x, top, panel.w, (panel.y + panel.h - footer_h - top).max(120.0))
    }

    fn ensure_sheet_filter_lays(&mut self, measure: &dyn Measure) {
        if self.sheet != SheetMode::Releases || self.sheet_filters.len() <= 1 {
            self.sheet_filter_lays.clear();
            return;
        }
        let panel = self.sheet_panel_rect();
        self.sheet_filter_lays = widgets::strip_layout_measured(
            self.sheet_filters.iter().map(|(_, lbl)| lbl.clone()),
            panel.x + CONTENT_X + widgets::STRIP_PAD,
            theme::size::LABEL,
            widgets::STRIP_GAP,
            measure,
        );
    }

    // ---- Hero & Page Geometry (exact DetailScreen math) -----------------------------------------

    fn hero_chain(&self, measure: &dyn Measure) -> detail_layout::HeroChain {
        let syn_h = {
            let text = self.overview_text();
            if text.is_empty() {
                0.0
            } else {
                hero_synopsis(text, self.tagline_text())
                    .with_measure(measure)
                    .measure_h(HERO_TEXT_W)
            }
        };
        detail_layout::hero_chain(syn_h, self.has_ratings(), measure)
    }

    fn disc_verb(&self, elem: u32) -> Option<(usize, &'static CStr)> {
        match elem {
            ELEM_WATCHLIST => Some((
                0,
                if self.in_watchlist() {
                    c"В библиотеке"
                } else {
                    c"В библиотеку"
                },
            )),
            ELEM_JELLYFIN => Some((1, c"С диска")),
            ELEM_REFRESH => Some((2, c"Обновить")),
            _ => None,
        }
    }

    /// Hero controls: `[ ▶ Смотреть ]`, `[ Раздачи (N) ∨ ]`, `( + / ✓ )`, optional `( ▣ )`, `( ↺ )`.
    fn hero_buttons(
        &self,
        measure: &dyn Measure,
    ) -> Vec<(u32, String, Option<Icon>, Option<Icon>, Option<(usize, &'static CStr)>, Rect)> {
        let chain = self.hero_chain(measure);
        let y = chain.btn_y;
        let mut x = MARGIN_X;
        let mut out = Vec::new();

        // 1. Primary Play pill
        let play_label = if self.prepare_rx.is_some() {
            "Запуск…".to_owned()
        } else if let (Some(s), Some(e)) = (self.active_season_num(), self.selected_episode) {
            format!("Смотреть S{s:02}E{e:02}")
        } else {
            "Смотреть".to_owned()
        };
        let pw = pill_width(&play_label, theme::size::BODY, true, false, measure);
        out.push((
            ELEM_PLAY,
            play_label,
            Some(Icon::Play),
            None,
            None,
            Rect::new(x, y, pw, CTRL_H),
        ));
        x += pw + CTRL_GAP;

        // 2. Releases pill (`Version ∨` identical!)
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
            None,
            Rect::new(x, y, rw, CTRL_H),
        ));
        x += rw + CTRL_GAP;

        // 3. Watchlist unfurling disc (`+` / `✓`)
        let wl_icon = if self.in_watchlist() {
            Icon::Check
        } else {
            Icon::Plus
        };
        let wl_verb = self.disc_verb(ELEM_WATCHLIST);
        let wl_w = wl_verb.map_or(CTRL_H, |(slot, lbl)| {
            let lw = measure.width(lbl, theme::size::BODY, true);
            CircleButton::cap_w(CTRL_H, self.disc_unfurl[slot].pos.clamp(0.0, 1.0), lw)
        });
        out.push((
            ELEM_WATCHLIST,
            String::new(),
            Some(wl_icon),
            None,
            wl_verb,
            Rect::new(x, y, wl_w, CTRL_H),
        ));
        x += wl_w + CTRL_GAP;

        // 4. Local Jellyfin disc (only when on disk)
        if self.has_jellyfin_local() {
            let jf_verb = self.disc_verb(ELEM_JELLYFIN);
            let jf_w = jf_verb.map_or(CTRL_H, |(slot, lbl)| {
                let lw = measure.width(lbl, theme::size::BODY, true);
                CircleButton::cap_w(CTRL_H, self.disc_unfurl[slot].pos.clamp(0.0, 1.0), lw)
            });
            out.push((
                ELEM_JELLYFIN,
                String::new(),
                Some(Icon::Server),
                None,
                jf_verb,
                Rect::new(x, y, jf_w, CTRL_H),
            ));
            x += jf_w + CTRL_GAP;
        }

        // 5. Refresh releases disc
        let rf_verb = self.disc_verb(ELEM_REFRESH);
        let rf_w = rf_verb.map_or(CTRL_H, |(slot, lbl)| {
            let lw = measure.width(lbl, theme::size::BODY, true);
            CircleButton::cap_w(CTRL_H, self.disc_unfurl[slot].pos.clamp(0.0, 1.0), lw)
        });
        out.push((
            ELEM_REFRESH,
            String::new(),
            Some(Icon::Restart),
            None,
            rf_verb,
            Rect::new(x, y, rf_w, CTRL_H),
        ));

        out
    }

    fn ensure_season_lays(&mut self, measure: &dyn Measure) {
        if self.seasons.is_empty() {
            self.season_lays.clear();
            return;
        }
        self.season_lays = widgets::strip_layout_measured(
            self.seasons.iter().map(|s| {
                if s.name.is_empty() {
                    format!("Сезон {}", s.season)
                } else {
                    s.name.clone()
                }
            }),
            MARGIN_X + widgets::STRIP_PAD,
            theme::size::BODY,
            widgets::STRIP_GAP,
            measure,
        );
    }

    fn season_pill_rect(&self, index: usize, top: f32, scroll: f32) -> Option<Rect> {
        self.season_lays.get(index).map(|lay| {
            let r = widgets::strip_pill_rect(lay, top, CTRL_H);
            Rect::new(r.x - scroll, r.y, r.w, r.h)
        })
    }

    fn section_layout(&self, measure: &dyn Measure) -> SectionLayout {
        let chain = self.hero_chain(measure);
        let content_top = chain.btn_y + CTRL_H + SECTION_GAP;
        let mut y = content_top;
        let mut lay = SectionLayout {
            content_top,
            first_below: f32::MAX,
            ..Default::default()
        };

        if !self.seasons.is_empty() {
            lay.seasons_y = Some(y);
            if lay.first_below == f32::MAX {
                lay.first_below = y;
            }
            y += CTRL_H + TAB_EP_GAP;
            if !self.active_episodes().is_empty() {
                lay.episodes_y = Some(y);
                y += EP_H + EP_META_TOP + EP_BLOCK_UNDER + SECTION_GAP;
            } else {
                y += SECTION_GAP;
            }
        }

        if !self.active_similar().is_empty() {
            lay.similar_y = Some(y);
            if lay.first_below == f32::MAX {
                lay.first_below = y;
            }
            y += SHELF_LABEL_H
                + CARD_H
                + card_row::under_band(self.similar_row.band_expand())
                + SECTION_GAP;
        }

        if !self.active_cast().is_empty() {
            lay.cast_y = Some(y);
            if lay.first_below == f32::MAX {
                lay.first_below = y;
            }
            y += SHELF_LABEL_H + RowStyle::CAST.h + CAST_UNDER_H + SECTION_GAP;
        }

        if !self.overview_text().is_empty() {
            lay.about_y = Some(y);
            if lay.first_below == f32::MAX {
                lay.first_below = y;
            }
            let card_h = self.about_card_rect(y, measure).h;
            y += ABOUT_CARD_Y + card_h + SECTION_GAP;
        }

        lay.total_h = y + MARGIN_Y;
        lay
    }

    fn about_card_rect(&self, top: f32, measure: &dyn Measure) -> Rect {
        let syn_w = ABOUT_CARD_W - 2.0 * ABOUT_CARD_PAD;
        let h = TextView::new(self.overview_text(), theme::size::CAPTION, theme::TEXT_HEADING)
            .with_measure(measure)
            .leading(30.0)
            .max_lines(6)
            .measure_h(syn_w)
            .max(30.0);
        Rect::new(
            MARGIN_X,
            top + ABOUT_CARD_Y,
            ABOUT_CARD_W,
            ABOUT_CARD_PAD + 92.0 + h + ABOUT_CARD_PAD,
        )
    }

    fn episode_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        card_row::tile_rect(
            index,
            MARGIN_X,
            EP_W + EP_GAP,
            self.episodes_row.scroll_x(),
            row_y - scroll_y,
            (EP_W, EP_H),
        )
    }

    fn cast_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        card_row::tile_rect(
            index,
            MARGIN_X,
            CAST_SLOT,
            self.cast_row.scroll_x(),
            row_y + SHELF_LABEL_H - scroll_y,
            (RowStyle::CAST.w, RowStyle::CAST.h),
        )
    }

    fn similar_rect(&self, index: usize, row_y: f32, scroll_y: f32) -> Rect {
        card_row::tile_rect(
            index,
            MARGIN_X,
            CARD_W + RowStyle::HOME.gap,
            self.similar_row.scroll_x(),
            row_y + SHELF_LABEL_H - scroll_y,
            (CARD_W, CARD_H),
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
        if self.sheet_open() {
            return;
        }
        if (ELEM_PLAY..=ELEM_REFRESH).contains(&elem) {
            self.scroll_target = 0.0;
            return;
        }
        let lay = self.section_layout(measure);
        let max_scroll = (lay.total_h - SCR_H).max(0.0);
        let target = if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&elem) {
            let idx = (elem - ELEM_SEASON_BASE) as usize;
            if let Some(r) = self.season_pill_rect(idx, 0.0, 0.0) {
                let lo = r.x + r.w + widgets::STRIP_ADVANCE - (SCR_W - MARGIN_X);
                let hi = r.x - widgets::STRIP_ADVANCE - MARGIN_X;
                self.tab_scroll_target = card_row::reveal(self.tab_scroll_target, lo, hi, f32::MAX);
            }
            lay.seasons_y.map(|y| y - TOP_MARGIN)
        } else if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&elem) {
            lay.seasons_y
                .or(lay.episodes_y)
                .map(|y| y - TOP_MARGIN)
        } else if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&elem) {
            lay.similar_y.map(|y| y - TOP_MARGIN)
        } else if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&elem) {
            lay.cast_y.map(|y| y - TOP_MARGIN)
        } else if elem == ELEM_ABOUT_CARD {
            lay.about_y.map(|y| y - TOP_MARGIN)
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
            format!("Online \u{b7} {}", truncate_chars(file_name, 56))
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

    fn activate<H: AppLike>(&mut self, elem: u32, fx: &mut Effects<'_, H>) {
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
                if self.releases.is_empty() && self.releases_rx.is_none() {
                    self.request_releases(fx);
                }
                self.open_sheet(SheetMode::Releases, ELEM_RELEASES, fx);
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
                    self.selected_episode = Some(ep.episode);
                    self.prepared = None;
                    self.request_releases(fx);
                    self.open_sheet(SheetMode::Releases, e, fx);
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
            e if (ELEM_SHEET_FILTER_BASE..ELEM_SHEET_FILTER_END).contains(&e) => {
                if let Some(flt) = ReleaseFilter::from_elem(e) {
                    self.filter = flt;
                    self.rebuild_filtered();
                    self.rebuild_sheet_table(false);
                    fx.invalidate(Provenance::Input);
                }
            }
            e if (ELEM_SHEET_ROW_BASE..ELEM_SHEET_ROW_END).contains(&e) => {
                let row_idx = (e - ELEM_SHEET_ROW_BASE) as usize;
                match self.sheet {
                    SheetMode::Releases => {
                        if let Some(&rel_idx) = self.filtered.get(row_idx) {
                            if let Some(rel) = self.releases.get(rel_idx).cloned() {
                                self.inspected_release = Some(rel_idx);
                                self.rebuild_sheet_table(true);
                                self.prepare_release(rel, fx);
                                fx.invalidate(Provenance::Input);
                            }
                        }
                    }
                    SheetMode::Files => {
                        if let Some((ref prep, ref decl)) = self.prepared {
                            if let Some(f) = prep.files.get(row_idx) {
                                let url = f.stream_url.clone();
                                let name = f.name.clone();
                                let d = decl.clone();
                                self.sheet = SheetMode::Closed;
                                self.launch_file(url, &name, d, fx);
                            }
                        }
                    }
                    SheetMode::Closed => {}
                }
            }
            _ => {}
        }
    }

    fn poll<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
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
                                format!("Раздач: {n} (живых: {live})")
                            } else {
                                format!("Раздач: {n}")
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
        let mut open_files = false;
        if let Some((_, rx)) = &self.prepare_rx {
            match rx.try_recv() {
                Ok(res) => {
                    let (decl, _) = self.prepare_rx.take().unwrap();
                    match res {
                        Ok(prep) => {
                            if prep.files.len() == 1 {
                                let f = &prep.files[0];
                                self.status_line = "Запуск плеера…".into();
                                self.sheet = SheetMode::Closed;
                                launch_now = Some((f.stream_url.clone(), f.name.clone(), decl));
                            } else if self.selected_episode.is_some()
                                && prep.recommended_file_id.is_some()
                            {
                                if let Some(f) = prep
                                    .files
                                    .iter()
                                    .find(|f| Some(f.id) == prep.recommended_file_id)
                                {
                                    self.status_line = "Запуск серии…".into();
                                    self.sheet = SheetMode::Closed;
                                    launch_now =
                                        Some((f.stream_url.clone(), f.name.clone(), decl));
                                } else {
                                    self.prepared = Some((prep, decl));
                                    open_files = true;
                                }
                            } else if !prep.files.is_empty() {
                                self.prepared = Some((prep, decl));
                                open_files = true;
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
            if open_files {
                self.open_sheet(SheetMode::Files, self.sheet_return_elem, fx);
            } else if self.sheet == SheetMode::Releases
                && self.sheet_table.n_rows() > 0
                && self.sheet_table.next_selectable(0, 0).is_some()
            {
                fx.seat(FocusTarget::Elem(
                    self.key(ELEM_SHEET_ROW_BASE + self.sheet_table.sel.max(0) as u32),
                ));
            }
            fx.invalidate(Provenance::Landing(fx.from()));
        }
        if let Some((url, name, decl)) = launch_now {
            self.launch_file(url, &name, decl, fx);
        }
    }

    fn sync_state(&mut self) {
        self.state.releases_count = self.releases.len() as u32;
        self.state.files_count = self
            .prepared
            .as_ref()
            .map(|(p, _)| p.files.len() as u32)
            .unwrap_or(0);
        self.state.busy = self.releases_rx.is_some()
            || self.prepare_rx.is_some()
            || self.watchlist_rx.is_some();
    }

    // ---- Drawing: Backdrop & Hero (`screens/detail/mod.rs` identical) ---------------------------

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
        let visible = hero_vis(self.scroll.pos);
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

    /// Exact `DetailScreen::draw_compact_title` fade rule (centered, fades out as first section
    /// moves past `TOP_MARGIN` — zero solid bar!).
    fn draw_compact_title(&self, p: Painter, lay: SectionLayout, hero_visible: f32) {
        if hero_visible >= 0.99 {
            return;
        }
        let alpha = compact_title_alpha(self.scroll.pos, lay.first_below, hero_visible);
        if alpha <= 0.01 {
            return;
        }
        let band = crate::ui::hero_logo::band_h(crate::ui::hero_logo::LogoRung::Compact);
        let title_c = cstr(self.card.display_title());
        Label::new(title_c.as_ptr(), theme::size::TITLE, theme::TEXT_PRIMARY)
            .bold()
            .h(HAlign::Center)
            .v(VAlign::Middle)
            .draw(
                p.alpha(alpha),
                Rect::new(
                    MARGIN_X,
                    detail_layout::COMPACT_TITLE_BOT - band,
                    SCR_W - 2.0 * MARGIN_X,
                    band,
                ),
            );
    }

    fn draw_hero<H: AppLike>(&self, p: Painter, f: &mut DrawFrame<'_, '_, H>) {
        let visible = hero_vis(self.scroll.pos);
        if visible <= 0.01 {
            return;
        }
        let hp = p.alpha(visible).translate(0.0, -self.scroll.pos);
        let measure = f.measure;
        let chain = self.hero_chain(measure);

        // 1. Hero display title (anchored above TITLE_BOTTOM)
        let title_view =
            TextView::new(self.card.display_title(), theme::size::HERO, theme::TEXT_PRIMARY)
                .bold()
                .with_measure(measure)
                .leading(82.0)
                .max_lines(2);
        let title_h = title_view.measure_h(HERO_TEXT_W).max(76.0);
        title_view.draw(
            hp,
            Rect::new(
                MARGIN_X,
                (TITLE_BOTTOM - title_h).max(MARGIN_Y + 12.0),
                HERO_TEXT_W,
                0.0,
            ),
        );

        // 2. Identity line (matching `DetailScreen::draw_identity_line` exact typography & badges)
        let mut meta_parts: Vec<&str> = Vec::new();
        meta_parts.push(match self.card.kind {
            OnlineKind::Movie => "Фильм",
            OnlineKind::Series => "Сериал",
        });
        if let Some(ref d) = self.details {
            meta_parts.extend(d.genres.iter().take(2).map(String::as_str));
        }
        let mut x = MARGIN_X
            + widgets::dotted_run(
                hp,
                &meta_parts,
                MARGIN_X,
                chain.meta_y,
                theme::size::BODY,
                theme::TEXT_SECONDARY,
                space::SM,
            );
        if x > MARGIN_X {
            x += space::SM;
        }
        let (cap_top, cap_base) = nj_gfx::text::text_cap_band(theme::size::BODY, 0);
        let cy = chain.meta_y + (cap_top + cap_base) * 0.5;
        if let Some(best) = self.best_release() {
            if let Some(q) = best.quality_badge() {
                x += widgets::badge(hp, x, cy, q, None, BadgeStyle::Filled, measure) + space::XS;
            }
            let hdr = best.hdr_badge();
            if !hdr.is_empty() {
                x += widgets::keyline_chip(hp, x, cy, &hdr, theme::TEXT_SECONDARY, measure)
                    + space::XS;
            }
            if let Some(src) = best.source_badge() {
                x += widgets::keyline_chip(hp, x, cy, src, theme::TEXT_SECONDARY, measure)
                    + space::XS;
            }
        }
        if self.has_jellyfin_local() {
            let _ = widgets::keyline_chip(hp, x, cy, "На диске", theme::TEXT_SECONDARY, measure);
        }

        // 3. Ratings row (matching `DetailScreen::draw_ratings`)
        if self.has_ratings() {
            let (rt_top, rt_base) = nj_gfx::text::text_cap_band(theme::size::LABEL, 1);
            let rcy = chain.ratings_y + (rt_top + rt_base) * 0.5;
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
                    &[
                        (Icon::Tomato, theme::RATING_CERTIFIED),
                        (Icon::TomatoCalyx, theme::RATING_LEAF),
                    ]
                } else if rt >= 60 {
                    &[
                        (Icon::Tomato, theme::RATING_FRESH),
                        (Icon::TomatoCalyx, theme::RATING_LEAF),
                    ]
                } else {
                    &[
                        (Icon::TomatoHollow, theme::RATING_MUTED),
                        (Icon::TomatoCalyx, theme::RATING_MUTED),
                    ]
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

        // 4. Synopsis (`hero_synopsis` identical to DetailScreen)
        let overview = self.overview_text();
        if !overview.is_empty() {
            hero_synopsis(overview, self.tagline_text())
                .with_measure(measure)
                .draw(hp, Rect::new(MARGIN_X, chain.syn_y, HERO_TEXT_W, 0.0));
        }

        // 5. Quiet Facts line (exact `DetailScreen` `FACTS_INK` dotted style!)
        let mut fact_parts: Vec<String> = Vec::new();
        if let Some(y) = self.card.year {
            fact_parts.push(y.to_string());
        }
        if let Some(rt) = self.details.as_ref().and_then(|d| d.runtime) {
            let s = fmt_runtime(rt);
            if !s.is_empty() {
                fact_parts.push(s);
            }
        } else if self.card.kind == OnlineKind::Series && !self.seasons.is_empty() {
            fact_parts.push(format!("Сезонов: {}", self.seasons.len()));
        }
        let mut fx_x = MARGIN_X;
        if self.prepare_rx.is_some() || self.releases_rx.is_some() {
            let (ct, cb) = nj_gfx::text::text_cap_band(theme::size::CAPTION, 0);
            let fcy = chain.facts_y + (ct + cb) * 0.5;
            Spinner::leading(fx_x, fcy)
                .phase(f.cx.tick.ms)
                .tint(theme::TEXT_SECONDARY)
                .draw(&Env::inert(), hp);
            fx_x += Spinner::inline_gutter();
            let sc = cstr(&self.status_line);
            hp.text(
                sc.as_ptr(),
                fx_x,
                chain.facts_y,
                theme::size::CAPTION,
                detail_layout::FACTS_INK,
                0,
                0,
            );
        } else {
            if let Some(best) = self.best_release() {
                let sz = best.size_label();
                if !sz.is_empty() {
                    fact_parts.push(sz);
                }
                let (tv_lbl, _) = best.tv_badge();
                fact_parts.push(if tv_lbl == "TV OK" {
                    "Direct Play".to_owned()
                } else {
                    format!("Direct Play ({tv_lbl})")
                });
            } else if !self.status_line.is_empty() {
                fact_parts.push(self.status_line.clone());
            }
            let refs: Vec<&str> = fact_parts.iter().map(String::as_str).collect();
            let _ = widgets::dotted_run(
                hp,
                &refs,
                MARGIN_X,
                chain.facts_y,
                theme::size::CAPTION,
                detail_layout::FACTS_INK,
                space::SM,
            );
        }

        // 6. Right-hand People column (EXACT `screens/detail/hero.rs::draw_people`: RIGHT-ALIGNED!)
        let cast = self.active_cast();
        if !cast.is_empty() {
            let names = cast
                .iter()
                .take(3)
                .map(|c| c.name.replace(' ', "\u{a0}"))
                .collect::<Vec<_>>()
                .join(", ");
            let px = SCR_W - MARGIN_X - PEOPLE_W;
            let bottom = chain.btn_y + CTRL_H;
            let view = TextView::new(&names, theme::size::CAPTION, detail_layout::PEOPLE_INK)
                .with_measure(measure)
                .leading(PEOPLE_LEAD)
                .max_lines(2)
                .h(HAlign::Right)
                .lead_quiet("В ролях", theme::TEXT_TERTIARY);
            let h = view.measure_h(PEOPLE_W);
            view.draw(hp, Rect::new(px, bottom - h, PEOPLE_W, 0.0));
        }

        // 7. Hero action row (live `ControlPalette::ambient`, `CtlPop` springs, unfurling discs!)
        let focused_elem = if self.sheet_open() {
            None
        } else {
            f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem)
        };
        let btns = self.hero_buttons(measure);
        let row_w = btns
            .last()
            .map(|b| b.5.x + b.5.w - MARGIN_X)
            .unwrap_or(400.0);
        let may_read = !hp.is_recording() && visible >= 0.99 && !self.sheet_open();
        let palette = nj_gfx::gfx::sample_control_ground(
            [MARGIN_X, chain.btn_y - self.scroll.pos, row_w, CTRL_H],
            may_read,
        )
        .map(ControlPalette::ambient)
        .unwrap_or_default();
        let env = Env::inert();
        for (idx, (elem, label, icon, trailing, verb, rect)) in btns.into_iter().enumerate() {
            let is_focused = focused_elem == Some(elem);
            let scale = self.ctl_pop.scale_with(idx, f.press.scale);
            if let Some((slot, vlabel)) = verb {
                let mut cb = CircleButton::new(c"".as_ptr())
                    .frame(rect)
                    .focused(is_focused)
                    .ground(ControlGround::Keyed)
                    .palette(palette)
                    .scale(scale)
                    .label(vlabel.as_ptr(), self.disc_unfurl[slot].pos.clamp(0.0, 1.0));
                if let Some(ic) = icon {
                    cb = cb.icon(ic);
                }
                cb.draw(&env, hp);
            } else {
                let lc = cstr(&label);
                let mut b = Button::new(lc.as_ptr(), theme::size::BODY, rect)
                    .focused(is_focused)
                    .ground(ControlGround::Keyed)
                    .palette(palette)
                    .scale(scale);
                if let Some(ic) = icon {
                    b = b.icon(ic);
                }
                if let Some(tr) = trailing {
                    b = b.trailing_icon(tr);
                }
                b.draw(&env, hp);
            }
            if f.records_stops() && !self.sheet_open() {
                let sr = Rect::new(rect.x, rect.y - self.scroll.pos, rect.w, rect.h);
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect: sr,
                        rest_rect: sr,
                        clip: Rect::FULL,
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    // ---- Drawing: Seasons (`detail/season.rs`) & Episodes (`detail/episodes.rs`) ----------------

    fn draw_seasons_and_episodes<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(seasons_y) = lay.seasons_y else {
            return;
        };
        let focused_elem = if self.sheet_open() {
            None
        } else {
            f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem)
        };
        let sy = seasons_y - self.scroll.pos;
        if on_axis(sy, CTRL_H, SCR_H, 40.0) && !self.season_lays.is_empty() {
            widgets::draw_strip(
                p.translate(0.0, sy),
                &self.season_tabs,
                &self.season_lays,
                0.0,
                CTRL_H,
                self.tab_scroll.pos,
                TabGround::Plated {
                    pop: self.season_pop.scale(0),
                },
            );
            if f.records_stops() && !self.sheet_open() {
                for i in 0..self.season_lays.len() {
                    if let Some(rect) = self.season_pill_rect(i, sy, self.tab_scroll.pos) {
                        f.stop(
                            p,
                            Stop {
                                key: self.key(ELEM_SEASON_BASE + i as u32),
                                rect,
                                rest_rect: rect,
                                clip: Rect::FULL,
                                hover: Hover::Focus,
                                activate: Activate::Press,
                            },
                        );
                    }
                }
            }
        }

        let Some(ep_y) = lay.episodes_y else {
            return;
        };
        let eps = self.active_episodes();
        let row_y = ep_y - self.scroll.pos;
        if !on_axis(row_y, EP_H + EP_META_TOP + EP_BLOCK_UNDER, SCR_H, 60.0) {
            return;
        }
        let srv = crate::online::server_id().raw();
        let focused_ep = focused_elem
            .and_then(|e| e.checked_sub(ELEM_EPISODE_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < eps.len());
        let cap_top = nj_gfx::text::text_cap_band(theme::size::CAPTION, 0).0;

        for (i, ep) in eps.iter().enumerate() {
            let elem = ELEM_EPISODE_BASE + i as u32;
            let rest = self.episode_rect(i, ep_y, self.scroll.pos);
            let is_focused = focused_ep == Some(i);
            let scale = self.episodes_row.scale(i);
            let pop = widgets::pop_factor(scale, theme::EP_CARD_FOCUS_SCALE);
            let focused_here = is_focused || pop > 0.0;
            let card = Rect::new(rest.x, rest.y - theme::EP_CARD_FOCUS_LIFT * pop, EP_W, EP_H);
            let drawn = if focused_here { card.scaled(scale) } else { card };

            if on_axis(drawn.x, drawn.w, SCR_W, 40.0) {
                let still_key = if !ep.still.is_empty() {
                    ep.still.as_str()
                } else {
                    self.backdrop_path()
                };
                // 1. Native peaked 16:9 episode still + bottom scrim + still_line (`detail/episodes.rs`)
                widgets::draw_card_peaked(
                    p,
                    card,
                    srv,
                    still_key,
                    (640, 360),
                    EP_CARD_RADIUS,
                    focused_here,
                    scale,
                    theme::EP_CARD_FOCUS_SCALE,
                );
                widgets::art_scrim(
                    p,
                    drawn,
                    EP_CARD_RADIUS,
                    widgets::STILL_SCRIM_H_1,
                    widgets::STILL_SCRIM_A,
                );
                let rt_lbl = ep.runtime.map(fmt_runtime).unwrap_or_default();
                let mark = if ep.have {
                    PosterMark::Watched
                } else {
                    PosterMark::None
                };
                if !rt_lbl.is_empty() || ep.have {
                    widgets::still_line(
                        p,
                        drawn,
                        mark,
                        "",
                        &rt_lbl,
                        !rt_lbl.is_empty(),
                        false,
                        f.measure,
                    );
                }

                // 2. Native frosted `text_lift` platter under the still!
                let text_top = rest.y + EP_H + EP_META_TOP;
                let text_x = rest.x + EP_PLATTER_PAD;
                let title_str = if ep.title.is_empty() {
                    format!("Эпизод {}", ep.episode)
                } else {
                    ep.title.clone()
                };
                let title_view = TextView::new(&title_str, theme::size::BODY, theme::EP_TITLE_INK)
                    .bold()
                    .with_measure(f.measure)
                    .leading(EP_TITLE_LEAD)
                    .max_lines(2);
                let title_h = title_view.measure_h(EP_TEXT_W).max(EP_TITLE_LEAD);
                let summary_y = EP_TITLE_DY + title_h + space::SM;
                let summary_h = if ep.overview.is_empty() {
                    0.0
                } else {
                    TextView::new(&ep.overview, theme::size::CAPTION, theme::EP_SUMMARY_INK)
                        .with_measure(f.measure)
                        .leading(EP_SUMMARY_LEAD)
                        .max_lines(3)
                        .measure_h(EP_TEXT_W)
                };
                let date_y = summary_y + summary_h + space::SM;
                let content_h = date_y + theme::size::MICRO as f32 - cap_top;

                let labels = |p: Painter| {
                    let kicker = cstr(&format!("ЭПИЗОД {}", ep.episode));
                    p.text(
                        kicker.as_ptr(),
                        text_x,
                        text_top,
                        theme::size::CAPTION,
                        theme::EP_META_INK,
                        0,
                        1,
                    );
                    title_view.draw(p, Rect::new(text_x, text_top + EP_TITLE_DY, EP_TEXT_W, 0.0));
                    if !ep.overview.is_empty() {
                        TextView::new(&ep.overview, theme::size::CAPTION, theme::EP_SUMMARY_INK)
                            .with_measure(f.measure)
                            .leading(EP_SUMMARY_LEAD)
                            .max_lines(3)
                            .draw(p, Rect::new(text_x, text_top + summary_y, EP_TEXT_W, 0.0));
                    }
                    let mut dx = text_x;
                    if !ep.air_date.is_empty() {
                        let dc = cstr(&ep.air_date);
                        dx += p.text(
                            dc.as_ptr(),
                            dx,
                            text_top + date_y,
                            theme::size::MICRO,
                            theme::EP_META_INK,
                            0,
                            0,
                        ) + space::SM;
                    }
                    if ep.have {
                        let (t, b) = nj_gfx::text::text_cap_band(theme::size::MICRO, 0);
                        let _ = widgets::keyline_chip(
                            p,
                            dx,
                            text_top + date_y + (t + b) * 0.5,
                            "На диске",
                            theme::EP_META_INK,
                            f.measure,
                        );
                    }
                };

                if pop > 0.0 {
                    let platter = Rect::new(
                        rest.x,
                        text_top + cap_top - EP_PLATTER_PAD,
                        EP_W,
                        content_h + 2.0 * EP_PLATTER_PAD,
                    );
                    let rest_lift = TextLift::new();
                    text_lift::draw(p, platter, EP_CARD_RADIUS, &rest_lift, pop, TOP_CENTRE, labels);
                } else {
                    labels(p);
                }
            }
            if f.records_stops() && !self.sheet_open() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(elem),
                        rect: drawn,
                        rest_rect: rest,
                        clip: Rect::FULL,
                        hover: Hover::Focus,
                        activate: Activate::Press,
                    },
                );
            }
        }
    }

    // ---- Drawing: Similar (`detail/related.rs`), Cast (`detail/cast.rs`), About (`detail/about.rs`)

    fn draw_similar<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(sim_y) = lay.similar_y else {
            return;
        };
        let items = self.active_similar();
        let top = sim_y - self.scroll.pos;
        if !on_axis(top, SHELF_LABEL_H + CARD_H + 120.0, SCR_H, 60.0) {
            return;
        }
        let hc = cstr("Похожие");
        p.text(
            hc.as_ptr(),
            MARGIN_X,
            top - self.similar_row.lift(),
            theme::size::HEADLINE,
            theme::TEXT_HEADING,
            0,
            1,
        );
        let focused_elem = if self.sheet_open() {
            None
        } else {
            f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem)
        };
        let focused_idx = focused_elem
            .and_then(|e| e.checked_sub(ELEM_SIMILAR_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < items.len());
        let srv = crate::online::server_id().raw();

        for i in (0..items.len()).filter(|i| Some(*i) != focused_idx) {
            self.draw_similar_tile(p, i, &items[i], sim_y, srv, false, f);
        }
        if let Some(i) = focused_idx {
            self.draw_similar_tile(p, i, &items[i], sim_y, srv, true, f);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_similar_tile<H: AppLike>(
        &self,
        p: Painter,
        i: usize,
        card: &OnlineCard,
        sim_y: f32,
        srv: u16,
        focused: bool,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let rest = self.similar_rect(i, sim_y, self.scroll.pos);
        let press = if focused && f.press.scale > 0.0 {
            f.press.scale
        } else {
            1.0
        };
        let scale = self.similar_row.scale(i) * press;
        let rect = rest.scaled(scale);
        if on_axis(rect.x, rect.w, SCR_W, 64.0) {
            let art = Art::Poster(Some(card_facts(card, srv)));
            if focused {
                let mut sub = Vec::new();
                if let Some(y) = card.year {
                    sub.push(y.to_string());
                }
                if card.rating > 0.0 {
                    sub.push(format!("{:.1}", card.rating));
                }
                let sub_s = sub.join(" \u{b7} ");
                let label = TileLabel {
                    title: Some(cstr(card.display_title())),
                    caption: (!sub_s.is_empty()).then(|| cstr(&sub_s)),
                    ..Default::default()
                }
                .revealed(self.similar_row.band_reveal())
                .settling(
                    self.similar_row
                        .settle_lag(self.active_similar().len(), i, &RowStyle::HOME),
                );
                card_row::draw_focused(p, art, rect, scale, &RowStyle::HOME, None, &label, f.measure);
            } else {
                card_row::draw_tile(p, art, rect, scale, &RowStyle::HOME, None);
            }
        }
        if f.records_stops() && !self.sheet_open() {
            f.stop(
                p,
                Stop {
                    key: self.key(ELEM_SIMILAR_BASE + i as u32),
                    rect,
                    rest_rect: rest.scaled(RowStyle::HOME.focus_scale),
                    clip: Rect::FULL,
                    hover: Hover::Focus,
                    activate: Activate::Press,
                },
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
        let top = cast_y - self.scroll.pos;
        if !on_axis(top, SHELF_LABEL_H + RowStyle::CAST.h + CAST_UNDER_H, SCR_H, 60.0) {
            return;
        }
        let hc = cstr("В ролях");
        p.text(
            hc.as_ptr(),
            MARGIN_X,
            top - self.cast_row.lift(),
            theme::size::HEADLINE,
            theme::TEXT_HEADING,
            0,
            1,
        );
        let focused_elem = if self.sheet_open() {
            None
        } else {
            f.cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem)
        };
        let focused_idx = focused_elem
            .and_then(|e| e.checked_sub(ELEM_CAST_BASE))
            .map(|i| i as usize)
            .filter(|&i| i < cast.len());
        let srv = crate::online::server_id().raw();
        let row_y = top + SHELF_LABEL_H;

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
            |i| {
                cast.get(i)
                    .map(|c| Art::Person {
                        sid: srv,
                        key: c.profile.as_str(),
                        res: (300, 300),
                    })
                    .unwrap_or(Art::Person {
                        sid: srv,
                        key: "",
                        res: (300, 300),
                    })
            },
            |_| None,
            |_| TileLabel::default(),
            |p, i, x, is_focused| {
                let Some(c) = cast.get(i) else { return };
                let drop = if is_focused {
                    (RowStyle::CAST.h * (self.cast_row.scale(i) - 1.0) * 0.5).max(0.0)
                } else {
                    0.0
                };
                let budget = CAST_SLOT - space::SM;
                let left = (x + RowStyle::CAST.w * 0.5) - budget * 0.5;
                let ny = row_y + RowStyle::CAST.h + CAST_NAME_GAP + drop;
                let elided = nj_gfx::text::elide_by(&c.name, budget, false, |t| {
                    f.measure.width_str(t, theme::size::LABEL, is_focused)
                });
                let nc = cstr(&elided);
                let mut lbl = Label::new(
                    nc.as_ptr(),
                    theme::size::LABEL,
                    if is_focused {
                        theme::TEXT_PRIMARY
                    } else {
                        theme::TEXT_SECONDARY
                    },
                )
                .h(HAlign::Center)
                .v(VAlign::CapTop);
                if is_focused {
                    lbl = lbl.bold();
                }
                lbl.draw(p, Rect::new(left, ny, budget, theme::size::LABEL as f32 + space::XS));
                if !c.character.is_empty() {
                    TextView::new(&c.character, theme::size::CAPTION, theme::TEXT_TERTIARY)
                        .with_measure(f.measure)
                        .h(HAlign::Center)
                        .leading(CAST_ROLE_LEAD)
                        .max_lines(2)
                        .break_long_words()
                        .draw(
                            p,
                            Rect::new(
                                left,
                                ny + f.measure.cap_h(theme::size::LABEL) + space::XS,
                                budget,
                                CAST_ROLE_LEAD * 2.0,
                            ),
                        );
                }
            },
            f.measure,
        );

        if f.records_stops() && !self.sheet_open() {
            for i in 0..cast.len() {
                let rect = self.cast_rect(i, cast_y, self.scroll.pos);
                if on_axis(rect.x, rect.w, SCR_W, 40.0) {
                    f.stop(
                        p,
                        Stop {
                            key: self.key(ELEM_CAST_BASE + i as u32),
                            rect,
                            rest_rect: rect,
                            clip: Rect::FULL,
                            hover: Hover::Focus,
                            activate: Activate::Press,
                        },
                    );
                }
            }
        }
    }

    fn draw_about<H: AppLike>(
        &self,
        p: Painter,
        lay: SectionLayout,
        f: &mut DrawFrame<'_, '_, H>,
    ) {
        let Some(about_y) = lay.about_y else {
            return;
        };
        let top = about_y - self.scroll.pos;
        let card = self.about_card_rect(top, f.measure);
        if !on_axis(top, ABOUT_CARD_Y + card.h, SCR_H, 60.0) {
            return;
        }
        let heading = match self.card.kind {
            OnlineKind::Movie => "О фильме",
            OnlineKind::Series => "О сериале",
        };
        let hc = cstr(heading);
        p.text(
            hc.as_ptr(),
            MARGIN_X,
            top,
            theme::size::HEADLINE,
            theme::TEXT_PRIMARY,
            0,
            1,
        );

        text_lift::draw_focused(p, card, ABOUT_LIFT_RAD, &self.about_lift, CENTRE, |p| {
            let ix = card.x + ABOUT_CARD_PAD;
            let iw = card.w - 2.0 * ABOUT_CARD_PAD;
            let elided = nj_gfx::text::elide_by(self.card.display_title(), iw, false, |t| {
                f.measure.width_str(t, theme::size::HEADLINE, true)
            });
            let tc = cstr(&elided);
            p.text(
                tc.as_ptr(),
                ix,
                card.y + ABOUT_CARD_PAD,
                theme::size::HEADLINE,
                theme::TEXT_PRIMARY,
                0,
                1,
            );
            if let Some(ref d) = self.details {
                if !d.genres.is_empty() {
                    let gc = cstr(&d.genres.join(" \u{b7} "));
                    p.text(
                        gc.as_ptr(),
                        ix,
                        card.y + ABOUT_CARD_PAD + 44.0,
                        theme::size::CAPTION,
                        theme::TEXT_TERTIARY,
                        0,
                        0,
                    );
                }
            }
            TextView::new(self.overview_text(), theme::size::CAPTION, theme::TEXT_HEADING)
                .with_measure(f.measure)
                .leading(30.0)
                .max_lines(6)
                .draw(p, Rect::new(ix, card.y + ABOUT_CARD_PAD + 84.0, iw, 0.0));
        });

        // Information column right of the About card (matching `detail/about.rs` voice)
        let info_x = MARGIN_X + ABOUT_CARD_W + 84.0;
        let mut iy = card.y + 8.0;
        let ih = cstr("Информация");
        p.text(
            ih.as_ptr(),
            info_x,
            iy,
            theme::size::BODY,
            theme::TEXT_PRIMARY,
            0,
            1,
        );
        iy += 48.0;
        let mut rows: Vec<(&str, String)> = Vec::new();
        if let Some(y) = self.card.year {
            rows.push(("Год выхода", y.to_string()));
        }
        if let Some(rt) = self.details.as_ref().and_then(|d| d.runtime) {
            let s = fmt_runtime(rt);
            if !s.is_empty() {
                rows.push(("Хронометраж", s));
            }
        }
        if let Some(ref d) = self.details {
            if !d.status.is_empty() {
                rows.push(("Статус", d.status.clone()));
            }
        }
        if !self.releases.is_empty() {
            let live = self.releases.iter().filter(|r| r.is_live()).count();
            rows.push((
                "Раздачи Videolibarr",
                format!("{} (живых: {live})", self.releases.len()),
            ));
        }
        for (k, v) in rows {
            let kc = cstr(k);
            let vc = cstr(&v);
            p.text(
                kc.as_ptr(),
                info_x,
                iy,
                theme::size::CAPTION,
                theme::TEXT_TERTIARY,
                0,
                0,
            );
            p.text(
                vc.as_ptr(),
                info_x,
                iy + 26.0,
                theme::size::LABEL,
                theme::TEXT_HEADING,
                0,
                0,
            );
            iy += 68.0;
        }

        if f.records_stops() && !self.sheet_open() {
            f.stop(
                p,
                Stop {
                    key: self.key(ELEM_ABOUT_CARD),
                    rect: card,
                    rest_rect: card,
                    clip: Rect::FULL,
                    hover: Hover::Focus,
                    activate: Activate::Press,
                },
            );
        }
    }

    // ---- Drawing: Frosted Native Jelly TableView Sheet (VersionsScreen-identical!) --------------

    fn draw_sheet<H: AppLike>(&self, f: &mut DrawFrame<'_, '_, H>, base_p: Painter) {
        let appear = self.sheet_appear.pos.clamp(0.0, 1.0);
        if appear <= 0.01 {
            return;
        }
        // Native dim scrim over the detail page
        let dim = theme::scrim(theme::underlay::DIM_PANEL * appear);
        base_p.rect(Rect::FULL, 0.0, dim, dim, 0.0);

        let panel = self.sheet_panel_rect();
        let table_r = self.sheet_table_rect(panel);
        let p = base_p
            .alpha(appear)
            .translate(0.0, Popover::RISE * (1.0 - appear));

        // Frosted panel ground (exact `VersionsScreen` surface!)
        widgets::panel_ground(p, panel, SHEET_RAD, f.underlay);

        // Header line
        let title_str = match self.sheet {
            SheetMode::Files => {
                let n = self.prepared.as_ref().map_or(0, |(pr, _)| pr.files.len());
                format!("Файлы раздачи ({n})")
            }
            _ => match (self.active_season_num(), self.selected_episode) {
                (Some(s), Some(e)) => format!("Раздачи \u{b7} S{s:02}E{e:02}"),
                (Some(s), None) => format!("Раздачи \u{b7} Сезон {s}"),
                _ => "Раздачи".to_owned(),
            },
        };
        let tc = cstr(&title_str);
        p.text(
            tc.as_ptr(),
            panel.x + CONTENT_X,
            panel.y + 22.0,
            theme::size::HEADLINE,
            theme::TEXT_PRIMARY,
            0,
            1,
        );

        // Right-aligned quiet header summary
        let right_summary = if self.releases_rx.is_some() {
            "Поиск на трекерах…".to_owned()
        } else if self.sheet == SheetMode::Releases && !self.releases.is_empty() {
            let live = self.releases.iter().filter(|r| r.is_live()).count();
            format!("{} раздач \u{b7} живых {}", self.filtered.len(), live)
        } else {
            String::new()
        };
        if !right_summary.is_empty() {
            let rc = cstr(&right_summary);
            p.text(
                rc.as_ptr(),
                panel.x + panel.w - CONTENT_X,
                panel.y + 28.0,
                theme::size::CAPTION,
                theme::TEXT_TERTIARY,
                2,
                0,
            );
        }

        // Plated TabStrip filter bar (Releases mode when multiple filters apply)
        if self.sheet == SheetMode::Releases && !self.sheet_filter_lays.is_empty() {
            let fy = panel.y + SHEET_HEADER_H;
            widgets::draw_strip(
                p,
                &self.sheet_filter_tabs,
                &self.sheet_filter_lays,
                fy,
                46.0,
                0.0,
                TabGround::Plated {
                    pop: self.sheet_filter_pop.scale(0),
                },
            );
            if f.records_stops() && self.sheet_open() {
                for (i, (flt, _)) in self.sheet_filters.iter().enumerate() {
                    if let Some(lay) = self.sheet_filter_lays.get(i) {
                        let r = widgets::strip_pill_rect(lay, fy, 46.0);
                        f.stop(
                            base_p.alpha(appear),
                            Stop {
                                key: self.key(flt.elem()),
                                rect: r,
                                rest_rect: r,
                                clip: panel,
                                hover: Hover::Focus,
                                activate: Activate::Immediate,
                            },
                        );
                    }
                }
            }
        }

        // Native Jelly TableView (sliding white focus pill, checkmarks, 2-line rows, badges!)
        self.sheet_table.draw(p, table_r, f.measure);

        if f.records_stops() && self.sheet_open() {
            let entry = self.entry;
            let hit_p = base_p.alpha(appear);
            self.sheet_table.visible_row_frames(table_r, |idx, rect| {
                f.stop(
                    hit_p,
                    Stop {
                        key: FocusKey {
                            entry,
                            elem: ELEM_SHEET_ROW_BASE + idx as u32,
                        },
                        rect,
                        rest_rect: rect,
                        clip: table_r,
                        hover: Hover::Focus,
                        activate: Activate::Immediate,
                    },
                );
            });
        }

        // Footer hairline + full torrent title & LG TV verdict of the highlighted row
        let footer_top = table_r.y + table_r.h;
        if panel.y + panel.h - footer_top >= 40.0 {
            p.rect(
                Rect::new(panel.x + CONTENT_X, footer_top, panel.w - 2.0 * CONTENT_X, 1.0),
                0.0,
                theme::HAIRLINE,
                theme::HAIRLINE,
                0.0,
            );
            if self.prepare_rx.is_some() {
                let fy = footer_top + 30.0;
                Spinner::leading(panel.x + CONTENT_X, fy + 10.0)
                    .phase(f.cx.tick.ms)
                    .tint(theme::TEXT_PRIMARY)
                    .draw(&Env::inert(), p);
                let sc = cstr(&self.status_line);
                p.text(
                    sc.as_ptr(),
                    panel.x + CONTENT_X + Spinner::inline_gutter(),
                    fy,
                    theme::size::LABEL,
                    theme::TEXT_PRIMARY,
                    0,
                    0,
                );
            } else if self.sheet == SheetMode::Releases {
                let hl_rel = usize::try_from(self.sheet_table.sel)
                    .ok()
                    .and_then(|pos| self.filtered.get(pos))
                    .and_then(|&ri| self.releases.get(ri));
                if let Some(rel) = hl_rel {
                    let full_title = nj_gfx::text::elide_by(
                        &rel.title,
                        panel.w - 2.0 * CONTENT_X,
                        false,
                        |t| f.measure.width_str(t, theme::size::CAPTION, false),
                    );
                    let ftc = cstr(&full_title);
                    p.text(
                        ftc.as_ptr(),
                        panel.x + CONTENT_X,
                        footer_top + 16.0,
                        theme::size::CAPTION,
                        theme::TEXT_SECONDARY,
                        0,
                        0,
                    );

                    // Second footer line: LG TV verdict (right) + matched Custom Formats (left, elided to never collide)
                    let verdict = rel.tv_warning_summary().unwrap_or_else(|| {
                        let decl = rel.playback_decl();
                        if decl.dovi_profile > 0 {
                            format!("LG TV: Direct Play (Dolby Vision P{})", decl.dovi_profile)
                        } else {
                            "LG TV: Direct Play".to_owned()
                        }
                    });
                    let (_, tone) = rel.tv_badge();
                    let vcol = match tone {
                        TvBadgeTone::Ok => theme::DIAG_LINK_SUSTAINS,
                        TvBadgeTone::Warn => theme::CAUTION,
                        TvBadgeTone::Danger => theme::DANGER,
                    };
                    let verdict_w = f.measure.width_str(&verdict, theme::size::MICRO, true);
                    let vc = cstr(&verdict);
                    p.text(
                        vc.as_ptr(),
                        panel.x + panel.w - CONTENT_X,
                        footer_top + 48.0,
                        theme::size::MICRO,
                        vcol,
                        2,
                        1,
                    );

                    let left_meta = if !rel.matched_formats.is_empty() {
                        let joined: Vec<&str> =
                            rel.matched_formats.iter().take(5).map(String::as_str).collect();
                        joined.join(" \u{b7} ")
                    } else {
                        rel.codec_summary()
                    };
                    let avail_w = (panel.w - 2.0 * CONTENT_X - verdict_w - space::LG).max(0.0);
                    if !left_meta.is_empty() && avail_w > 40.0 {
                        let elided_meta = nj_gfx::text::elide_by(&left_meta, avail_w, false, |t| {
                            f.measure.width_str(t, theme::size::MICRO, false)
                        });
                        let lmc = cstr(&elided_meta);
                        p.text(
                            lmc.as_ptr(),
                            panel.x + CONTENT_X,
                            footer_top + 48.0,
                            theme::size::MICRO,
                            theme::TEXT_TERTIARY,
                            0,
                            0,
                        );
                    }
                }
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
            }
            ScreenEvent::Tick(t) => {
                let dt = t.dt();
                self.poll(fx);
                self.ensure_season_lays(cx.measure);
                self.ensure_sheet_filter_lays(cx.measure);

                let cur_elem = cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);

                // Sheet appear spring & TableView springs
                let appear_target = if self.sheet_open() { 1.0 } else { 0.0 };
                self.sheet_appear.step(appear_target, K_APPEAR, dt);
                if (self.sheet_appear.pos - appear_target).abs() > 0.002 {
                    fx.note(PresentEvent::Motion);
                }

                if self.sheet_open() {
                    let on_filter = cur_elem
                        .and_then(ReleaseFilter::from_elem)
                        .and_then(|f| self.sheet_filters.iter().position(|(x, _)| *x == f));
                    self.sheet_table.list_focused = on_filter.is_none();
                    if let Some(row_i) = cur_elem.and_then(|e| e.checked_sub(ELEM_SHEET_ROW_BASE)) {
                        self.sheet_table.sel = row_i as i32;
                    }
                    let panel = self.sheet_panel_rect();
                    let table_r = self.sheet_table_rect(panel);
                    self.sheet_table.update(dt, table_r.h);

                    if !self.sheet_filter_lays.is_empty() {
                        let sel_i = self
                            .sheet_filters
                            .iter()
                            .position(|(f, _)| *f == self.filter)
                            .map(|i| i as i32)
                            .unwrap_or(0);
                        let foc_i = on_filter.map(|i| i as i32).unwrap_or(-1);
                        self.sheet_filter_tabs.update(
                            sel_i,
                            foc_i,
                            |i| widgets::strip_span(&self.sheet_filter_lays, i, 46.0),
                            SelMark::Lands,
                            dt,
                        );
                        self.sheet_filter_pop.step(on_filter.map(|_| 0), dt);
                    }
                } else {
                    // Hero button pops & unfurling discs (matching DetailScreen)
                    let btns = self.hero_buttons(cx.measure);
                    let hero_foc = cur_elem.and_then(|e| btns.iter().position(|b| b.0 == e));
                    self.ctl_pop.step(hero_foc, dt);
                    let open_slot = if self.pointer_focus {
                        None
                    } else {
                        cur_elem.and_then(|e| self.disc_verb(e)).map(|(slot, _)| slot)
                    };
                    for (slot, sp) in self.disc_unfurl.iter_mut().enumerate() {
                        let target = if open_slot == Some(slot) { 1.0 } else { 0.0 };
                        sp.step(target, K_UNFURL, dt);
                    }

                    // Season TabStrip springs
                    let s_foc = cur_elem
                        .and_then(|e| e.checked_sub(ELEM_SEASON_BASE))
                        .map(|i| i as i32)
                        .filter(|&i| (i as usize) < self.seasons.len())
                        .unwrap_or(-1);
                    if !self.season_lays.is_empty() {
                        self.season_tabs.update(
                            self.selected_season.map(|i| i as i32).unwrap_or(0),
                            s_foc,
                            |i| widgets::strip_span(&self.season_lays, i, CTRL_H),
                            SelMark::Lands,
                            dt,
                        );
                        self.season_pop.step((s_foc >= 0).then_some(0), dt);
                    }

                    // Card rows
                    let ep_foc = cur_elem
                        .and_then(|e| e.checked_sub(ELEM_EPISODE_BASE))
                        .map(|i| i as usize)
                        .filter(|&i| i < self.active_episodes().len());
                    self.episodes_row
                        .update(self.active_episodes().len(), ep_foc, &EP_STYLE, dt);

                    let sim_foc = cur_elem
                        .and_then(|e| e.checked_sub(ELEM_SIMILAR_BASE))
                        .map(|i| i as usize)
                        .filter(|&i| i < self.active_similar().len());
                    self.similar_row
                        .update(self.active_similar().len(), sim_foc, &RowStyle::HOME, dt);

                    let cast_foc = cur_elem
                        .and_then(|e| e.checked_sub(ELEM_CAST_BASE))
                        .map(|i| i as usize)
                        .filter(|&i| i < self.active_cast().len());
                    self.cast_row
                        .update(self.active_cast().len(), cast_foc, &RowStyle::CAST, dt);

                    self.about_lift.step(cur_elem == Some(ELEM_ABOUT_CARD), dt);
                }

                let mut present = fx.present();
                nj_machine::motion::spring(
                    &mut self.scroll.pos,
                    &mut self.scroll.vel,
                    self.scroll_target,
                    K_SCROLL,
                    *t,
                    &mut present,
                );
                nj_machine::motion::spring(
                    &mut self.tab_scroll.pos,
                    &mut self.tab_scroll.vel,
                    self.tab_scroll_target,
                    K_TAB_SCROLL,
                    *t,
                    &mut present,
                );
            }
            ScreenEvent::Activate(elem) => self.activate(*elem, fx),
            ScreenEvent::PressCommit(_) => {
                if let Some(key) = cx.focus.current.filter(|k| k.entry == self.entry) {
                    self.activate(key.elem, fx);
                }
            }
            ScreenEvent::FocusMoved { to, by, .. } => {
                if matches!(by, By::Dir | By::Pointer) {
                    self.pointer_focus = *by == By::Pointer;
                }
                self.state.sel = to.elem;
                if self.sheet_open() {
                    if let Some(row_i) = to.elem.checked_sub(ELEM_SHEET_ROW_BASE) {
                        self.sheet_table.sel = row_i as i32;
                    }
                } else {
                    self.reveal_elem(to.elem, cx.measure);
                }
                fx.invalidate(Provenance::Input);
            }
            ScreenEvent::Input(InputEvent { kind, .. }) => match kind {
                InputKind::Key {
                    key: Key::Up | Key::Down | Key::Left | Key::Right,
                    edge: Edge::Down,
                    ..
                } => {
                    self.pointer_focus = false;
                    return Handled::No;
                }
                InputKind::Key {
                    key: Key::Back,
                    edge: Edge::Down,
                    ..
                } => {
                    if self.sheet_open() {
                        self.close_sheet(fx);
                    } else {
                        fx.push(Fx::App(AppFx::Content(ContentReq::Back)));
                    }
                }
                _ => return Handled::No,
            },
            _ => return Handled::No,
        }
        Handled::Yes
    }
}

// ---- Focusable ----------------------------------------------------------------------------------

impl<H: AppLike> Focusable<H> for OnlineDetailScreen {
    fn groups(&self, cx: &Cx<'_, H>, out: &mut Vec<GroupSpec>) {
        if self.sheet_open() {
            let panel = self.sheet_panel_rect();
            let table_r = self.sheet_table_rect(panel);
            if self.sheet == SheetMode::Releases && self.sheet_filters.len() > 1 {
                out.push(GroupSpec {
                    id: SHEET_FILTER_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Remembered,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Stop,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: Rect::new(panel.x + CONTENT_X, panel.y + SHEET_HEADER_H, panel.w - 2.0 * CONTENT_X, 46.0),
                    len: self.sheet_filters.len(),
                    elem: ElemKind::Bare,
                });
            }
            let n_rows = self.sheet_table.n_rows().max(0) as usize;
            if n_rows > 0 && self.sheet_table.next_selectable(0, 0).is_some() {
                out.push(GroupSpec {
                    id: SHEET_LIST_GROUP,
                    kind: GroupKind::Column,
                    seat: Seat::Remembered,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: table_r,
                    len: n_rows,
                    elem: ElemKind::Bare,
                });
            }
            return;
        }

        let lay = self.section_layout(cx.measure);
        let btns = self.hero_buttons(cx.measure);
        if let (Some(first), Some(last)) = (btns.first(), btns.last()) {
            let sy = self.scroll_y(At::SpringTarget);
            out.push(GroupSpec {
                id: HERO_GROUP,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::Remembered,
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
                elem: ElemKind::Control,
            });
        }
        if let Some(sy) = lay.seasons_y {
            out.push(GroupSpec {
                id: SEASON_GROUP,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::Remembered,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: Rect::new(
                    MARGIN_X,
                    sy - self.scroll_y(At::SpringTarget),
                    SCR_W - 2.0 * MARGIN_X,
                    CTRL_H,
                ),
                len: self.seasons.len(),
                elem: ElemKind::Bare,
            });
        }
        if let Some(ey) = lay.episodes_y {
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
                extent: self.episode_rect(0, ey, self.scroll_y(At::SpringTarget)),
                len: self.active_episodes().len(),
                elem: ElemKind::Card,
            });
        }
        if let Some(sy) = lay.similar_y {
            out.push(GroupSpec {
                id: SIMILAR_GROUP,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::Projected,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: self.similar_rect(0, sy, self.scroll_y(At::SpringTarget)),
                len: self.active_similar().len(),
                elem: ElemKind::Card,
            });
        }
        if let Some(cy) = lay.cast_y {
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
                extent: self.cast_rect(0, cy, self.scroll_y(At::SpringTarget)),
                len: self.active_cast().len(),
                elem: ElemKind::Bare,
            });
        }
        if let Some(ay) = lay.about_y {
            out.push(GroupSpec {
                id: ABOUT_GROUP,
                kind: GroupKind::Free,
                seat: Seat::First,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: self.about_card_rect(ay - self.scroll_y(At::SpringTarget), cx.measure),
                len: 1,
                elem: ElemKind::Bare,
            });
        }
    }

    fn group_of(&self, key: &u32, cx: &Cx<'_, H>) -> Option<GroupId> {
        let e = *key;
        if self.sheet_open() {
            if (ELEM_SHEET_FILTER_BASE..ELEM_SHEET_FILTER_END).contains(&e)
                && self.sheet == SheetMode::Releases
                && self.sheet_filters.len() > 1
            {
                let flt = ReleaseFilter::from_elem(e)?;
                return self
                    .sheet_filters
                    .iter()
                    .any(|(f, _)| *f == flt)
                    .then_some(SHEET_FILTER_GROUP);
            }
            if (ELEM_SHEET_ROW_BASE..ELEM_SHEET_ROW_END).contains(&e) {
                let idx = (e - ELEM_SHEET_ROW_BASE) as i32;
                return self
                    .sheet_table
                    .next_selectable(idx, 0)
                    .map(|_| SHEET_LIST_GROUP);
            }
            return None;
        }
        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            return self
                .hero_buttons(cx.measure)
                .iter()
                .any(|b| b.0 == e)
                .then_some(HERO_GROUP);
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            return (((e - ELEM_SEASON_BASE) as usize) < self.seasons.len()).then_some(SEASON_GROUP);
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            return (((e - ELEM_EPISODE_BASE) as usize) < self.active_episodes().len())
                .then_some(EPISODE_GROUP);
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            return (((e - ELEM_SIMILAR_BASE) as usize) < self.active_similar().len())
                .then_some(SIMILAR_GROUP);
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            return (((e - ELEM_CAST_BASE) as usize) < self.active_cast().len())
                .then_some(CAST_GROUP);
        }
        if e == ELEM_ABOUT_CARD && !self.overview_text().is_empty() {
            return Some(ABOUT_GROUP);
        }
        None
    }

    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, cx: &Cx<'_, H>) -> Step<u32> {
        let e = key.elem;
        if self.sheet_open() {
            if (ELEM_SHEET_FILTER_BASE..ELEM_SHEET_FILTER_END).contains(&e) {
                let pos = ReleaseFilter::from_elem(e)
                    .and_then(|flt| self.sheet_filters.iter().position(|(f, _)| *f == flt));
                if let Some(i) = pos {
                    let next = match dir {
                        Dir::Left => i.checked_sub(1),
                        Dir::Right => Some(i + 1),
                        _ => None,
                    };
                    return next
                        .and_then(|j| self.sheet_filters.get(j))
                        .map_or(Step::Edge, |(f, _)| Step::Move(self.key(f.elem())));
                }
            }
            if (ELEM_SHEET_ROW_BASE..ELEM_SHEET_ROW_END).contains(&e) {
                let idx = (e - ELEM_SHEET_ROW_BASE) as i32;
                let delta = match dir {
                    Dir::Up => -1,
                    Dir::Down => 1,
                    _ => return Step::Edge,
                };
                return match self.sheet_table.next_selectable(idx, delta) {
                    Some(next) => Step::Move(self.key(ELEM_SHEET_ROW_BASE + next as u32)),
                    None => Step::Edge,
                };
            }
            return Step::Edge;
        }

        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            let btns = self.hero_buttons(cx.measure);
            if let Some(pos) = btns.iter().position(|b| b.0 == e) {
                let next = match dir {
                    Dir::Left => pos.checked_sub(1),
                    Dir::Right => Some(pos + 1),
                    _ => None,
                };
                return next
                    .and_then(|i| btns.get(i))
                    .map_or(Step::Edge, |b| Step::Move(self.key(b.0)));
            }
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            let idx = (e - ELEM_SEASON_BASE) as usize;
            let next = match dir {
                Dir::Left => idx.checked_sub(1),
                Dir::Right if idx + 1 < self.seasons.len() => Some(idx + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_SEASON_BASE + i as u32)));
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            let idx = (e - ELEM_EPISODE_BASE) as usize;
            let next = match dir {
                Dir::Left => idx.checked_sub(1),
                Dir::Right if idx + 1 < self.active_episodes().len() => Some(idx + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_EPISODE_BASE + i as u32)));
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            let idx = (e - ELEM_SIMILAR_BASE) as usize;
            let next = match dir {
                Dir::Left => idx.checked_sub(1),
                Dir::Right if idx + 1 < self.active_similar().len() => Some(idx + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_SIMILAR_BASE + i as u32)));
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            let idx = (e - ELEM_CAST_BASE) as usize;
            let next = match dir {
                Dir::Left => idx.checked_sub(1),
                Dir::Right if idx + 1 < self.active_cast().len() => Some(idx + 1),
                _ => None,
            };
            return next.map_or(Step::Edge, |i| Step::Move(self.key(ELEM_CAST_BASE + i as u32)));
        }
        Step::Edge
    }

    fn place(&self, key: &u32, cx: &Cx<'_, H>, at: At) -> Option<Placed> {
        let e = *key;
        if self.sheet_open() {
            let panel = self.sheet_panel_rect();
            let table_r = self.sheet_table_rect(panel);
            if (ELEM_SHEET_FILTER_BASE..ELEM_SHEET_FILTER_END).contains(&e) {
                let flt = ReleaseFilter::from_elem(e)?;
                let idx = self.sheet_filters.iter().position(|(f, _)| *f == flt)?;
                let lay = self.sheet_filter_lays.get(idx)?;
                let rect = widgets::strip_pill_rect(lay, panel.y + SHEET_HEADER_H, 46.0);
                return Some(Placed {
                    rect,
                    rest_rect: rect,
                    clip: panel,
                    index: Some(idx as u32),
                });
            }
            if (ELEM_SHEET_ROW_BASE..ELEM_SHEET_ROW_END).contains(&e) {
                let idx = (e - ELEM_SHEET_ROW_BASE) as i32;
                let rect = self.sheet_table.row_frame(table_r, idx)?;
                return Some(Placed {
                    rect,
                    rest_rect: rect,
                    clip: table_r,
                    index: Some(idx as u32),
                });
            }
            return None;
        }

        let lay = self.section_layout(cx.measure);
        let sy = self.scroll_y(at);

        if (ELEM_PLAY..=ELEM_REFRESH).contains(&e) {
            let btns = self.hero_buttons(cx.measure);
            let (idx, b) = btns.iter().enumerate().find(|(_, b)| b.0 == e)?;
            let r = Rect::new(b.5.x, b.5.y - sy, b.5.w, b.5.h);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if (ELEM_SEASON_BASE..ELEM_SEASON_END).contains(&e) {
            let idx = (e - ELEM_SEASON_BASE) as usize;
            let top = lay.seasons_y? - sy;
            let scroll = if at == At::Drawn {
                self.tab_scroll.pos
            } else {
                self.tab_scroll_target
            };
            let rect = self.season_pill_rect(idx, top, scroll)?;
            return Some(Placed {
                rect,
                rest_rect: rect,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if (ELEM_EPISODE_BASE..ELEM_EPISODE_END).contains(&e) {
            let idx = (e - ELEM_EPISODE_BASE) as usize;
            if idx >= self.active_episodes().len() {
                return None;
            }
            let r = self.episode_rect(idx, lay.episodes_y?, sy);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if (ELEM_SIMILAR_BASE..ELEM_SIMILAR_END).contains(&e) {
            let idx = (e - ELEM_SIMILAR_BASE) as usize;
            if idx >= self.active_similar().len() {
                return None;
            }
            let r = self.similar_rect(idx, lay.similar_y?, sy);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if (ELEM_CAST_BASE..ELEM_CAST_END).contains(&e) {
            let idx = (e - ELEM_CAST_BASE) as usize;
            if idx >= self.active_cast().len() {
                return None;
            }
            let r = self.cast_rect(idx, lay.cast_y?, sy);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }
        if e == ELEM_ABOUT_CARD {
            let ay = lay.about_y?;
            let r = self.about_card_rect(ay - sy, cx.measure);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: Rect::FULL,
                index: Some(0),
            });
        }
        None
    }

    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, H>) -> FocusKey<u32> {
        if want.entry == self.entry && self.group_of(&want.elem, cx).is_some() {
            return want;
        }
        if self.sheet_open() {
            if self.sheet_table.n_rows() > 0 && self.sheet_table.next_selectable(0, 0).is_some() {
                return self.key(ELEM_SHEET_ROW_BASE + self.sheet_table.sel.max(0) as u32);
            }
            if let Some((f, _)) = self.sheet_filters.first() {
                return self.key(f.elem());
            }
        }
        self.key(ELEM_PLAY)
    }

    fn seat(&self, group: GroupId, from: Placed, _: &Cx<'_, H>) -> FocusKey<u32> {
        if group == SHEET_FILTER_GROUP {
            return self.key(self.filter.elem());
        }
        if group == SHEET_LIST_GROUP {
            let row = self.sheet_table.sel.max(0) as u32;
            return self.key(ELEM_SHEET_ROW_BASE + row);
        }
        if group == HERO_GROUP {
            return self.key(ELEM_PLAY);
        }
        if group == SEASON_GROUP {
            let idx = self.selected_season.unwrap_or(0);
            return self.key(ELEM_SEASON_BASE + idx as u32);
        }
        if group == EPISODE_GROUP {
            let n = self.active_episodes().len();
            if n > 0 {
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    EP_W + EP_GAP,
                    EP_W,
                    self.episodes_row.scroll_x(),
                    n,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_EPISODE_BASE + col.min(n - 1) as u32);
            }
        }
        if group == SIMILAR_GROUP {
            let n = self.active_similar().len();
            if n > 0 {
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    CARD_W + RowStyle::HOME.gap,
                    CARD_W,
                    self.similar_row.scroll_x(),
                    n,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_SIMILAR_BASE + col.min(n - 1) as u32);
            }
        }
        if group == CAST_GROUP {
            let n = self.active_cast().len();
            if n > 0 {
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    CAST_SLOT,
                    RowStyle::CAST.w,
                    self.cast_row.scroll_x(),
                    n,
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(ELEM_CAST_BASE + col.min(n - 1) as u32);
            }
        }
        if group == ABOUT_GROUP {
            return self.key(ELEM_ABOUT_CARD);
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
    fn crumb(&self, _: &Cx<'_, H>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _: &mut Budget, _: &Cx<'_, H>) {}

    fn draw(&mut self, f: &mut DrawFrame<'_, '_, H>) {
        nj_gfx::gfx::frame_clear(theme::CLEAR_RGB.0, theme::CLEAR_RGB.1, theme::CLEAR_RGB.2);
        self.ensure_season_lays(f.measure);
        self.ensure_sheet_filter_lays(f.measure);

        let p = f.painter.alpha(f.page_alpha);
        let lay = self.section_layout(f.measure);
        let visible = hero_vis(self.scroll.pos);

        self.draw_backdrop(p, lay);
        self.draw_hero(p, f);
        self.draw_compact_title(p, lay, visible);
        self.draw_seasons_and_episodes(p, lay, f);
        self.draw_similar(p, lay, f);
        self.draw_cast(p, lay, f);
        self.draw_about(p, lay, f);

        // Frosted TableView release/file sheet over the detail page
        self.draw_sheet(f, p);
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
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}
