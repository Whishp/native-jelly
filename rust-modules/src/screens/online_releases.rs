//! Wide frosted-glass release & file picker modal (`ContentPanel::OnlineReleases`),
//! presented over the unified `DetailScreen` for Videolibarr online titles.
//!
//! Design goals:
//! - Wide 1620x860 panel (`150px` side margins on 1920x1080) so full Russian voiceover studio
//!   lists (`Red Head Sound, HDrezka Studio, LostFilm`) fit without truncation.
//! - Clear, clutter-free rows:
//!   - Primary line: source + voiceovers (`BDRemux · Дубляж · Red Head Sound`)
//!   - Secondary line: size + seeders + peers (`66.6 GB · Сиды 27 · Пиры 8`) + TV note only if notable
//!   - Right badges: monochrome Native Jelly badges (`[4K]`/`[1080p]`, `[DV/HDR10+]`)
//!   - No internal score spam (`+680`), no redundant `HEVC`/`RuTor`/`TV OK` noise.
//! - Header action toggle (`[ Смотреть | Скачать ]`) lets OK either stream the selected release
//!   via TorrServer or send that exact release to qBittorrent via Videolibarr (`/api/search/download`).
//! - Seamlessly switches to a file picker when a multi-file season pack has multiple video files.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ffi::CString;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use crate::catalog::ServerId;
use crate::online::{
    ApiError, OnlineCard, OnlinePlayMeta, OnlineRelease, PlaybackDecl, PreparedStream,
    ReleaseVoices,
};
use crate::screens::registry::{AppFx, AppLike, ContentReq, MetadataLike, OnlineCmd};
use crate::ui::frame::Budget;
use crate::ui::popover::Popover;
use crate::ui::screen::{
    Activate, At, AxisMask, Dir, DrawFrame, EdgeRule, ElemKind, FocusSource, FocusTarget,
    Focusable, GroupKind, GroupSpec, HitSource, Hover, Placed, RenderStrategy, Screen, ScreenEvent,
    Scrim, Seat, Step, Stop,
};
use crate::ui::table::{Badge, Row, Section, TableView};
use crate::ui::theme::{self, space};
use crate::ui::widgets::{self, CtlPop, SelMark, Spinner, StripLay, TabGround, TabStrip};
use crate::ui::{consts::*, Env, Rect, View};
use nj_machine::machine::{
    Canon, Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputKind, InstanceId, Key,
    LogicalState, Machine, Measure, NavOp,
};
use nj_machine::present::{PresentEvent, Provenance};

pub(crate) const NAME: &str = "onlinereleases";

pub(crate) const SHAPE: [&str; 2] = [
    "OnlineReleasesScreen{arg:OnlineReleasesArg{host:u32,sid:u32,rk:str,season:opt<i32>,episode:opt<i32>,auto_play:bool,resume_ms:i64},mode:u8,filter:u8,sort:u8,files:bool,sel:i32,n:u32,busy:bool}",
    TableView::MOTION_SHAPE,
];

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct OnlineReleasesArg {
    pub(crate) host: InstanceId,
    pub(crate) sid: ServerId,
    pub(crate) rk: String,
    pub(crate) season: Option<i32>,
    pub(crate) episode: Option<i32>,
    pub(crate) auto_play: bool,
    pub(crate) resume_ms: i64,
}

impl LogicalState for OnlineReleasesArg {
    fn write(&self, c: &mut Canon) {
        c.u32(self.host.0)
            .u32(u32::from(self.sid.raw()))
            .str(&self.rk)
            .bool(self.season.is_some())
            .u32(self.season.unwrap_or(0) as u32)
            .bool(self.episode.is_some())
            .u32(self.episode.unwrap_or(0) as u32)
            .bool(self.auto_play)
            .u64(self.resume_ms as u64);
    }
    fn probe(&self, out: &mut String) {
        out.push_str("online_releases_arg");
    }
}

// Wide native frosted glass panel: 1760x920 centered on 1920x1080 (no redundant footer)
const PANEL_W: f32 = 1760.0;
const PANEL_H: f32 = 920.0;
const PANEL_RAD: f32 = 22.0;
const PAD_X: f32 = 36.0;
const HEADER_H: f32 = 76.0;
const CONTROLS_H: f32 = 58.0;
const FOOTER_H: f32 = 20.0;
const STRIP_H: f32 = 44.0;
const RISE: f32 = Popover::RISE;

// Focus groups & element keys
const GROUP_TOP_CONTROLS: GroupId = GroupId(0);
const GROUP_LIST: GroupId = GroupId(1);
const GROUP_MODE: GroupId = GroupId(2);

const ELEM_FILTER_ALL: u32 = 10;
const ELEM_FILTER_4K: u32 = 11;
const ELEM_FILTER_1080P: u32 = 12;
const ELEM_FILTER_HDR: u32 = 13;
const ELEM_SORT_SCORE: u32 = 15;
const ELEM_SORT_SEEDS: u32 = 16;
const ELEM_SORT_NEWEST: u32 = 17;
const ELEM_MODE_WATCH: u32 = 20;
const ELEM_MODE_DOWNLOAD: u32 = 21;
const ELEM_ROW_BASE: u32 = 1000;
const MAX_VOICE_INFLIGHT: usize = 3;
const INITIAL_VOICE_PREFETCH: usize = 10;
const VOICE_FOCUS_DWELL_S: f32 = 0.18;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseFilter {
    All,
    Uhd4k,
    FullHd,
    Hdr,
}

impl ReleaseFilter {
    fn elem(self) -> u32 {
        match self {
            Self::All => ELEM_FILTER_ALL,
            Self::Uhd4k => ELEM_FILTER_4K,
            Self::FullHd => ELEM_FILTER_1080P,
            Self::Hdr => ELEM_FILTER_HDR,
        }
    }

    fn from_elem(e: u32) -> Option<Self> {
        match e {
            ELEM_FILTER_ALL => Some(Self::All),
            ELEM_FILTER_4K => Some(Self::Uhd4k),
            ELEM_FILTER_1080P => Some(Self::FullHd),
            ELEM_FILTER_HDR => Some(Self::Hdr),
            _ => None,
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::All => 0,
            Self::Uhd4k => 1,
            Self::FullHd => 2,
            Self::Hdr => 3,
        }
    }

    fn matches(self, rel: &OnlineRelease) -> bool {
        match self {
            Self::All => true,
            Self::Uhd4k => rel.is_4k(),
            Self::FullHd => rel.is_1080p(),
            Self::Hdr => rel.has_hdr(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseSort {
    Score,
    Seeds,
    Newest,
}

impl ReleaseSort {
    fn from_elem(e: u32) -> Option<Self> {
        match e {
            ELEM_SORT_SCORE => Some(Self::Score),
            ELEM_SORT_SEEDS => Some(Self::Seeds),
            ELEM_SORT_NEWEST => Some(Self::Newest),
            _ => None,
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Score => 0,
            Self::Seeds => 1,
            Self::Newest => 2,
        }
    }

    fn index(self) -> i32 {
        match self {
            Self::Score => 0,
            Self::Seeds => 1,
            Self::Newest => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ActionMode {
    Watch,
    Download,
}

impl ActionMode {
    fn code(self) -> u8 {
        match self {
            Self::Watch => 0,
            Self::Download => 1,
        }
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn fmt_bytes(b: u64) -> String {
    if b == 0 {
        return String::new();
    }
    let gb = (b as f64) / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        let mb = (b as f64) / (1024.0 * 1024.0);
        format!("{mb:.0} MB")
    }
}

/// Clean headline for a release row: optional series season/episode scope + voiceovers/studios
/// (source, resolution & HDR/SDR live cleanly in the right-hand badges so nothing duplicates).
fn release_headline(rel: &OnlineRelease) -> String {
    let voices = rel.voices_line();
    let core = if !voices.is_empty() {
        voices
    } else {
        rel.title.clone()
    };
    if let Some(scope) = rel.series_scope_label() {
        format!("{scope} \u{b7} {core}")
    } else {
        core
    }
}

/// Clean subtitle for a release row: Tracker · Size · Seeders · Peers · Date · Direct / Нужен транскод.
fn release_subline(rel: &OnlineRelease) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !rel.indexer.is_empty() {
        parts.push(rel.indexer.clone());
    }
    let sz = rel.size_label();
    if !sz.is_empty() {
        parts.push(sz);
    }
    parts.push(format!("Сиды {}", rel.seeders));
    parts.push(format!("Пиры {}", rel.leechers));
    if let Some(dt) = rel.publish_date_label() {
        parts.push(dt);
    }
    parts.push(rel.playback_mode_label().to_owned());
    parts.join(" \u{b7} ")
}

struct State {
    arg: OnlineReleasesArg,
    mode: ActionMode,
    filter: ReleaseFilter,
    sort: ReleaseSort,
    files_view: bool,
    sel: i32,
    count: u32,
    busy: bool,
}

impl LogicalState for State {
    fn write(&self, w: &mut Canon) {
        self.arg.write(w);
        w.u8(self.mode.code())
            .u8(self.filter.code())
            .u8(self.sort.code())
            .bool(self.files_view)
            .u32(self.sel as u32)
            .u32(self.count)
            .bool(self.busy);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "onlinereleases rk={} mode={} flt={} sort={} files={} sel={} n={} busy={}",
            self.arg.rk,
            self.mode.code(),
            self.filter.code(),
            self.sort.code(),
            self.files_view,
            self.sel,
            self.count,
            self.busy
        ));
    }
}

struct ActivePrepare {
    release: OnlineRelease,
    decl: PlaybackDecl,
    rx: Receiver<Result<PreparedStream, ApiError>>,
}

pub(crate) struct OnlineReleasesScreen {
    entry: EntryId,
    state: State,
    card: Option<OnlineCard>,
    episode_title: String,
    episode_still: String,
    releases: Vec<OnlineRelease>,
    filtered: Vec<usize>,
    prepared: Option<(PreparedStream, OnlineRelease, PlaybackDecl)>,
    releases_rx: Option<Receiver<Result<Vec<OnlineRelease>, ApiError>>>,
    prepare_rx: Option<ActivePrepare>,
    download_rx: Option<Receiver<Result<(), ApiError>>>,
    voice_tx: Sender<(usize, Result<ReleaseVoices, ApiError>)>,
    voice_rx: Receiver<(usize, Result<ReleaseVoices, ApiError>)>,
    voice_queued: Vec<bool>,
    voice_queue: VecDeque<usize>,
    voice_inflight: usize,
    voice_focus_dwell: f32,
    voice_focus_scheduled: bool,
    status_line: String,
    status_is_error: bool,
    auto_play_pending: bool,
    requested_initial: bool,

    table: TableView,
    filters: Vec<(ReleaseFilter, String)>,
    filter_tabs: TabStrip,
    filter_lays: Vec<StripLay>,
    filter_pop: CtlPop<1>,
    sort_tabs: TabStrip,
    sort_lays: Vec<StripLay>,
    sort_pop: CtlPop<1>,
    mode_tabs: TabStrip,
    mode_lays: Vec<StripLay>,
    mode_pop: CtlPop<1>,
}

impl OnlineReleasesScreen {
    pub(crate) fn new(entry: EntryId, arg: OnlineReleasesArg) -> Self {
        let auto_play = arg.auto_play;
        let mut table = TableView::new();
        table.compact = true;
        table.list_focused = true;
        let (voice_tx, voice_rx) = mpsc::channel();
        Self {
            entry,
            state: State {
                arg,
                mode: ActionMode::Watch,
                filter: ReleaseFilter::All,
                sort: ReleaseSort::Score,
                files_view: false,
                sel: 0,
                count: 0,
                busy: false,
            },
            card: None,
            episode_title: String::new(),
            episode_still: String::new(),
            releases: Vec::new(),
            filtered: Vec::new(),
            prepared: None,
            releases_rx: None,
            prepare_rx: None,
            download_rx: None,
            voice_tx,
            voice_rx,
            voice_queued: Vec::new(),
            voice_queue: VecDeque::new(),
            voice_inflight: 0,
            voice_focus_dwell: 0.0,
            voice_focus_scheduled: true,
            status_line: if auto_play {
                "Подбор лучшей раздачи…".into()
            } else {
                "Поиск раздач на трекерах…".into()
            },
            status_is_error: false,
            auto_play_pending: auto_play,
            requested_initial: false,
            table,
            filters: Vec::new(),
            filter_tabs: TabStrip::new(),
            filter_lays: Vec::new(),
            filter_pop: CtlPop::new(),
            sort_tabs: TabStrip::new(),
            sort_lays: Vec::new(),
            sort_pop: CtlPop::new(),
            mode_tabs: TabStrip::new(),
            mode_lays: Vec::new(),
            mode_pop: CtlPop::new(),
        }
    }

    fn key(&self, elem: u32) -> FocusKey<u32> {
        FocusKey {
            entry: self.entry,
            elem,
        }
    }

    fn panel_rect(&self) -> Rect {
        Rect::new(
            (SCR_W - PANEL_W) * 0.5,
            (SCR_H - PANEL_H) * 0.5,
            PANEL_W,
            PANEL_H,
        )
    }

    fn mode_y(&self, panel: Rect) -> f32 {
        panel.y + 16.0
    }

    fn controls_y(&self, panel: Rect) -> f32 {
        panel.y + HEADER_H
    }

    fn table_rect(&self, panel: Rect) -> Rect {
        let top = panel.y
            + HEADER_H
            + if !self.state.files_view {
                CONTROLS_H
            } else {
                8.0
            };
        let bottom = panel.y + panel.h - FOOTER_H;
        Rect::new(
            panel.x + 16.0,
            top,
            panel.w - 32.0,
            (bottom - top).max(160.0),
        )
    }

    fn sync_state(&mut self) {
        self.state.sel = self.table.sel;
        self.state.count = if self.state.files_view {
            self.prepared
                .as_ref()
                .map_or(0, |(p, _, _)| p.files.len() as u32)
        } else {
            self.filtered.len() as u32
        };
        self.state.busy = self.releases_rx.is_some()
            || self.prepare_rx.is_some()
            || self.download_rx.is_some();
    }

    fn ensure_card(&mut self, meta: crate::metadata::MetadataView<'_>) {
        if self.card.is_some() {
            return;
        }
        let detail = meta
            .of(self.state.arg.sid, &self.state.arg.rk)
            .or_else(|| {
                meta.current().filter(|d| {
                    crate::catalog::same_item((d.sid, &d.rk), (self.state.arg.sid, &self.state.arg.rk))
                })
            });
        if let Some(d) = detail {
            self.card = d.online_card();
            if let (Some(sn), Some(en)) = (self.state.arg.season, self.state.arg.episode) {
                if let Some(ep) = d
                    .episodes
                    .iter()
                    .find(|e| e.season == i64::from(sn) && e.index == i64::from(en))
                {
                    self.episode_title = ep.title.clone();
                    self.episode_still = ep.thumb.clone();
                } else if d.kind == "episode" {
                    self.episode_title = d.title.clone();
                    self.episode_still = d.thumb.clone();
                }
            }
        } else if let Some(prog) = crate::online::progress::get(&self.state.arg.rk) {
            self.card = Some(OnlineCard {
                tmdb_id: prog.tmdb_id,
                kind: prog.kind,
                title: prog.title,
                title_ru: prog.title_ru,
                year: prog.year,
                poster: prog.poster,
                backdrop: prog.backdrop,
                rating: 0.0,
                overview: prog.overview,
                in_library: false,
            });
            self.episode_title = prog.episode_title;
            self.episode_still = prog.still;
        }
    }

    fn ensure_tab_layouts(&mut self, measure: &dyn Measure) {
        let panel = self.panel_rect();
        if self.mode_lays.is_empty() {
            let labels = ["Смотреть".to_owned(), "Скачать".to_owned()];
            let tmp = widgets::strip_layout_measured(
                labels.iter().cloned(),
                0.0,
                theme::size::BODY,
                widgets::STRIP_GAP,
                measure,
            );
            let total_w = tmp
                .last()
                .zip(tmp.first())
                .map(|(last, first)| (last.x + last.w) - first.x + 2.0 * widgets::STRIP_PAD)
                .unwrap_or(240.0);
            let start_x = panel.x + panel.w - PAD_X - total_w + widgets::STRIP_PAD;
            self.mode_lays = widgets::strip_layout_measured(
                labels.into_iter(),
                start_x,
                theme::size::BODY,
                widgets::STRIP_GAP,
                measure,
            );
        }
        if self.sort_lays.is_empty() {
            let labels = [
                "Скоринг".to_owned(),
                "Сиды".to_owned(),
                "Новизна".to_owned(),
            ];
            let tmp = widgets::strip_layout_measured(
                labels.iter().cloned(),
                0.0,
                theme::size::BODY,
                widgets::STRIP_GAP,
                measure,
            );
            let total_w = tmp
                .last()
                .zip(tmp.first())
                .map(|(last, first)| (last.x + last.w) - first.x + 2.0 * widgets::STRIP_PAD)
                .unwrap_or(320.0);
            let start_x = panel.x + panel.w - PAD_X - total_w + widgets::STRIP_PAD;
            self.sort_lays = widgets::strip_layout_measured(
                labels.into_iter(),
                start_x,
                theme::size::BODY,
                widgets::STRIP_GAP,
                measure,
            );
        }
        if !self.state.files_view && !self.filters.is_empty() && self.filter_lays.is_empty() {
            self.filter_lays = widgets::strip_layout_measured(
                self.filters.iter().map(|(_, lbl)| lbl.clone()),
                panel.x + PAD_X + widgets::STRIP_PAD,
                theme::size::BODY,
                widgets::STRIP_GAP,
                measure,
            );
        }
    }

    fn rebuild_filters_and_rows(&mut self) {
        self.filters.clear();
        self.filter_lays.clear();
        if !self.state.files_view {
            let all_n = self.releases.len();
            let uhd_n = self.releases.iter().filter(|r| r.is_4k()).count();
            let fhd_n = self.releases.iter().filter(|r| r.is_1080p()).count();
            let hdr_n = self.releases.iter().filter(|r| r.has_hdr()).count();
            if all_n > 0 {
                self.filters
                    .push((ReleaseFilter::All, format!("Все ({all_n})")));
                if uhd_n > 0 {
                    self.filters
                        .push((ReleaseFilter::Uhd4k, format!("4K ({uhd_n})")));
                }
                if fhd_n > 0 {
                    self.filters
                        .push((ReleaseFilter::FullHd, format!("1080p ({fhd_n})")));
                }
                if hdr_n > 0 {
                    self.filters
                        .push((ReleaseFilter::Hdr, format!("DV / HDR ({hdr_n})")));
                }
            }
            if !self.filters.iter().any(|(f, _)| *f == self.state.filter) {
                self.state.filter = ReleaseFilter::All;
            }
        }

        self.filtered = self
            .releases
            .iter()
            .enumerate()
            .filter(|(_, r)| self.state.filter.matches(r))
            .map(|(i, _)| i)
            .collect();
        let sort_mode = self.state.sort;
        let releases_ref = &self.releases;
        self.filtered.sort_by(|&ai, &bi| {
            let a = &releases_ref[ai];
            let b = &releases_ref[bi];
            match sort_mode {
                ReleaseSort::Score => b
                    .is_live()
                    .cmp(&a.is_live())
                    .then_with(|| b.score.cmp(&a.score))
                    .then_with(|| a.has_blocking_tv_warn().cmp(&b.has_blocking_tv_warn()))
                    .then_with(|| b.seeders.cmp(&a.seeders)),
                ReleaseSort::Seeds => b
                    .seeders
                    .cmp(&a.seeders)
                    .then_with(|| b.score.cmp(&a.score))
                    .then_with(|| b.publish_date.cmp(&a.publish_date)),
                ReleaseSort::Newest => b
                    .publish_date
                    .cmp(&a.publish_date)
                    .then_with(|| b.is_live().cmp(&a.is_live()))
                    .then_with(|| b.score.cmp(&a.score))
                    .then_with(|| b.seeders.cmp(&a.seeders)),
            }
        });

        let mut rows: Vec<Row> = Vec::new();
        if self.state.files_view {
            if let Some((ref prep, _, _)) = self.prepared {
                for f in &prep.files {
                    let is_rec = Some(f.id) == prep.recommended_file_id;
                    let mut label = String::new();
                    if let (Some(s), Some(e)) = (f.season, f.episode) {
                        label.push_str(&format!("S{s:02}E{e:02} \u{b7} "));
                    }
                    label.push_str(&f.name);
                    let mut row = Row::new(label).checked(is_rec);
                    let sz = fmt_bytes(f.size);
                    if !sz.is_empty() {
                        row = row.value(sz);
                    }
                    if is_rec {
                        row = row.badge(Badge::Text("Рекомендуемый".into()));
                    }
                    rows.push(row);
                }
            }
        } else if self.releases_rx.is_some() && self.filtered.is_empty() {
            rows.push(Row::new("Поиск раздач на трекерах…").dim(true));
        } else if self.filtered.is_empty() {
            rows.push(
                Row::new("Подходящих раздач не найдено")
                    .detail("Попробуйте переключить фильтр или повторить позже")
                    .dim(true),
            );
        } else {
            for (pos, &ri) in self.filtered.iter().enumerate() {
                let rel = &self.releases[ri];
                let is_usable = rel.is_live() && rel.no_ru_audio.is_none();
                let mut row = Row::new(release_headline(rel))
                    .wrap_label(true)
                    .detail(release_subline(rel))
                    .checked(pos == 0 && is_usable)
                    .dim(!is_usable);
                if let Some(src) = rel.source_badge() {
                    row = row.badge(Badge::Text(src.to_owned()));
                }
                if let Some(q) = rel.quality_badge() {
                    row = row.badge(Badge::Text(q.to_owned()));
                }
                let hdr = rel.hdr_badge();
                if !hdr.is_empty() {
                    row = row.badge(Badge::Text(hdr));
                }
                rows.push(row);
            }
        }

        let prev_sel = self.table.sel;
        let target_sel = if self.state.files_view {
            self.prepared
                .as_ref()
                .and_then(|(p, _, _)| {
                    p.recommended_file_id
                        .and_then(|id| p.files.iter().position(|f| f.id == id))
                })
                .unwrap_or(0) as i32
        } else if prev_sel >= 0 && (prev_sel as usize) < self.filtered.len() {
            prev_sel
        } else {
            0
        };
        let mut sec = Section::new("");
        sec.rows = rows;
        self.table.set_sections(vec![sec], target_sel, false);
        self.sync_state();
    }

    fn request_releases<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        let Some(card) = self.card.clone() else {
            return;
        };
        let (reply, rx) = mpsc::channel();
        self.releases_rx = Some(rx);
        self.status_is_error = false;
        self.status_line = if self.auto_play_pending {
            "Подбор лучшей раздачи…".into()
        } else {
            "Поиск раздач на трекерах…".into()
        };
        fx.push(Fx::App(AppFx::Online(OnlineCmd::SearchReleases {
            card,
            season: self.state.arg.season,
            episode: self.state.arg.episode,
            reply,
        })));
        self.rebuild_filters_and_rows();
    }

    fn start_prepare<H: AppLike>(&mut self, rel: OnlineRelease, fx: &mut Effects<'_, H>) {
        if self.prepare_rx.is_some() {
            return;
        }
        let Some(card) = self.card.clone() else {
            return;
        };
        let decl = rel.playback_decl();
        let (reply, rx) = mpsc::channel();
        self.status_is_error = false;
        self.status_line = format!("Подготовка в TorrServer: {}…", release_headline(&rel));
        fx.push(Fx::App(AppFx::Online(OnlineCmd::PrepareStream {
            release: rel.clone(),
            kind: card.kind,
            title: card.display_title().to_owned(),
            season: self.state.arg.season,
            episode: self.state.arg.episode,
            reply,
        })));
        self.prepare_rx = Some(ActivePrepare {
            release: rel,
            decl,
            rx,
        });
        self.sync_state();
    }

    fn start_download<H: AppLike>(&mut self, rel: OnlineRelease, fx: &mut Effects<'_, H>) {
        if self.download_rx.is_some() {
            return;
        }
        let Some(card) = self.card.clone() else {
            return;
        };
        let (reply, rx) = mpsc::channel();
        self.status_is_error = false;
        self.status_line = format!("Отправка в Videolibarr: {}…", release_headline(&rel));
        fx.push(Fx::App(AppFx::Online(OnlineCmd::DownloadRelease {
            card,
            release: rel,
            season: self.state.arg.season,
            episode: self.state.arg.episode,
            reply,
        })));
        self.download_rx = Some(rx);
        self.sync_state();
    }

    fn launch_file<H: AppLike>(
        &self,
        prep: &PreparedStream,
        rel: &OnlineRelease,
        decl: PlaybackDecl,
        file_idx: usize,
        fx: &mut Effects<'_, H>,
    ) {
        let Some(f) = prep.files.get(file_idx) else {
            return;
        };
        let card = self.card.clone().unwrap_or_default();
        let title = card.display_title().to_owned();
        let ctx = match (f.season.or(self.state.arg.season), f.episode.or(self.state.arg.episode)) {
            (Some(s), Some(e)) => {
                if !self.episode_title.is_empty() {
                    format!("S{s:02}E{e:02} \u{b7} {}", self.episode_title)
                } else {
                    format!("S{s:02}E{e:02}")
                }
            }
            _ => release_headline(rel),
        };
        let meta = OnlinePlayMeta {
            key: self.state.arg.rk.clone(),
            kind: card.kind,
            tmdb_id: card.tmdb_id,
            title: card.title.clone(),
            title_ru: card.title_ru.clone(),
            year: card.year,
            poster: card.poster.clone(),
            backdrop: card.backdrop.clone(),
            overview: card.overview.clone(),
            season: f.season.or(self.state.arg.season),
            episode: f.episode.or(self.state.arg.episode),
            episode_title: self.episode_title.clone(),
            still: self.episode_still.clone(),
            resume_ms: self.state.arg.resume_ms,
            torrent_hash: prep.hash.clone(),
            file_id: Some(f.id),
            stream_url: f.stream_url.clone(),
            release_title: release_headline(rel),
            release_json: serde_json::to_string(&rel.raw).unwrap_or_default(),
        };
        // IMPORTANT: do NOT emit `NavOp::Dismiss(self.entry)` before `ContentReq::PlayOnline` —
        // `app::content::content_requests` checks that `self.entry` still owns input when draining
        // `PlayOnline`, and dismisses this modal itself right before entering `PlayerScreen`.
        fx.push(Fx::App(AppFx::Content(ContentReq::PlayOnline {
            title,
            ctx,
            url: f.stream_url.clone(),
            decl,
            meta,
        })));
    }

    fn top_control_elems(&self) -> Vec<u32> {
        let mut v: Vec<u32> = Vec::new();
        if !self.state.files_view {
            for (f, _) in &self.filters {
                v.push(f.elem());
            }
            v.push(ELEM_SORT_SCORE);
            v.push(ELEM_SORT_SEEDS);
            v.push(ELEM_SORT_NEWEST);
        }
        v
    }

    fn mode_control_elems(&self) -> Vec<u32> {
        if self.state.files_view {
            Vec::new()
        } else {
            vec![ELEM_MODE_WATCH, ELEM_MODE_DOWNLOAD]
        }
    }

    fn enqueue_voice_index(&mut self, ri: usize, front: bool) {
        if ri >= self.releases.len() || self.voice_queued.get(ri).copied().unwrap_or(true) {
            return;
        }
        // Only query Videolibarr `/api/search/voices` when the release has a tracker infoUrl.
        let has_info_url = self.releases[ri]
            .raw
            .get("infoUrl")
            .and_then(|v| v.as_str())
            .is_some_and(|u| u.starts_with("http"));
        if !has_info_url {
            if let Some(slot) = self.voice_queued.get_mut(ri) {
                *slot = true;
            }
            return;
        }
        if let Some(slot) = self.voice_queued.get_mut(ri) {
            *slot = true;
        }
        if front {
            self.voice_queue.push_front(ri);
        } else {
            self.voice_queue.push_back(ri);
        }
    }

    fn enqueue_visible_voices(&mut self, start_pos: usize, count: usize, front_first: bool) {
        let end = (start_pos + count).min(self.filtered.len());
        for pos in start_pos..end {
            if let Some(&ri) = self.filtered.get(pos) {
                self.enqueue_voice_index(ri, front_first && pos == start_pos);
            }
        }
    }

    fn pump_voice_queue<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if self.state.files_view || self.auto_play_pending || self.prepare_rx.is_some() {
            return;
        }
        while self.voice_inflight < MAX_VOICE_INFLIGHT {
            let Some(ri) = self.voice_queue.pop_front() else {
                break;
            };
            let Some(rel) = self.releases.get(ri).cloned() else {
                continue;
            };
            self.voice_inflight += 1;
            fx.push(Fx::App(AppFx::Online(OnlineCmd::FetchVoices {
                index: ri,
                release: rel,
                reply: self.voice_tx.clone(),
            })));
        }
    }

    fn poll<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        let mut dirty = false;
        let mut voices_updated = false;
        let mut auto_prepare: Option<OnlineRelease> = None;

        if let Some(rx) = &self.releases_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.releases_rx = None;
                    match res {
                        Ok(list) => {
                            self.releases = list;
                            self.voice_queued = vec![false; self.releases.len()];
                            self.voice_queue.clear();
                            self.voice_focus_dwell = 0.0;
                            self.voice_focus_scheduled = true;
                            self.status_is_error = false;
                            if self.releases.is_empty() {
                                self.auto_play_pending = false;
                                self.status_line = "Подходящих раздач не найдено".into();
                            } else if self.auto_play_pending {
                                self.auto_play_pending = false;
                                if let Some(best) = self
                                    .releases
                                    .iter()
                                    .find(|r| r.is_live())
                                    .or_else(|| self.releases.first())
                                {
                                    auto_prepare = Some(best.clone());
                                }
                            } else {
                                self.status_line.clear();
                            }
                            self.rebuild_filters_and_rows();
                            if auto_prepare.is_none() && !self.filtered.is_empty() {
                                self.enqueue_visible_voices(0, INITIAL_VOICE_PREFETCH, false);
                                self.pump_voice_queue(fx);
                            }
                        }
                        Err(e) => {
                            self.auto_play_pending = false;
                            self.status_is_error = true;
                            self.status_line = format!("Ошибка поиска: {}", e.message());
                            self.rebuild_filters_and_rows();
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.releases_rx = None;
                    self.auto_play_pending = false;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        if let Some(rel) = auto_prepare {
            self.start_prepare(rel, fx);
        }

        let mut launch_now: Option<(PreparedStream, OnlineRelease, PlaybackDecl, usize)> = None;
        if let Some(ref ap) = self.prepare_rx {
            match ap.rx.try_recv() {
                Ok(res) => {
                    let ap = self.prepare_rx.take().unwrap();
                    match res {
                        Ok(prep) => {
                            if prep.files.len() == 1 {
                                launch_now = Some((prep, ap.release, ap.decl, 0));
                            } else if self.state.arg.episode.is_some()
                                && prep.recommended_file_id.is_some()
                            {
                                if let Some(idx) = prep
                                    .files
                                    .iter()
                                    .position(|f| Some(f.id) == prep.recommended_file_id)
                                {
                                    launch_now = Some((prep, ap.release, ap.decl, idx));
                                } else {
                                    self.prepared = Some((prep, ap.release, ap.decl));
                                    self.state.files_view = true;
                                    self.status_line.clear();
                                    self.rebuild_filters_and_rows();
                                }
                            } else if !prep.files.is_empty() {
                                self.prepared = Some((prep, ap.release, ap.decl));
                                self.state.files_view = true;
                                self.status_line.clear();
                                self.rebuild_filters_and_rows();
                            } else {
                                self.status_is_error = true;
                                self.status_line =
                                    "TorrServer не нашёл видеофайлов в этой раздаче".into();
                            }
                        }
                        Err(e) => {
                            self.status_is_error = true;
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

        if let Some(rx) = &self.download_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.download_rx = None;
                    match res {
                        Ok(()) => {
                            self.status_is_error = false;
                            self.status_line = "Отправлено на скачивание в Videolibarr ✓".into();
                        }
                        Err(e) => {
                            self.status_is_error = true;
                            self.status_line = format!("Ошибка скачивания: {}", e.message());
                        }
                    }
                    dirty = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.download_rx = None;
                    dirty = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        while let Ok((ri, res)) = self.voice_rx.try_recv() {
            self.voice_inflight = self.voice_inflight.saturating_sub(1);
            if let Ok(rv) = res {
                if let Some(rel) = self.releases.get_mut(ri) {
                    if !rv.voices_by_type.is_empty() || !rv.voices.is_empty() {
                        rel.voices_by_type = rv.voices_by_type;
                        rel.ru_groups = rv.voices;
                        rel.no_ru_audio = None;
                        voices_updated = true;
                    } else if rv.status == "empty" && rv.voice_types.is_empty() {
                        rel.no_ru_audio = Some("Без русской озвучки".into());
                        voices_updated = true;
                    }
                }
            }
        }
        if !self.voice_queue.is_empty() {
            self.pump_voice_queue(fx);
        }

        if let Some((prep, rel, decl, idx)) = launch_now {
            self.launch_file(&prep, &rel, decl, idx, fx);
            return;
        }
        if voices_updated && !dirty && !self.state.files_view {
            self.rebuild_filters_and_rows();
            fx.invalidate(Provenance::Landing(fx.from()));
        }
        if dirty {
            self.sync_state();
            if self.table.n_rows() > 0 && self.table.next_selectable(0, 0).is_some() {
                fx.seat(FocusTarget::Elem(
                    self.key(ELEM_ROW_BASE + self.table.sel.max(0) as u32),
                ));
            }
            fx.invalidate(Provenance::Landing(fx.from()));
        }
    }

    fn activate<H: AppLike>(&mut self, elem: u32, fx: &mut Effects<'_, H>) {
        if let Some(flt) = ReleaseFilter::from_elem(elem) {
            if self.state.filter != flt {
                self.state.filter = flt;
                self.table.sel = 0;
                self.rebuild_filters_and_rows();
                self.enqueue_visible_voices(0, INITIAL_VOICE_PREFETCH, false);
                self.pump_voice_queue(fx);
                fx.invalidate(Provenance::Input);
            }
            return;
        }
        if let Some(srt) = ReleaseSort::from_elem(elem) {
            if self.state.sort != srt {
                self.state.sort = srt;
                self.table.sel = 0;
                self.rebuild_filters_and_rows();
                self.enqueue_visible_voices(0, INITIAL_VOICE_PREFETCH, false);
                self.pump_voice_queue(fx);
                fx.invalidate(Provenance::Input);
            }
            return;
        }
        if elem == ELEM_MODE_WATCH {
            self.state.mode = ActionMode::Watch;
            self.status_is_error = false;
            self.status_line.clear();
            fx.invalidate(Provenance::Input);
            return;
        }
        if elem == ELEM_MODE_DOWNLOAD {
            self.state.mode = ActionMode::Download;
            self.status_is_error = false;
            self.status_line.clear();
            fx.invalidate(Provenance::Input);
            return;
        }
        if elem >= ELEM_ROW_BASE {
            let idx = (elem - ELEM_ROW_BASE) as usize;
            if self.state.files_view {
                if let Some((prep, rel, decl)) = self.prepared.clone() {
                    self.launch_file(&prep, &rel, decl, idx, fx);
                }
            } else if let Some(&ri) = self.filtered.get(idx) {
                if let Some(rel) = self.releases.get(ri).cloned() {
                    match self.state.mode {
                        ActionMode::Watch => self.start_prepare(rel, fx),
                        ActionMode::Download => self.start_download(rel, fx),
                    }
                    fx.invalidate(Provenance::Input);
                }
            }
        }
    }

    fn row_count_selectable(&self) -> usize {
        if self.state.files_view {
            self.prepared.as_ref().map_or(0, |(p, _, _)| p.files.len())
        } else {
            self.filtered.len()
        }
    }
}

impl<H: AppLike + MetadataLike> Machine<H> for OnlineReleasesScreen {
    type Ev = ScreenEvent<H>;

    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, H>, fx: &mut Effects<'_, H>) -> Handled {
        self.ensure_card(H::metadata(cx));
        match ev {
            ScreenEvent::Enter(_) => {
                if !self.requested_initial && self.card.is_some() {
                    self.requested_initial = true;
                    self.request_releases(fx);
                }
                if self.row_count_selectable() > 0 {
                    fx.seat(FocusTarget::Elem(
                        self.key(ELEM_ROW_BASE + self.table.sel.max(0) as u32),
                    ));
                } else {
                    fx.seat(FocusTarget::Elem(self.key(ELEM_MODE_WATCH)));
                }
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Tick(tick) => {
                if !self.requested_initial && self.card.is_some() {
                    self.requested_initial = true;
                    self.request_releases(fx);
                }
                self.poll(fx);

                let focused_elem = cx
                    .focus
                    .current
                    .filter(|k| k.entry == self.entry)
                    .map(|k| k.elem);
                let in_list = focused_elem.is_some_and(|e| e >= ELEM_ROW_BASE);
                self.table.list_focused = in_list || focused_elem.is_none();

                let filter_focus = focused_elem.and_then(|e| {
                    ReleaseFilter::from_elem(e)
                        .and_then(|f| self.filters.iter().position(|(x, _)| *x == f))
                });
                let active_filter = self
                    .filters
                    .iter()
                    .position(|(x, _)| *x == self.state.filter)
                    .unwrap_or(0);
                let sort_focus = focused_elem.and_then(|e| match e {
                    ELEM_SORT_SCORE => Some(0),
                    ELEM_SORT_SEEDS => Some(1),
                    ELEM_SORT_NEWEST => Some(2),
                    _ => None,
                });
                let active_sort = self.state.sort.index();
                let mode_focus = match focused_elem {
                    Some(ELEM_MODE_WATCH) => Some(0),
                    Some(ELEM_MODE_DOWNLOAD) => Some(1),
                    _ => None,
                };
                let active_mode = match self.state.mode {
                    ActionMode::Watch => 0,
                    ActionMode::Download => 1,
                };

                self.ensure_tab_layouts(cx.measure);
                let dt = tick.dt();
                if !self.filter_lays.is_empty() {
                    let lays = &self.filter_lays;
                    self.filter_tabs.update(
                        active_filter as i32,
                        filter_focus.map_or(-1, |i| i as i32),
                        |i| lays.get(i).map(|l| {
                            let r = widgets::strip_pill_rect(l, 0.0, STRIP_H);
                            (r.x, r.w)
                        }),
                        SelMark::Travels,
                        dt,
                    );
                    self.filter_pop.step(filter_focus.map(|_| 0), dt);
                }
                if !self.sort_lays.is_empty() {
                    let lays = &self.sort_lays;
                    self.sort_tabs.update(
                        active_sort,
                        sort_focus.map_or(-1, |i| i as i32),
                        |i| lays.get(i).map(|l| {
                            let r = widgets::strip_pill_rect(l, 0.0, STRIP_H);
                            (r.x, r.w)
                        }),
                        SelMark::Travels,
                        dt,
                    );
                    self.sort_pop.step(sort_focus.map(|_| 0), dt);
                }
                if !self.mode_lays.is_empty() {
                    let lays = &self.mode_lays;
                    self.mode_tabs.update(
                        active_mode,
                        mode_focus.map_or(-1, |i| i as i32),
                        |i| lays.get(i).map(|l| {
                            let r = widgets::strip_pill_rect(l, 0.0, STRIP_H);
                            (r.x, r.w)
                        }),
                        SelMark::Travels,
                        dt,
                    );
                    self.mode_pop.step(mode_focus.map(|_| 0), dt);
                }
                let panel = self.panel_rect();
                let table_r = self.table_rect(panel);
                self.table.update(dt, table_r.h);
                if !self.voice_focus_scheduled && !self.state.files_view && !self.filtered.is_empty() {
                    self.voice_focus_dwell += dt;
                    fx.present().note(PresentEvent::Motion);
                    if self.voice_focus_dwell >= VOICE_FOCUS_DWELL_S {
                        self.voice_focus_scheduled = true;
                        let pos = self.table.sel.max(0) as usize;
                        self.enqueue_visible_voices(pos, 8, true);
                        self.pump_voice_queue(fx);
                    }
                }
                if self.state.busy {
                    fx.present().note(PresentEvent::Motion);
                }
                Handled::Yes
            }
            ScreenEvent::FocusMoved { to, .. } => {
                if to.entry == self.entry && to.elem >= ELEM_ROW_BASE {
                    let idx = (to.elem - ELEM_ROW_BASE) as i32;
                    if idx >= 0 && idx < self.table.n_rows() {
                        self.table.sel = idx;
                        self.voice_focus_dwell = 0.0;
                        self.voice_focus_scheduled = false;
                        self.sync_state();
                    }
                }
                fx.invalidate(Provenance::Input);
                Handled::Yes
            }
            ScreenEvent::Activate(elem) => {
                self.activate(*elem, fx);
                Handled::Yes
            }
            ScreenEvent::PressCommit(_) => {
                if let Some(elem) = cx
                    .focus
                    .current
                    .filter(|k| k.entry == self.entry)
                    .map(|k| k.elem)
                {
                    self.activate(elem, fx);
                }
                Handled::Yes
            }
            ScreenEvent::Input(input) => match input.kind {
                InputKind::Key {
                    key: Key::Back,
                    edge: Edge::Down,
                    ..
                } => {
                    if self.state.files_view {
                        self.state.files_view = false;
                        self.prepared = None;
                        self.rebuild_filters_and_rows();
                        if self.row_count_selectable() > 0 {
                            fx.seat(FocusTarget::Elem(
                                self.key(ELEM_ROW_BASE + self.table.sel.max(0) as u32),
                            ));
                        }
                        fx.invalidate(Provenance::Input);
                    } else {
                        fx.push(Fx::Nav(NavOp::Dismiss(self.entry)));
                    }
                    Handled::Yes
                }
                InputKind::Wheel { dy } => {
                    if dy.is_finite() && self.row_count_selectable() > 0 {
                        let delta = if dy < 0.0 { 1 } else { -1 };
                        if let Some(next) = self.table.next_selectable(self.table.sel, delta) {
                            self.table.sel = next;
                            self.sync_state();
                            fx.seat(FocusTarget::Elem(self.key(ELEM_ROW_BASE + next as u32)));
                            fx.invalidate(Provenance::Input);
                        }
                    }
                    Handled::Yes
                }
                _ => Handled::No,
            },
            _ => Handled::No,
        }
    }
}

impl<H: AppLike + MetadataLike> Focusable<H> for OnlineReleasesScreen {
    fn groups(&self, _cx: &Cx<'_, H>, out: &mut Vec<GroupSpec>) {
        let panel = self.panel_rect();
        let mode_elems = self.mode_control_elems();
        if !mode_elems.is_empty() {
            let mode_left = self
                .mode_lays
                .first()
                .map(|l| l.x - widgets::STRIP_PAD)
                .unwrap_or(panel.x + panel.w - PAD_X - 260.0);
            out.push(GroupSpec {
                id: GROUP_MODE,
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
                    mode_left,
                    self.mode_y(panel),
                    (panel.x + panel.w - PAD_X - mode_left).max(120.0),
                    STRIP_H,
                ),
                len: mode_elems.len(),
                elem: ElemKind::Control,
            });
        }
        let top_elems = self.top_control_elems();
        if !top_elems.is_empty() {
            out.push(GroupSpec {
                id: GROUP_TOP_CONTROLS,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::Remembered,
                reachable: AxisMask::BOTH,
                edge: [
                    if mode_elems.is_empty() {
                        EdgeRule::Stop
                    } else {
                        EdgeRule::Geometric
                    },
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: Rect::new(
                    panel.x + PAD_X,
                    self.controls_y(panel),
                    panel.w - 2.0 * PAD_X,
                    STRIP_H,
                ),
                len: top_elems.len(),
                elem: ElemKind::Control,
            });
        }
        let n = self.row_count_selectable();
        if n > 0 {
            out.push(GroupSpec {
                id: GROUP_LIST,
                kind: GroupKind::Column,
                seat: Seat::Remembered,
                reachable: AxisMask::BOTH,
                edge: [
                    if top_elems.is_empty() {
                        EdgeRule::Stop
                    } else {
                        EdgeRule::Geometric
                    },
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: self.table_rect(panel),
                len: n,
                elem: ElemKind::Control,
            });
        }
    }

    fn group_of(&self, elem: &u32, _cx: &Cx<'_, H>) -> Option<GroupId> {
        if self.mode_control_elems().contains(elem) {
            Some(GROUP_MODE)
        } else if self.top_control_elems().contains(elem) {
            Some(GROUP_TOP_CONTROLS)
        } else if *elem >= ELEM_ROW_BASE
            && ((*elem - ELEM_ROW_BASE) as usize) < self.row_count_selectable()
        {
            Some(GROUP_LIST)
        } else {
            None
        }
    }

    fn neighbour(&self, from: FocusKey<u32>, dir: Dir, _cx: &Cx<'_, H>) -> Step<u32> {
        let mode = self.mode_control_elems();
        if let Some(pos) = mode.iter().position(|&e| e == from.elem) {
            return match dir {
                Dir::Left if pos > 0 => Step::Move(self.key(mode[pos - 1])),
                Dir::Right if pos + 1 < mode.len() => Step::Move(self.key(mode[pos + 1])),
                _ => Step::Edge,
            };
        }
        let top = self.top_control_elems();
        if let Some(pos) = top.iter().position(|&e| e == from.elem) {
            return match dir {
                Dir::Left if pos > 0 => Step::Move(self.key(top[pos - 1])),
                Dir::Right if pos + 1 < top.len() => Step::Move(self.key(top[pos + 1])),
                _ => Step::Edge,
            };
        }
        if from.elem >= ELEM_ROW_BASE {
            let idx = (from.elem - ELEM_ROW_BASE) as usize;
            let n = self.row_count_selectable();
            return match dir {
                Dir::Up if idx > 0 => Step::Move(self.key(ELEM_ROW_BASE + (idx - 1) as u32)),
                Dir::Down if idx + 1 < n => Step::Move(self.key(ELEM_ROW_BASE + (idx + 1) as u32)),
                _ => Step::Edge,
            };
        }
        Step::Edge
    }

    fn place(&self, elem: &u32, _cx: &Cx<'_, H>, _at: At) -> Option<Placed> {
        let panel = self.panel_rect();
        let cy = self.controls_y(panel);
        if let Some(flt) = ReleaseFilter::from_elem(*elem) {
            let pos = self.filters.iter().position(|(f, _)| *f == flt)?;
            let lay = self.filter_lays.get(pos)?;
            let r = widgets::strip_pill_rect(lay, cy, STRIP_H);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: panel,
                index: Some(pos as u32),
            });
        }
        if let Some(srt) = ReleaseSort::from_elem(*elem) {
            let pos = srt.index() as usize;
            let lay = self.sort_lays.get(pos)?;
            let r = widgets::strip_pill_rect(lay, cy, STRIP_H);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: panel,
                index: Some((self.filters.len() + pos) as u32),
            });
        }
        if *elem == ELEM_MODE_WATCH || *elem == ELEM_MODE_DOWNLOAD {
            let pos = usize::from(*elem == ELEM_MODE_DOWNLOAD);
            let lay = self.mode_lays.get(pos)?;
            let r = widgets::strip_pill_rect(lay, self.mode_y(panel), STRIP_H);
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: panel,
                index: Some(pos as u32),
            });
        }
        if *elem >= ELEM_ROW_BASE {
            let idx = (*elem - ELEM_ROW_BASE) as usize;
            let table_r = self.table_rect(panel);
            let r = self.table.row_frame(table_r, idx as i32)?;
            return Some(Placed {
                rect: r,
                rest_rect: r,
                clip: table_r,
                index: Some(idx as u32),
            });
        }
        None
    }

    fn reconcile(&self, want: FocusKey<u32>, cx: &Cx<'_, H>) -> FocusKey<u32> {
        if want.entry == self.entry && self.group_of(&want.elem, cx).is_some() {
            return want;
        }
        if self.row_count_selectable() > 0 {
            return self.key(ELEM_ROW_BASE + self.table.sel.max(0) as u32);
        }
        if let Some(&first) = self.top_control_elems().first() {
            return self.key(first);
        }
        self.key(ELEM_MODE_WATCH)
    }

    fn seat(&self, group: GroupId, _from: Placed, _cx: &Cx<'_, H>) -> FocusKey<u32> {
        if group == GROUP_MODE {
            return self.key(match self.state.mode {
                ActionMode::Watch => ELEM_MODE_WATCH,
                ActionMode::Download => ELEM_MODE_DOWNLOAD,
            });
        }
        if group == GROUP_TOP_CONTROLS {
            return self.key(self.state.filter.elem());
        }
        self.key(ELEM_ROW_BASE + self.table.sel.max(0) as u32)
    }
}

impl<H: AppLike + MetadataLike> Screen<H> for OnlineReleasesScreen {
    fn name(&self) -> &'static str {
        NAME
    }
    fn state(&self) -> &dyn LogicalState {
        &self.state
    }
    fn crumb(&self, _: &Cx<'_, H>) -> Option<Cow<'_, str>> {
        None
    }
    fn scrim(&self) -> Scrim {
        Scrim::dim(theme::underlay::DIM_PANEL)
    }
    fn prepare(&mut self, _: &mut Budget, _: &Cx<'_, H>) {}

    fn draw(&mut self, f: &mut DrawFrame<'_, '_, H>) {
        self.ensure_card(H::metadata(f.cx));
        self.ensure_tab_layouts(f.measure);

        let alpha = f.page_alpha;
        let panel = self.panel_rect();
        let table_r = self.table_rect(panel);
        let p = f.painter.alpha(alpha).translate(0.0, RISE * (1.0 - alpha));

        // Frosted glass panel (exact Native Jelly surface)
        widgets::panel_ground(p, panel, PANEL_RAD, f.underlay);

        // Header title
        let title_str = if self.state.files_view {
            let n = self.prepared.as_ref().map_or(0, |(pr, _, _)| pr.files.len());
            format!("Файлы раздачи ({n})")
        } else {
            let mut s = match (self.state.arg.season, self.state.arg.episode) {
                (Some(sn), Some(en)) => format!("Раздачи \u{b7} S{sn:02}E{en:02}"),
                (Some(sn), None) => format!("Раздачи \u{b7} Сезон {sn}"),
                _ => "Раздачи".to_owned(),
            };
            if let Some(ref c) = self.card {
                s.push_str(&format!(" \u{b7} {}", c.display_title()));
            }
            s
        };
        let (right_summary, right_col) = if self.state.busy {
            (self.status_line.clone(), theme::TEXT_PRIMARY)
        } else if !self.status_line.is_empty() {
            let col = if self.status_is_error {
                theme::DANGER
            } else {
                theme::DIAG_LINK_SUSTAINS
            };
            (self.status_line.clone(), col)
        } else {
            (String::new(), theme::TEXT_TERTIARY)
        };
        let right_edge = if !self.state.files_view {
            self.mode_lays
                .first()
                .map(|l| l.x - widgets::STRIP_PAD - 24.0)
                .unwrap_or(panel.x + panel.w - PAD_X - 280.0)
        } else {
            panel.x + panel.w - PAD_X
        };
        let spinner_extra = if self.state.busy {
            Spinner::inline_gutter()
        } else {
            0.0
        };
        let right_w = if right_summary.is_empty() {
            0.0
        } else {
            (f.measure.width_str(&right_summary, theme::size::CAPTION, false)
                + spinner_extra
                + space::LG)
                .min(panel.w * 0.35)
        };
        let title_elided = nj_gfx::text::elide_by(
            &title_str,
            (right_edge - (panel.x + PAD_X) - right_w).max(200.0),
            false,
            |t| f.measure.width_str(t, theme::size::HEADLINE, true),
        );
        let tc = cstr(&title_elided);
        p.text(
            tc.as_ptr(),
            panel.x + PAD_X,
            panel.y + 22.0,
            theme::size::HEADLINE,
            theme::TEXT_PRIMARY,
            0,
            1,
        );
        if !right_summary.is_empty() {
            let max_rw = (panel.w * 0.35 - spinner_extra).max(120.0);
            let elided_right = nj_gfx::text::elide_by(&right_summary, max_rw, false, |t| {
                f.measure.width_str(t, theme::size::CAPTION, false)
            });
            if self.state.busy {
                let tw = f.measure.width_str(&elided_right, theme::size::CAPTION, false);
                Spinner::leading(
                    right_edge - tw - Spinner::inline_gutter(),
                    panel.y + 38.0,
                )
                .phase(f.cx.tick.ms)
                .tint(theme::TEXT_PRIMARY)
                .draw(&Env::inert(), p);
            }
            let rc = cstr(&elided_right);
            p.text(
                rc.as_ptr(),
                right_edge,
                panel.y + 28.0,
                theme::size::CAPTION,
                right_col,
                2,
                0,
            );
        }

        // Header right: [ Смотреть | Скачать ] Mode TabStrip
        // Controls row: Filter TabStrip (left) + [ Скоринг | Сиды | Новизна ] Sort TabStrip (right)
        if !self.state.files_view {
            let my = self.mode_y(panel);
            let cy = self.controls_y(panel);
            if !self.mode_lays.is_empty() {
                widgets::draw_strip(
                    p,
                    &self.mode_tabs,
                    &self.mode_lays,
                    my,
                    STRIP_H,
                    0.0,
                    TabGround::Plated {
                        pop: self.mode_pop.scale(0),
                    },
                );
            }
            if !self.filter_lays.is_empty() {
                widgets::draw_strip(
                    p,
                    &self.filter_tabs,
                    &self.filter_lays,
                    cy,
                    STRIP_H,
                    0.0,
                    TabGround::Plated {
                        pop: self.filter_pop.scale(0),
                    },
                );
            }
            if !self.sort_lays.is_empty() {
                widgets::draw_strip(
                    p,
                    &self.sort_tabs,
                    &self.sort_lays,
                    cy,
                    STRIP_H,
                    0.0,
                    TabGround::Plated {
                        pop: self.sort_pop.scale(0),
                    },
                );
            }
            if f.records_stops() {
                for (i, elem) in [ELEM_MODE_WATCH, ELEM_MODE_DOWNLOAD].into_iter().enumerate() {
                    if let Some(lay) = self.mode_lays.get(i) {
                        let r = widgets::strip_pill_rect(lay, my, STRIP_H);
                        f.stop(
                            p,
                            Stop {
                                key: self.key(elem),
                                rect: r,
                                rest_rect: r,
                                clip: panel,
                                hover: Hover::Focus,
                                activate: Activate::Immediate,
                            },
                        );
                    }
                }
                for (i, (flt, _)) in self.filters.iter().enumerate() {
                    if let Some(lay) = self.filter_lays.get(i) {
                        let r = widgets::strip_pill_rect(lay, cy, STRIP_H);
                        f.stop(
                            p,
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
                for (i, elem) in [ELEM_SORT_SCORE, ELEM_SORT_SEEDS, ELEM_SORT_NEWEST]
                    .into_iter()
                    .enumerate()
                {
                    if let Some(lay) = self.sort_lays.get(i) {
                        let r = widgets::strip_pill_rect(lay, cy, STRIP_H);
                        f.stop(
                            p,
                            Stop {
                                key: self.key(elem),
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

        // Native TableView
        self.table.draw(p, table_r, f.measure);
        if f.records_stops() {
            let entry = self.entry;
            self.table.visible_row_frames(table_r, |idx, rect| {
                f.stop(
                    p,
                    Stop {
                        key: FocusKey {
                            entry,
                            elem: ELEM_ROW_BASE + idx as u32,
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
