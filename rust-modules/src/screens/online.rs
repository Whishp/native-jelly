//! The Online tab: Native Jelly `HomeScreen`-identical Hero Billboard + Poster Shelves,
//! paired with a Native Jelly `SearchScreen`-identical online search view, powered by the
//! user's `videolibarr` server (TMDB & CUB catalogs).
//!
//! Layout & visual grammar mirror `screens::home` (`AmbientWash` + full-bleed backdrop +
//! `landing_hero::base_scrim_ramp` + `widgets::hero_scrim` + bottom-anchored title/meta/synopsis +
//! `ControlPalette::ambient` hero actions + `PageDots` + peeking poster shelf + smooth `snap 0↔1`
//! dive), with only the essential Online options layered cleanly in Native Jelly's exact style:
//! - Plated `TabStrip` (`TMDB` | `CUB`) on the right side of the hero action row
//! - Native `CircleButton` (`Icon::Search`) opening the native online search view
//! - Native `CircleButton` (`Icon::Server`) opening Videolibarr Settings
use std::borrow::Cow;
use std::ffi::CString;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::online::{ApiError, OnlineCard, OnlineKind, OnlineShelf, OnlineSource};
use crate::screens::registry::{
    AppFx, AppLike, ContentReq, HomeTab, OnlineCmd, OnlineDetailArg,
};
use crate::ui::card_row::{self, CardRow, RowStyle, TileLabel};
use crate::ui::consts::{
    CARD_DY, CARD_H, CARD_W, CONTENT_Y, GAP, GLOW_PAD, GRID_TOP_Y, K_SCROLL, MARGIN_X, MARGIN_Y,
    PEEK_Y, SCR_H, SCR_W, TITLE_DY,
};
use crate::ui::frame::Budget;
use crate::ui::icons::Icon;
use crate::ui::label::{Label, VAlign};
use crate::ui::landing_hero::{
    base_scrim_ramp, stack_top as hero_stack_top, COL_W as HERO_COL_W,
    TEXT_BOTTOM as HERO_TEXT_BOTTOM,
};
use crate::ui::screen::{
    Activate, At, AxisMask, By, Dir, DrawFrame, EdgeRule, ElemKind, FocusTarget, Focusable,
    GroupKind, GroupSpec, Hover, Link, Placed, RenderStrategy, Screen, ScreenEvent, Seat, Step,
    Stop,
};
use crate::ui::text_buffer::TextBuffer;
use crate::ui::text_view::TextView;
use crate::ui::theme::{self, space};
use crate::ui::tile::{TileFacts, TileKind};
use crate::ui::value_chip::ValueChip;
use crate::ui::widgets::{
    self, AmbientWash, Art, Button, CircleButton, ControlPalette, CtlPop, PageDots, PageGround,
    SelMark, StatusKind, StatusOverlay, StripLay, TabGround, TabStrip, WashArt, WashRamp,
};
use crate::ui::{hero_alpha, on_axis, Env, Painter, Rect, Spring, View};
use nj_machine::machine::{
    Canon, Cx, Delivery, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent,
    InputKind, InstanceId, Key, LogicalState, Machine, MachineId, Measure, TextEdit,
};
use nj_machine::present::{PresentEvent, Provenance};

pub(crate) const NAME: &str = "online";
pub(crate) const SHAPE: &str =
    "Online{configured:bool,busy:bool,landed:bool,failed:bool,searching:bool,rows:u32,scroll:f32}";

// ---- Home-identical hero & snap constants -------------------------------------------------------

const HERO_MAX: usize = 6;
const HERO_AUTO_S: f32 = 8.0;
const HERO_FLIP_CD: f32 = 0.35;
const K_SNAP: f32 = 150.0;
const K_SLIDE: f32 = 130.0;
const HERO_SLIDE_REST_PX: f32 = 0.5;
const SNAP_REST_POS: f32 = 0.002;
const SNAP_REST_VEL: f32 = 0.01;
const HERO_ART_CULL: f32 = 0.996;

const HERO_ROW_Y: f32 = HERO_TEXT_BOTTOM + space::MD;
const HERO_CTRL_D: f32 = StatusOverlay::CTRL_H;
const HERO_CTRL_GAP: f32 = widgets::CTRL_GAP;
const HERO_PAGER_D: f32 = HERO_CTRL_D * widgets::DISC_ICON_RATIO;
const HERO_PAGER_BEARING: f32 = HERO_PAGER_D * crate::ui::icons::ink_x(Icon::Chevron).0;
const HERO_PAGER_PAD: f32 = HERO_CTRL_GAP - HERO_PAGER_BEARING;
const HERO_ICON_RATIO: f32 = 1.15;
const HERO_ICON_GAP: f32 = 12.0;

// ---- Search-identical geometry (`screens/search/layout.rs`) -------------------------------------

const SEARCH_FIELD: Rect = Rect::new(MARGIN_X, 138.0, SCR_W - 2.0 * MARGIN_X, 80.0);
const SEARCH_SCOPE_Y: f32 = SEARCH_FIELD.y + SEARCH_FIELD.h + 12.0;
const SEARCH_CONTENT_TOP: f32 = 300.0;
const SEARCH_HEAD_TO_ROW: f32 = 60.0;
const CARET_W: f32 = 5.0;
const BLINK_US: u32 = 530_000;

// ---- Focus groups & elements --------------------------------------------------------------------

const HERO_GROUP: GroupId = GroupId(0x4F4E_4C01);
const STATUS_GROUP: GroupId = GroupId(0x4F4E_4C02);
const SEARCH_FIELD_GROUP: GroupId = GroupId(0x4F4E_4C03);
const SEARCH_CLEAR_GROUP: GroupId = GroupId(0x4F4E_4C04);

const ACTION_BTN_OVERLAY: u32 = 1;
const HERO_PLAY_ELEM: u32 = 10;
const HERO_INFO_ELEM: u32 = 11;
const SOURCE_TMDB_ELEM: u32 = 12;
const SOURCE_CUB_ELEM: u32 = 13;
const SEARCH_ELEM: u32 = 14;
const SETTINGS_ELEM: u32 = 15;
const SEARCH_FIELD_ELEM: u32 = 20;
const SEARCH_CLEAR_ELEM: u32 = 21;

const FIRST_ELEM: u32 = 64;

fn shelf_group(i: usize) -> GroupId {
    GroupId(0x4F4E_4C10 + i as u32)
}

const HERO_ELEMS: [u32; 6] = [
    HERO_PLAY_ELEM,
    HERO_INFO_ELEM,
    SOURCE_TMDB_ELEM,
    SOURCE_CUB_ELEM,
    SEARCH_ELEM,
    SETTINGS_ELEM,
];

fn hero_elem_index(elem: u32) -> Option<usize> {
    HERO_ELEMS.iter().position(|&e| e == elem)
}

// ---- Geometry helpers ---------------------------------------------------------------------------

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn hero_pill_w(measure: &dyn Measure, label: &std::ffi::CStr) -> f32 {
    theme::size::BODY as f32 * HERO_ICON_RATIO
        + HERO_ICON_GAP
        + measure.width(label, theme::size::BODY, true)
        + widgets::BTN_PILL_AIR
}

fn card_x(col: usize, scroll: f32) -> f32 {
    MARGIN_X + col as f32 * (CARD_W + GAP) - scroll
}

fn heading_y(row_y: f32, lift: f32) -> f32 {
    row_y - TITLE_DY - lift
}

fn shelf_top_settled(row: usize, focus_row: usize) -> f32 {
    card_row::settled_top(row, Some(focus_row), card_row::ROW_PITCH_FIXED)
}

fn row_reveal_band(top: f32) -> (f32, f32) {
    let lo = top + GRID_TOP_Y + CARD_DY + CARD_H + 96.0 - (SCR_H - MARGIN_Y);
    (lo, top)
}

fn grid_max_scroll(rows: usize) -> f32 {
    let n = rows.max(1);
    let h = card_row::settled_top(n, Some(n - 1), card_row::ROW_PITCH_FIXED);
    (h - (SCR_H - CONTENT_Y) + 60.0).max(0.0)
}

fn search_block_h(expansion: f32) -> f32 {
    SEARCH_HEAD_TO_ROW
        + CARD_H
        + crate::ui::consts::UNDER_LABEL_AIR
        + card_row::under_band(expansion)
}

fn search_shelf_top(index: usize, rows: &[Row]) -> f32 {
    SEARCH_CONTENT_TOP
        + rows
            .iter()
            .take(index)
            .map(|r| search_block_h(r.motion.band_expand()))
            .sum::<f32>()
}

fn search_reveal_shelf(scroll: f32, rows: &[Row], focused: usize) -> f32 {
    if focused >= rows.len() {
        return 0.0;
    }
    let origin = SEARCH_CONTENT_TOP
        + (0..focused)
            .map(|i| search_block_h(if i == focused { 1.0 } else { 0.0 }))
            .sum::<f32>();
    let total_h = SEARCH_CONTENT_TOP
        + (0..rows.len())
            .map(|i| search_block_h(if i == focused { 1.0 } else { 0.0 }))
            .sum::<f32>()
        + MARGIN_Y;
    card_row::reveal(
        scroll,
        origin + search_block_h(1.0) - (SCR_H - MARGIN_Y),
        origin - SEARCH_CONTENT_TOP,
        (total_h - SCR_H).max(0.0),
    )
}

fn art_rect(tex: (u32, f32, f32), snap: f32, dx: f32) -> Rect {
    Rect::new(dx, -snap * (SCR_H - 120.0), SCR_W, SCR_H).cover(tex.1, tex.2)
}

fn hero_ramp(hero_a: f32) -> WashRamp {
    let [y0, knee, mid, foot] = base_scrim_ramp(hero_a);
    WashRamp {
        ink: theme::scrim(1.0),
        stops: [(y0, 0.0), (knee, mid), (SCR_H, foot)],
    }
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

fn hero_content(card: &OnlineCard, p: Painter, dx: f32, measure: &dyn Measure) {
    if !on_axis(MARGIN_X + dx, HERO_COL_W, SCR_W, 0.0) {
        return;
    }
    let title = card.display_title();
    let title_view = TextView::new(title, theme::size::HERO, theme::TEXT_PRIMARY)
        .bold()
        .with_measure(measure)
        .leading(82.0)
        .max_lines(2);
    let title_h = title_view.measure_h(HERO_COL_W).max(76.0);

    let mut meta_parts: Vec<String> = Vec::new();
    meta_parts.push(match card.kind {
        OnlineKind::Movie => "Фильм".into(),
        OnlineKind::Series => "Сериал".into(),
    });
    if let Some(y) = card.year {
        meta_parts.push(y.to_string());
    }
    if card.rating > 0.0 {
        meta_parts.push(format!("{:.1}", card.rating));
    }
    let meta = meta_parts.join(" \u{b7} ");
    let meta_view = TextView::new(&meta, theme::size::BODY, theme::TEXT_SECONDARY)
        .with_measure(measure)
        .max_lines(1);
    let meta_h = meta_view.measure_h(HERO_COL_W);

    let synopsis = (!card.overview.is_empty())
        .then(|| crate::ui::hero_synopsis(&card.overview, "").with_measure(measure));
    let synopsis_h = synopsis
        .as_ref()
        .map(|v| space::SM + v.measure_h(HERO_COL_W))
        .unwrap_or(0.0);

    let mut y = hero_stack_top(title_h, meta_h, synopsis_h).max(widgets::TOP_BAR_BOTTOM + space::MD);
    title_view.draw(p, Rect::new(MARGIN_X, y, HERO_COL_W, 0.0));
    y += title_h + space::MD;
    meta_view.draw(p, Rect::new(MARGIN_X, y, HERO_COL_W, 0.0));
    y += meta_h;
    if let Some(view) = synopsis {
        view.draw(p, Rect::new(MARGIN_X, y + space::SM, HERO_COL_W, 0.0));
    }
}

struct Row {
    key: String,
    title: String,
    count_label: String,
    cards: Vec<OnlineCard>,
    elems: Vec<u32>,
    motion: CardRow,
}

// ---- Screen -------------------------------------------------------------------------------------

pub(crate) struct OnlineScreen {
    entry: EntryId,
    instance: InstanceId,
    configured: bool,
    source: OnlineSource,
    last_url: String,
    covered: bool,

    // Async requests
    shelves_rx: Option<Receiver<Result<Vec<OnlineShelf>, ApiError>>>,
    search_rx: Option<Receiver<Result<Vec<OnlineCard>, ApiError>>>,
    landed: bool,
    failed: Option<String>,
    wait: widgets::PageWait,
    next_elem: u32,

    // Catalog & hero carousel
    base_shelves: Vec<OnlineShelf>,
    heroes: Vec<OnlineCard>,
    hero_idx: usize,
    outgoing_hero: Option<OnlineCard>,
    hero_slide: Spring,
    hero_dir: f32,
    hero_flip_cd: f32,
    hero_auto: f32,
    hero_tex: (u32, f32, f32),
    outgoing_tex: (u32, f32, f32),
    hero_art: Spring,
    outgoing_art: Spring,
    hero_keyed_id: Option<i64>,

    // Home-like snap continuum + shelves
    rows: Vec<Row>,
    snap: Spring,
    snap_target: f32,
    scroll: Spring,
    scroll_target: f32,
    hero_pop: CtlPop<4>, // 0=Play, 1=Info, 2=Search, 3=Settings
    source_tabs: TabStrip,
    source_pop: CtlPop<1>,
    source_lays: Vec<StripLay>,
    source_origin_x: f32,
    wash: AmbientWash,
    ground: PageGround,

    // Native Search mode (opened via Search CircleButton)
    searching: bool,
    search_query: String,
    search_results: Option<Vec<OnlineCard>>,
    editing_search: Option<TextBuffer>,
    search_rows: Vec<Row>,
    search_scroll: Spring,
    search_scroll_target: f32,
    blink_us: u32,
}

impl OnlineScreen {
    pub(crate) fn new(entry: EntryId, instance: InstanceId) -> Self {
        let cfg = crate::online::config_current();
        Self {
            entry,
            instance,
            configured: cfg.is_configured(),
            source: OnlineSource::Tmdb,
            last_url: cfg.normalized_url(),
            covered: false,
            shelves_rx: None,
            search_rx: None,
            landed: false,
            failed: None,
            wait: Default::default(),
            next_elem: FIRST_ELEM,
            base_shelves: Vec::new(),
            heroes: Vec::new(),
            hero_idx: 0,
            outgoing_hero: None,
            hero_slide: Spring::at(1.0),
            hero_dir: 1.0,
            hero_flip_cd: 0.0,
            hero_auto: HERO_AUTO_S,
            hero_tex: (0, 0.0, 0.0),
            outgoing_tex: (0, 0.0, 0.0),
            hero_art: Spring::at(0.0),
            outgoing_art: Spring::at(0.0),
            hero_keyed_id: None,
            rows: Vec::new(),
            snap: Spring::at(0.0),
            snap_target: 0.0,
            scroll: Spring::at(0.0),
            scroll_target: 0.0,
            hero_pop: CtlPop::new(),
            source_tabs: TabStrip::new(),
            source_pop: CtlPop::new(),
            source_lays: Vec::new(),
            source_origin_x: SCR_W - MARGIN_X - 420.0,
            wash: AmbientWash::flat(theme::SURFACE_APP),
            ground: PageGround::new(),
            searching: false,
            search_query: String::new(),
            search_results: None,
            editing_search: None,
            search_rows: Vec::new(),
            search_scroll: Spring::at(0.0),
            search_scroll_target: 0.0,
            blink_us: 0,
        }
    }

    fn key(&self, elem: u32) -> FocusKey<u32> {
        FocusKey {
            entry: self.entry,
            elem,
        }
    }

    fn has_content(&self) -> bool {
        self.configured && !self.rows.is_empty()
    }

    fn selected_hero(&self) -> Option<&OnlineCard> {
        self.heroes.get(self.hero_idx).or_else(|| self.heroes.first())
    }

    fn slide_offsets(&self) -> Option<(f32, f32)> {
        self.outgoing_hero.as_ref()?;
        let t = self.hero_slide.pos.clamp(0.0, 1.0);
        let out_x = -self.hero_dir * t * SCR_W;
        let in_x = self.hero_dir * (1.0 - t) * SCR_W;
        Some((out_x, in_x))
    }

    fn flip_hero(&mut self, dir: i32) -> bool {
        let n = self.heroes.len();
        if n <= 1 || self.hero_flip_cd > 0.0 {
            return false;
        }
        let prev = self.heroes.get(self.hero_idx).cloned();
        self.hero_idx = (self.hero_idx as i32 + dir.signum()).rem_euclid(n as i32) as usize;
        self.outgoing_hero = prev;
        self.hero_dir = dir.signum() as f32;
        self.hero_slide.jump(0.0);
        self.hero_flip_cd = HERO_FLIP_CD;
        self.hero_auto = HERO_AUTO_S;
        true
    }

    fn sync_config<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        let cfg = crate::online::config_current();
        let now_cfg = cfg.is_configured();
        let now_url = cfg.normalized_url();
        if now_cfg != self.configured || now_url != self.last_url {
            self.configured = now_cfg;
            self.last_url = now_url;
            self.base_shelves.clear();
            self.heroes.clear();
            self.rows.clear();
            self.landed = false;
            self.failed = None;
            self.snap_target = 0.0;
            self.snap.jump(0.0);
            if self.configured {
                self.request_shelves(fx);
            }
            fx.invalidate(Provenance::Input);
        }
    }

    fn request_shelves<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if !self.configured || self.shelves_rx.is_some() {
            return;
        }
        let (reply, rx) = mpsc::channel();
        self.shelves_rx = Some(rx);
        self.failed = None;
        let source = self.source;
        fx.push(Fx::App(AppFx::Online(OnlineCmd::LoadShelves {
            source,
            reply,
        })));
    }

    fn switch_source<H: AppLike>(&mut self, next: OnlineSource, fx: &mut Effects<'_, H>) {
        if self.source == next {
            return;
        }
        self.source = next;
        self.shelves_rx = None;
        self.landed = false;
        self.failed = None;
        self.base_shelves.clear();
        self.heroes.clear();
        self.outgoing_hero = None;
        self.hero_idx = 0;
        self.hero_keyed_id = None;
        self.rows.clear();
        self.snap_target = 0.0;
        self.snap.jump(0.0);
        self.scroll_target = 0.0;
        self.scroll.jump(0.0);
        self.request_shelves(fx);
        fx.invalidate(Provenance::Input);
    }

    fn request_search<H: AppLike>(&mut self, query: String, fx: &mut Effects<'_, H>) {
        let q = query.trim().to_owned();
        if q.is_empty() {
            self.search_query.clear();
            self.search_results = None;
            self.rebuild_search_rows();
            fx.invalidate(Provenance::Input);
            return;
        }
        self.search_query = q.clone();
        let (reply, rx) = mpsc::channel();
        self.search_rx = Some(rx);
        fx.push(Fx::App(AppFx::Online(OnlineCmd::Search {
            query: q,
            reply,
        })));
        fx.invalidate(Provenance::Input);
    }

    fn keyboard<H: AppLike>(&self, up: bool, fx: &mut Effects<'_, H>) {
        fx.push(Fx::Deliver(
            MachineId::Instance(self.instance),
            Delivery::Keyboard { up },
        ));
        fx.invalidate(Provenance::Input);
    }

    fn enter_search<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        self.searching = true;
        self.search_scroll.jump(0.0);
        self.search_scroll_target = 0.0;
        self.editing_search = Some(TextBuffer::new(self.search_query.clone(), usize::MAX));
        self.blink_us = 0;
        self.keyboard(true, fx);
        fx.seat(FocusTarget::Elem(self.key(SEARCH_FIELD_ELEM)));
    }

    fn exit_search<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if self.editing_search.take().is_some() {
            self.keyboard(false, fx);
        }
        self.searching = false;
        self.snap_target = 0.0;
        fx.seat(FocusTarget::Elem(self.key(HERO_PLAY_ELEM)));
        fx.invalidate(Provenance::Input);
    }

    fn close_keyboard<H: AppLike>(&mut self, submit: bool, fx: &mut Effects<'_, H>) {
        let Some(buf) = self.editing_search.take() else {
            return;
        };
        self.keyboard(false, fx);
        if submit {
            self.request_search(buf.text().to_owned(), fx);
        } else {
            fx.invalidate(Provenance::Input);
        }
    }

    fn rebuild_rows(&mut self) {
        let mut prev = std::mem::take(&mut self.rows);
        let mut take_motion = |key: &str| -> CardRow {
            prev.iter()
                .position(|r| r.key == key)
                .map(|i| prev.remove(i).motion)
                .unwrap_or_else(CardRow::new)
        };
        for shelf in &self.base_shelves {
            if shelf.items.is_empty() {
                continue;
            }
            let elems = (0..shelf.items.len())
                .map(|_| {
                    let e = self.next_elem;
                    self.next_elem += 1;
                    e
                })
                .collect();
            let motion = take_motion(&shelf.key);
            self.rows.push(Row {
                key: shelf.key.clone(),
                title: shelf.title.clone(),
                count_label: String::new(),
                cards: shelf.items.clone(),
                elems,
                motion,
            });
        }

        // Populate hero billboard candidates from the leading shelves (prefer cards with backdrop).
        let mut heroes: Vec<OnlineCard> = Vec::new();
        for shelf in &self.base_shelves {
            for card in &shelf.items {
                if !card.backdrop.is_empty()
                    && !heroes.iter().any(|h| h.tmdb_id == card.tmdb_id && h.kind == card.kind)
                {
                    heroes.push(card.clone());
                    if heroes.len() >= HERO_MAX {
                        break;
                    }
                }
            }
            if heroes.len() >= HERO_MAX {
                break;
            }
        }
        if heroes.is_empty() {
            if let Some(first) = self.base_shelves.first() {
                heroes.extend(first.items.iter().take(HERO_MAX).cloned());
            }
        }
        self.heroes = heroes;
        if self.hero_idx >= self.heroes.len() {
            self.hero_idx = 0;
        }
        self.layout_grid();
    }

    fn rebuild_search_rows(&mut self) {
        self.search_rows.clear();
        let Some(ref items) = self.search_results else {
            return;
        };
        let movies: Vec<OnlineCard> = items
            .iter()
            .filter(|c| c.kind == OnlineKind::Movie)
            .cloned()
            .collect();
        let shows: Vec<OnlineCard> = items
            .iter()
            .filter(|c| c.kind == OnlineKind::Series)
            .cloned()
            .collect();
        for (key, title, cards) in [
            ("search_movies", "Фильмы", movies),
            ("search_shows", "Сериалы", shows),
        ] {
            if cards.is_empty() {
                continue;
            }
            let count = cards.len();
            let elems = (0..count)
                .map(|_| {
                    let e = self.next_elem;
                    self.next_elem += 1;
                    e
                })
                .collect();
            self.search_rows.push(Row {
                key: key.into(),
                title: title.into(),
                count_label: format!("{count}"),
                cards,
                elems,
                motion: CardRow::new(),
            });
        }
        self.search_scroll_target = 0.0;
        self.search_scroll.jump(0.0);
    }

    fn layout_grid(&mut self) {
        let top = PEEK_Y + (GRID_TOP_Y - PEEK_Y) * self.snap.pos;
        let mut flow = 0.0;
        for row in &mut self.rows {
            row.motion.base_y = top + flow - self.scroll.pos * self.snap.pos;
            flow += card_row::ROW_PITCH_FIXED + row.motion.under_band();
        }
    }

    fn eff_scroll_x(&self, row: usize) -> f32 {
        self.rows[row].motion.scroll_x() * self.snap.pos
    }

    fn shelf_on_screen(&self, row: usize) -> bool {
        let shelf = &self.rows[row].motion;
        let top = heading_y(shelf.base_y, shelf.lift());
        let bottom = shelf.base_y + CARD_H + shelf.under_band();
        on_axis(top, bottom - top, SCR_H, 0.0)
    }

    fn active_rows(&self) -> &[Row] {
        if self.searching {
            &self.search_rows
        } else {
            &self.rows
        }
    }

    fn locate(&self, elem: u32) -> Option<(usize, usize)> {
        self.active_rows()
            .iter()
            .enumerate()
            .find_map(|(r, row)| row.elems.iter().position(|&e| e == elem).map(|c| (r, c)))
    }

    // ---- Hero action row geometry (shared by place & draw) --------------------------------------

    fn ensure_source_lays(&mut self, measure: &dyn Measure) {
        // Compute plated TabStrip ["TMDB", "CUB"] right-aligned before the two CircleButtons.
        let raw_lays = widgets::strip_layout_measured(
            ["TMDB", "CUB"].into_iter().map(str::to_owned),
            widgets::STRIP_PAD,
            theme::size::BODY,
            widgets::STRIP_GAP,
            measure,
        );
        let strip_w = match (raw_lays.first(), raw_lays.last()) {
            (Some(first), Some(last)) => {
                let r0 = widgets::strip_pill_rect(first, 0.0, HERO_CTRL_D);
                let r1 = widgets::strip_pill_rect(last, 0.0, HERO_CTRL_D);
                (r1.x + r1.w) - r0.x
            }
            _ => 220.0,
        };
        // Right cluster: [TMDB | CUB] + gap + (Search) + gap + (Settings) flush to SCR_W - MARGIN_X
        let right_edge = SCR_W - MARGIN_X;
        let settings_x = right_edge - HERO_CTRL_D;
        let search_x = settings_x - HERO_CTRL_GAP - HERO_CTRL_D;
        let strip_left = search_x - HERO_CTRL_GAP - strip_w;
        self.source_origin_x = strip_left;
        self.source_lays = widgets::strip_layout_measured(
            ["TMDB", "CUB"].into_iter().map(str::to_owned),
            strip_left + widgets::STRIP_PAD,
            theme::size::BODY,
            widgets::STRIP_GAP,
            measure,
        );
    }

    fn hero_control_rect(&self, elem: u32, measure: &dyn Measure) -> Option<Rect> {
        let play_w = hero_pill_w(measure, c"Смотреть");
        let play = Rect::new(MARGIN_X, HERO_ROW_Y, play_w, HERO_CTRL_D);
        let info = Rect::new(play.x + play.w + HERO_CTRL_GAP, HERO_ROW_Y, HERO_CTRL_D, HERO_CTRL_D);
        let right_edge = SCR_W - MARGIN_X;
        let settings = Rect::new(right_edge - HERO_CTRL_D, HERO_ROW_Y, HERO_CTRL_D, HERO_CTRL_D);
        let search = Rect::new(
            settings.x - HERO_CTRL_GAP - HERO_CTRL_D,
            HERO_ROW_Y,
            HERO_CTRL_D,
            HERO_CTRL_D,
        );
        match elem {
            HERO_PLAY_ELEM => Some(play),
            HERO_INFO_ELEM => Some(info),
            SOURCE_TMDB_ELEM => self
                .source_lays
                .first()
                .map(|l| widgets::strip_pill_rect(l, HERO_ROW_Y, HERO_CTRL_D))
                .or_else(|| Some(Rect::new(search.x - 220.0, HERO_ROW_Y, 100.0, HERO_CTRL_D))),
            SOURCE_CUB_ELEM => self
                .source_lays
                .get(1)
                .map(|l| widgets::strip_pill_rect(l, HERO_ROW_Y, HERO_CTRL_D))
                .or_else(|| Some(Rect::new(search.x - 110.0, HERO_ROW_Y, 96.0, HERO_CTRL_D))),
            SEARCH_ELEM => Some(search),
            SETTINGS_ELEM => Some(settings),
            _ => None,
        }
    }

    fn search_clear_rect(&self, measure: &dyn Measure) -> Option<Rect> {
        if !self.searching || self.search_query.is_empty() {
            return None;
        }
        let w = ValueChip::width(measure, c"Очистить", c"", None);
        Some(Rect::new(
            SCR_W - MARGIN_X - w,
            SEARCH_SCOPE_Y - 8.0,
            w,
            48.0,
        ))
    }

    fn search_tile_rect(&self, row: usize, col: usize, at: At) -> Rect {
        let scroll = if at == At::Drawn {
            self.search_scroll.pos
        } else {
            self.search_scroll_target
        };
        let origin = search_shelf_top(row, &self.search_rows);
        card_row::tile_rect(
            col,
            MARGIN_X,
            CARD_W + GAP,
            self.search_rows[row].motion.scroll_x(),
            origin + SEARCH_HEAD_TO_ROW - scroll,
            (CARD_W, CARD_H),
        )
    }

    fn grid_tile_rect(&self, row: usize, col: usize, at: At, focus_row: usize) -> Rect {
        let snap = if at == At::Drawn {
            self.snap.pos
        } else {
            self.snap_target
        };
        let y = if at == At::Drawn {
            self.rows[row].motion.base_y
        } else {
            GRID_TOP_Y + shelf_top_settled(row, focus_row) - self.scroll_target
        };
        Rect::new(
            card_x(col, self.rows[row].motion.scroll_x() * snap),
            y + CARD_DY,
            CARD_W,
            CARD_H,
        )
    }

    fn overlay(&self, ms: u32) -> StatusOverlay<'static> {
        if !self.configured {
            StatusOverlay::new(Rect::FULL, c"Videolibarr не настроен", StatusKind::Empty)
                .reason(c"Укажите URL сервера Videolibarr в настройках для онлайн-просмотра.")
                .action(c"Настроить Videolibarr")
        } else if self.shelves_rx.is_some() && !self.landed {
            StatusOverlay::new(Rect::FULL, c"Загрузка каталога…", StatusKind::Working).phase(ms)
        } else if self.failed.is_some() {
            StatusOverlay::new(
                Rect::FULL,
                c"Не удалось загрузить каталог Videolibarr",
                StatusKind::Failed,
            )
            .page(Icon::ServerBadgeMinus)
            .reason(c"Проверьте, что сервер Videolibarr доступен в локальной сети.")
            .action(c"Повторить")
            .phase(ms)
        } else {
            StatusOverlay::new(Rect::FULL, c"Каталог пуст", StatusKind::Empty)
                .reason(c"Проверьте настройки TMDB / CUB на сервере Videolibarr.")
                .action(c"Обновить")
        }
    }

    fn overlay_action_rect(&self, measure: &dyn Measure) -> Option<Rect> {
        if self.searching || self.has_content() {
            return None;
        }
        self.overlay(0).action_frame_measured(measure)
    }

    // ---- Async polling --------------------------------------------------------------------------

    fn poll<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if let Some(rx) = &self.shelves_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.shelves_rx = None;
                    match res {
                        Ok(shelves) => {
                            let first_landing = !self.landed;
                            self.base_shelves = shelves;
                            self.landed = true;
                            self.failed = None;
                            self.rebuild_rows();
                            if first_landing && self.has_content() && !self.searching {
                                fx.seat(FocusTarget::Elem(self.key(HERO_PLAY_ELEM)));
                            }
                        }
                        Err(e) => {
                            self.failed = Some(e.message());
                        }
                    }
                    fx.invalidate(Provenance::Landing(fx.from()));
                }
                Err(TryRecvError::Disconnected) => {
                    self.shelves_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.search_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.search_rx = None;
                    match res {
                        Ok(items) => {
                            self.search_results = Some(items);
                            self.rebuild_search_rows();
                        }
                        Err(e) => {
                            nj_base::eventlog::log(&format!(
                                "online: search failed: {}",
                                e.message()
                            ));
                        }
                    }
                    fx.invalidate(Provenance::Landing(fx.from()));
                }
                Err(TryRecvError::Disconnected) => {
                    self.search_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn bind_hero_art(&mut self) {
        let srv = crate::online::server_id().raw();
        if self.snap.pos < HERO_ART_CULL && !self.searching {
            self.hero_tex = self
                .selected_hero()
                .filter(|c| !c.backdrop.is_empty())
                .map(|c| widgets::resolve_tex_wh_on(srv, &c.backdrop, 1280, 720, 0))
                .unwrap_or((0, 0.0, 0.0));
            self.outgoing_tex = self
                .outgoing_hero
                .as_ref()
                .filter(|c| !c.backdrop.is_empty())
                .map(|c| widgets::resolve_tex_wh_on(srv, &c.backdrop, 1280, 720, 0))
                .unwrap_or((0, 0.0, 0.0));
        } else {
            self.hero_tex = (0, 0.0, 0.0);
            self.outgoing_tex = (0, 0.0, 0.0);
        }
        let cur_id = self.selected_hero().map(|c| c.tmdb_id);
        if cur_id != self.hero_keyed_id {
            nj_gfx::gfx::control_ground_invalidate();
            self.outgoing_art.jump(self.hero_art.pos);
            self.hero_art.jump(f32::from(self.hero_tex.0 != 0));
            self.hero_keyed_id = cur_id;
        }
    }

    fn prefetch_hero_neighbours(&self) {
        if self.snap.pos >= 0.05 || self.searching || self.heroes.len() <= 1 {
            return;
        }
        let srv = crate::online::server_id().raw();
        let n = self.heroes.len();
        for step in [1isize, -1isize] {
            let idx = (self.hero_idx as isize + step).rem_euclid(n as isize) as usize;
            if let Some(h) = self.heroes.get(idx) {
                if !h.backdrop.is_empty() {
                    let _ = widgets::resolve_tex_wh_on(srv, &h.backdrop, 1280, 720, 0);
                }
            }
        }
    }

    // ---- Activation & Tick ----------------------------------------------------------------------

    fn activate<H: AppLike>(&mut self, elem: u32, fx: &mut Effects<'_, H>) {
        if elem >= crate::ui::dispatch::STRIP_BASE {
            let request = match HomeTab::from_strip_elem(elem) {
                Some(HomeTab::Online) => return,
                Some(tab) => ContentReq::MainTab(tab),
                None if elem == crate::ui::dispatch::STRIP_BASE + 4 => ContentReq::Account,
                None => return,
            };
            if self.editing_search.take().is_some() {
                self.keyboard(false, fx);
            }
            fx.push(Fx::App(AppFx::Content(request)));
            return;
        }
        match elem {
            HERO_PLAY_ELEM | HERO_INFO_ELEM => {
                if let Some(card) = self.selected_hero().cloned() {
                    fx.push(Fx::App(AppFx::Content(ContentReq::OpenOnlineDetail(
                        OnlineDetailArg { card },
                    ))));
                }
            }
            SOURCE_TMDB_ELEM => self.switch_source(OnlineSource::Tmdb, fx),
            SOURCE_CUB_ELEM => self.switch_source(OnlineSource::Cub, fx),
            SEARCH_ELEM => self.enter_search(fx),
            SETTINGS_ELEM => {
                fx.push(Fx::App(AppFx::Content(ContentReq::OpenVideolibarrSettings)));
            }
            SEARCH_FIELD_ELEM => {
                if self.editing_search.is_some() {
                    self.close_keyboard(true, fx);
                } else {
                    self.editing_search =
                        Some(TextBuffer::new(self.search_query.clone(), usize::MAX));
                    self.blink_us = 0;
                    self.keyboard(true, fx);
                }
            }
            SEARCH_CLEAR_ELEM => {
                self.search_query.clear();
                self.search_results = None;
                self.rebuild_search_rows();
                fx.seat(FocusTarget::Elem(self.key(SEARCH_FIELD_ELEM)));
                fx.invalidate(Provenance::Input);
            }
            ACTION_BTN_OVERLAY => {
                if !self.configured {
                    fx.push(Fx::App(AppFx::Content(ContentReq::OpenVideolibarrSettings)));
                } else {
                    self.shelves_rx = None;
                    self.request_shelves(fx);
                    fx.invalidate(Provenance::Input);
                }
            }
            _ => {
                if let Some((row, col)) = self.locate(elem) {
                    let card = self.active_rows()[row].cards[col].clone();
                    fx.push(Fx::App(AppFx::Content(ContentReq::OpenOnlineDetail(
                        OnlineDetailArg { card },
                    ))));
                }
            }
        }
    }

    fn tick<H: AppLike>(
        &mut self,
        t: nj_machine::machine::Tick,
        cx: &Cx<'_, H>,
        fx: &mut Effects<'_, H>,
    ) {
        let dt = t.dt();
        self.sync_config(fx);
        self.poll(fx);
        self.wait.tick(
            self.configured && !self.landed && self.shelves_rx.is_some(),
            t,
            &mut fx.present(),
        );

        let cur_elem = cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);

        if self.searching {
            self.blink_us = (self.blink_us.wrapping_add((dt * 1_000_000.0) as u32)) % (BLINK_US * 2);
            let focus = cur_elem.and_then(|e| self.locate(e));
            for (i, row) in self.search_rows.iter_mut().enumerate() {
                let col = focus.filter(|(r, _)| *r == i).map(|(_, c)| c);
                row.motion.update(row.elems.len(), col, &RowStyle::HOME, dt);
            }
            self.ground.key(None, PageGround::CARD_W, dt);
            let mut present = fx.present();
            nj_machine::motion::spring(
                &mut self.search_scroll.pos,
                &mut self.search_scroll.vel,
                self.search_scroll_target,
                K_SCROLL,
                t,
                &mut present,
            );
            return;
        }

        // Home-identical hero + snap + grid tick
        self.ensure_source_lays(cx.measure);

        if self.rows.is_empty() {
            self.snap_target = 0.0;
            self.snap.jump(0.0);
        }

        self.hero_flip_cd = (self.hero_flip_cd - dt).max(0.0);
        if self.outgoing_hero.is_some() {
            self.hero_slide.step(1.0, K_SLIDE, dt);
            if (1.0 - self.hero_slide.pos).abs() * SCR_W < HERO_SLIDE_REST_PX {
                self.hero_slide.jump(1.0);
                self.outgoing_hero = None;
            }
        }
        if !self.covered && self.snap.pos < 0.05 && self.heroes.len() > 1 {
            self.hero_auto -= dt;
            if self.hero_auto <= 0.0 {
                self.hero_flip_cd = 0.0;
                self.flip_hero(1);
            }
        } else {
            self.hero_auto = HERO_AUTO_S;
        }

        self.snap.step(
            if self.rows.is_empty() { 0.0 } else { self.snap_target },
            K_SNAP,
            dt,
        );
        let snap_moving = (self.snap.pos - self.snap_target).abs() > SNAP_REST_POS
            || self.snap.vel.abs() > SNAP_REST_VEL;

        // Hero buttons & source TabStrip springs
        let hero_ctl_pop = match cur_elem {
            Some(HERO_PLAY_ELEM) => Some(0),
            Some(HERO_INFO_ELEM) => Some(1),
            Some(SEARCH_ELEM) => Some(2),
            Some(SETTINGS_ELEM) => Some(3),
            _ => None,
        };
        self.hero_pop.step(hero_ctl_pop, dt);

        let src_sel = match self.source {
            OnlineSource::Tmdb => 0i32,
            OnlineSource::Cub => 1i32,
        };
        let src_foc = match cur_elem {
            Some(SOURCE_TMDB_ELEM) => 0i32,
            Some(SOURCE_CUB_ELEM) => 1i32,
            _ => -1i32,
        };
        self.source_tabs.update(
            src_sel,
            src_foc,
            |i| widgets::strip_span(&self.source_lays, i, HERO_CTRL_D),
            SelMark::Lands,
            dt,
        );
        self.source_pop.step((src_foc >= 0).then_some(0), dt);

        // Shelf rows & grid vertical scroll
        let grid_focus = cur_elem.and_then(|e| self.locate(e));
        let grid_live = self.snap.pos > 0.5;
        for (i, row) in self.rows.iter_mut().enumerate() {
            let col = grid_focus
                .filter(|&(r, _)| grid_live && r == i)
                .map(|(_, c)| c);
            if col.is_none() && row.motion.at_exact_rest() {
                continue;
            }
            row.motion.update(row.elems.len(), col, &RowStyle::HOME, dt);
        }
        if let Some((row, _)) = grid_focus.filter(|&(r, _)| r < self.rows.len()) {
            let (lo, hi) = row_reveal_band(shelf_top_settled(row, row));
            self.scroll_target =
                card_row::reveal(self.scroll.pos, lo, hi, grid_max_scroll(self.rows.len()));
        }
        self.scroll.step(self.scroll_target, K_SCROLL, dt);
        self.layout_grid();

        // Backdrop art & ambient wash
        self.bind_hero_art();
        nj_machine::idle::decorative(|| {
            if self.hero_tex.0 != 0 {
                self.hero_art.step(1.0, AmbientWash::K, dt);
            }
            if self.outgoing_tex.0 != 0 {
                self.outgoing_art.step(1.0, AmbientWash::K, dt);
            }
        });
        self.wash.step([theme::SURFACE_APP; 4], AmbientWash::K, dt);
        self.prefetch_hero_neighbours();

        if self.outgoing_hero.is_some() || snap_moving {
            fx.note(PresentEvent::Motion);
        }
    }

    // ---- Drawing: Hero + Shelves (Home-identical) -----------------------------------------------

    fn draw_backdrop(&self, p: Painter, hero_a: f32, slide: Option<(f32, f32)>) {
        let sp = self.snap.pos;
        let in_a = if self.hero_tex.0 != 0 { self.hero_art.pos } else { 0.0 };
        let out_a = if self.outgoing_tex.0 != 0 { self.outgoing_art.pos } else { 0.0 };

        let art_in_ground = slide.is_none() && sp < HERO_ART_CULL;
        let ramp = (hero_a > 0.01 && slide.is_none()).then(|| hero_ramp(hero_a));
        let ramp_in_ground = self.wash.draw_ground(
            p,
            Rect::FULL,
            art_in_ground.then(|| WashArt {
                tex: if in_a <= 0.01 { 0 } else { self.hero_tex.0 },
                rect: art_rect(self.hero_tex, sp, 0.0),
                uv: nj_gfx::gfx::UV_FULL,
                tint: theme::with_a(theme::TINT_WHITE, in_a * (1.0 - sp)),
            }),
            ramp,
        );
        if !art_in_ground && sp < HERO_ART_CULL {
            if let Some((out_x, in_x)) = slide {
                if self.outgoing_tex.0 != 0 && out_a > 0.01 && on_axis(out_x, SCR_W, SCR_W, 0.0) {
                    p.tex(
                        self.outgoing_tex.0,
                        art_rect(self.outgoing_tex, sp, out_x),
                        0.0,
                        theme::with_a(theme::TINT_WHITE, out_a * (1.0 - sp)),
                    );
                }
                if self.hero_tex.0 != 0 && in_a > 0.01 && on_axis(in_x, SCR_W, SCR_W, 0.0) {
                    p.tex(
                        self.hero_tex.0,
                        art_rect(self.hero_tex, sp, in_x),
                        0.0,
                        theme::with_a(theme::TINT_WHITE, in_a * (1.0 - sp)),
                    );
                }
            }
        }
        if hero_a > 0.01 {
            if !ramp_in_ground {
                let [y0, knee, mid, foot] = base_scrim_ramp(hero_a);
                p.rect(
                    Rect::new(0.0, y0, SCR_W, knee - y0),
                    0.0,
                    theme::scrim(0.0),
                    theme::scrim(mid),
                    0.0,
                );
                p.rect(
                    Rect::new(0.0, knee, SCR_W, SCR_H - knee),
                    0.0,
                    theme::scrim(mid),
                    theme::scrim(foot),
                    0.0,
                );
            }
            widgets::hero_scrim(p, hero_a, false);
        }
    }

    fn draw_hero<H: AppLike>(&self, f: &mut DrawFrame<'_, '_, H>, p: Painter, hero_a: f32) {
        let Some(hero) = self.selected_hero() else {
            return;
        };
        let hp = p.alpha(hero_a);
        let measure = f.measure;
        if let Some((out_x, in_x)) = self.slide_offsets() {
            if let Some(ref old) = self.outgoing_hero {
                let po = hp.translate(out_x, 0.0);
                hero_content(old, po, out_x, measure);
                self.draw_hero_left_actions(po, out_x, false, f.page_alpha, None, measure, 1.0);
            }
            let pi = hp.translate(in_x, 0.0);
            hero_content(hero, pi, in_x, measure);
            let cur = f.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
            self.draw_hero_left_actions(pi, in_x, true, f.page_alpha, cur, measure, f.press.scale);
        } else {
            hero_content(hero, hp, 0.0, measure);
            let cur = f.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
            self.draw_hero_left_actions(hp, 0.0, true, f.page_alpha, cur, measure, f.press.scale);
        }

        // Right-aligned Online options on the exact same baseline (do not slide with hero art!)
        let cur = f.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        self.draw_hero_right_controls(hp, f.page_alpha, cur, measure, f.press.scale);

        if self.heroes.len() > 1 {
            PageDots::new(self.heroes.len())
                .active(self.hero_idx)
                .centered_at(SCR_W * 0.5, HERO_ROW_Y + HERO_CTRL_D + space::SM)
                .draw(&Env::inert(), hp);
        }

        // Register pointer stops for the hero row while hero is up
        if f.records_stops() && self.snap.pos < 0.5 {
            for &elem in &HERO_ELEMS {
                if let Some(rect) = self.hero_control_rect(elem, measure) {
                    f.stop(
                        p,
                        Stop {
                            key: self.key(elem),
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

    #[allow(clippy::too_many_arguments)]
    fn draw_hero_left_actions(
        &self,
        p: Painter,
        dx: f32,
        live: bool,
        page_alpha: f32,
        focused_elem: Option<u32>,
        measure: &dyn Measure,
        press_scale: f32,
    ) {
        let label = c"Смотреть";
        let pill = Rect::new(MARGIN_X, HERO_ROW_Y, hero_pill_w(measure, label), HERO_CTRL_D);
        let info = Rect::new(
            pill.x + pill.w + HERO_CTRL_GAP,
            HERO_ROW_Y,
            HERO_CTRL_D,
            HERO_CTRL_D,
        );
        let mark_d = HERO_PAGER_D.round();
        let mark = Rect::new(
            info.x + info.w + HERO_PAGER_PAD,
            HERO_ROW_Y + (HERO_CTRL_D - mark_d) * 0.5,
            mark_d,
            mark_d,
        );
        if !on_axis(MARGIN_X + dx, mark.x + mark.w + HERO_PAGER_PAD - MARGIN_X, SCR_W, 0.0) {
            return;
        }
        let may_read = live && dx.abs() < 0.5 && page_alpha >= 0.999;
        let palette = nj_gfx::gfx::sample_control_ground(
            [pill.x + dx, pill.y, info.x + info.w - pill.x, pill.h],
            may_read,
        )
        .map(ControlPalette::ambient)
        .unwrap_or_default();
        let pop = |i| if live { self.hero_pop.scale_with(i, press_scale) } else { 1.0 };
        let env = Env::inert();
        Button::new(label.as_ptr(), theme::size::BODY, pill)
            .icon(Icon::Play)
            .focused(focused_elem == Some(HERO_PLAY_ELEM))
            .palette(palette)
            .scale(pop(0))
            .draw(&env, p);
        CircleButton::new(c"".as_ptr())
            .icon(Icon::Info)
            .at(info.x, info.y)
            .focused(focused_elem == Some(HERO_INFO_ELEM))
            .palette(palette)
            .scale(pop(1))
            .draw(&env, p);
        if self.heroes.len() > 1 {
            crate::ui::icons::draw(p, Icon::Chevron, mark, theme::TEXT_SECONDARY);
        }
    }

    fn draw_hero_right_controls(
        &self,
        p: Painter,
        page_alpha: f32,
        focused_elem: Option<u32>,
        measure: &dyn Measure,
        press_scale: f32,
    ) {
        let Some(search) = self.hero_control_rect(SEARCH_ELEM, measure) else {
            return;
        };
        let Some(settings) = self.hero_control_rect(SETTINGS_ELEM, measure) else {
            return;
        };
        let may_read = page_alpha >= 0.999;
        let palette = nj_gfx::gfx::sample_control_ground(
            [search.x, search.y, settings.x + settings.w - search.x, search.h],
            may_read,
        )
        .map(ControlPalette::ambient)
        .unwrap_or_default();

        // Native plated TabStrip for TMDB | CUB
        if !self.source_lays.is_empty() {
            let pop = self.source_pop.scale_with(0, press_scale);
            widgets::draw_strip(
                p,
                &self.source_tabs,
                &self.source_lays,
                HERO_ROW_Y,
                HERO_CTRL_D,
                0.0,
                TabGround::Plated { pop },
            );
        }

        let env = Env::inert();
        CircleButton::new(c"".as_ptr())
            .icon(Icon::Search)
            .at(search.x, search.y)
            .focused(focused_elem == Some(SEARCH_ELEM))
            .palette(palette)
            .scale(self.hero_pop.scale_with(2, press_scale))
            .draw(&env, p);
        CircleButton::new(c"".as_ptr())
            .icon(Icon::Server)
            .at(settings.x, settings.y)
            .focused(focused_elem == Some(SETTINGS_ELEM))
            .palette(palette)
            .scale(self.hero_pop.scale_with(3, press_scale))
            .draw(&env, p);
    }

    fn draw_grid_tile<H: AppLike>(
        &self,
        row: usize,
        col: usize,
        focused: bool,
        f: &mut DrawFrame<'_, '_, H>,
        p: Painter,
    ) {
        let model = &self.rows[row];
        let press = if focused && f.press.scale > 0.0 {
            f.press.scale
        } else {
            1.0
        };
        let scale = model.motion.scale(col) * press;
        let rest = Rect::new(
            card_x(col, self.eff_scroll_x(row)),
            model.motion.base_y + CARD_DY,
            CARD_W,
            CARD_H,
        );
        let rect = rest.scaled(scale);
        if on_axis(rect.x, rect.w, SCR_W, GLOW_PAD) {
            let srv = crate::online::server_id().raw();
            let card = &model.cards[col];
            let art = Art::Poster(Some(card_facts(card, srv)));
            if focused && self.snap.pos > 0.5 {
                let lag =
                    model.motion.settle_lag(model.elems.len(), col, &RowStyle::HOME) * self.snap.pos;
                let reveal = model.motion.band_reveal();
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
                .revealed(reveal)
                .settling(lag);
                card_row::draw_focused(p, art, rect, scale, &RowStyle::HOME, None, &label, f.measure);
            } else {
                card_row::draw_tile(p, art, rect, scale, &RowStyle::HOME, None);
            }
        }
        if f.records_stops() && self.snap.pos >= 0.5 {
            let elem = model.elems[col];
            let floor = widgets::TOP_BAR_BOTTOM;
            let clip = Rect::new(0.0, floor, SCR_W, SCR_H - floor);
            let fully_visible = rest.y >= 40.0 && rest.y + rest.h <= SCR_H - 20.0;
            f.stop(
                p,
                Stop {
                    key: self.key(elem),
                    rect,
                    rest_rect: rest.scaled(RowStyle::HOME.focus_scale),
                    clip,
                    hover: if fully_visible || focused {
                        Hover::Focus
                    } else {
                        Hover::OnlyIfFocused
                    },
                    activate: Activate::Press,
                },
            );
        }
    }

    // ---- Drawing: Native Search mode (`screens/search/render.rs` identical) ---------------------

    fn draw_search_mode<H: AppLike>(&self, f: &mut DrawFrame<'_, '_, H>, p: Painter) {
        self.ground.draw(p, Rect::FULL);

        let cur = f.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let field_focused = self.editing_search.is_some() || cur == Some(SEARCH_FIELD_ELEM);
        let scroll = self.search_scroll.pos;
        let rect = Rect::new(
            SEARCH_FIELD.x,
            SEARCH_FIELD.y - scroll,
            SEARCH_FIELD.w,
            SEARCH_FIELD.h,
        );
        let query_text = self
            .editing_search
            .as_ref()
            .map(|b| b.text())
            .unwrap_or(&self.search_query);
        let blank = query_text.trim().is_empty();
        let display = if blank {
            "Поиск фильмов и сериалов"
        } else {
            query_text
        };
        let ink = if blank {
            if field_focused {
                theme::TEXT_SECONDARY
            } else {
                theme::TEXT_TERTIARY
            }
        } else if field_focused {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_SECONDARY
        };
        let run_c = cstr(display);
        Label::new(run_c.as_ptr(), theme::size::HERO, ink)
            .bold()
            .draw(p, rect);

        if let Some(ref buf) = self.editing_search {
            if self.blink_us < BLINK_US {
                let head = &buf.text()[..buf.caret().min(buf.text().len())];
                let head_w = if blank {
                    0.0
                } else {
                    f.measure.width_str(head, theme::size::HERO, true)
                };
                let (cap_top, cap_base) = nj_gfx::text::text_cap_band(theme::size::HERO, 1);
                let text_y = nj_gfx::text::text_vcenter_y(theme::size::HERO, 1, rect.cy());
                p.rect(
                    Rect::new(
                        rect.x + head_w + 4.0,
                        text_y + cap_top,
                        CARET_W,
                        cap_base - cap_top,
                    ),
                    0.0,
                    theme::TEXT_PRIMARY,
                    theme::TEXT_PRIMARY,
                    0.0,
                );
            }
        }

        // Scope line beneath field (matching SearchScreen)
        let scope_text = if self.search_rx.is_some() {
            "Поиск в Videolibarr…"
        } else if self.editing_search.is_some() {
            "Введите название и нажмите OK · Назад — закрыть"
        } else {
            "Online · Videolibarr (TMDB + CUB) · Назад — вернуться в каталог"
        };
        let scope_c = cstr(scope_text);
        Label::new(scope_c.as_ptr(), theme::size::CAPTION, theme::TEXT_TERTIARY).draw(
            p,
            Rect::new(MARGIN_X, SEARCH_SCOPE_Y - scroll, SCR_W - 2.0 * MARGIN_X - 240.0, 32.0),
        );

        if f.records_stops() {
            f.stop(
                p,
                Stop {
                    key: self.key(SEARCH_FIELD_ELEM),
                    rect,
                    rest_rect: rect,
                    clip: Rect::FULL,
                    hover: Hover::Focus,
                    activate: Activate::Direct,
                },
            );
        }

        // Native Clear ValueChip (matching LibraryScreen CLEAR chip)
        if let Some(clear_r) = self.search_clear_rect(f.measure) {
            let clear_r = Rect::new(clear_r.x, clear_r.y - scroll, clear_r.w, clear_r.h);
            ValueChip::new(c"Очистить", c"", None, clear_r)
                .icon(Icon::Close)
                .focused(cur == Some(SEARCH_CLEAR_ELEM))
                .draw(&Env::inert(), p);
            if f.records_stops() {
                f.stop(
                    p,
                    Stop {
                        key: self.key(SEARCH_CLEAR_ELEM),
                        rect: clear_r,
                        rest_rect: clear_r,
                        clip: Rect::FULL,
                        hover: Hover::Focus,
                        activate: Activate::Direct,
                    },
                );
            }
        }

        // Results or status
        if self.search_rows.is_empty() {
            let band = Rect::new(0.0, SEARCH_CONTENT_TOP, SCR_W, SCR_H - SEARCH_CONTENT_TOP - 280.0);
            if self.search_rx.is_some() {
                StatusOverlay::new(band, c"Поиск…", StatusKind::Working)
                    .phase(f.cx.tick.ms)
                    .draw_measured(&Env::inert(), p, f.measure);
            } else if self.search_results.is_some() {
                StatusOverlay::new(band, c"Ничего не найдено", StatusKind::Empty)
                    .reason(c"Попробуйте другое название или оригинальное имя.")
                    .draw_measured(&Env::inert(), p, f.measure);
            }
            return;
        }

        let focus = cur.and_then(|e| self.locate(e));
        for (i, row) in self.search_rows.iter().enumerate() {
            let top = search_shelf_top(i, &self.search_rows) - scroll;
            if !on_axis(top, search_block_h(row.motion.band_expand()), SCR_H, 0.0) {
                continue;
            }
            let cap = f.measure.cap_h(theme::size::HEADLINE);
            let title_c = cstr(&row.title);
            let w = f.measure.width(&title_c, theme::size::HEADLINE, true);
            Label::new(title_c.as_ptr(), theme::size::HEADLINE, theme::TEXT_HEADING)
                .bold()
                .v(VAlign::Baseline)
                .draw(p, Rect::new(MARGIN_X, top - row.motion.lift(), 0.0, cap));
            if !row.count_label.is_empty() {
                let cc = cstr(&row.count_label);
                Label::new(cc.as_ptr(), theme::size::BODY, theme::TEXT_TERTIARY)
                    .v(VAlign::Baseline)
                    .draw(p, Rect::new(MARGIN_X + w + space::SM, top - row.motion.lift(), 0.0, cap));
            }
            let focused_col = focus.filter(|(r, _)| *r == i).map(|(_, c)| c);
            for col in (0..row.elems.len()).filter(|c| Some(*c) != focused_col) {
                self.draw_search_tile(i, col, false, f, p);
            }
            if let Some(col) = focused_col {
                self.draw_search_tile(i, col, true, f, p);
            }
        }
    }

    fn draw_search_tile<H: AppLike>(
        &self,
        row: usize,
        col: usize,
        focused: bool,
        f: &mut DrawFrame<'_, '_, H>,
        p: Painter,
    ) {
        let model = &self.search_rows[row];
        let rest = self.search_tile_rect(row, col, At::Drawn);
        let press = if focused && f.press.scale > 0.0 {
            f.press.scale
        } else {
            1.0
        };
        let scale = model.motion.scale(col) * press;
        let rect = rest.scaled(scale);
        if on_axis(rect.x, rect.w, SCR_W, GLOW_PAD) {
            let srv = crate::online::server_id().raw();
            let card = &model.cards[col];
            let art = Art::Poster(Some(card_facts(card, srv)));
            if focused {
                let settle = model.motion.settle_lag(model.elems.len(), col, &RowStyle::HOME);
                let reveal = model.motion.band_reveal();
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
                .revealed(reveal)
                .settling(settle);
                card_row::draw_focused(p, art, rect, scale, &RowStyle::HOME, None, &label, f.measure);
            } else {
                card_row::draw_tile(p, art, rect, scale, &RowStyle::HOME, None);
            }
        }
        if f.records_stops() {
            let elem = model.elems[col];
            let floor = widgets::TOP_BAR_BOTTOM;
            f.stop(
                p,
                Stop {
                    key: self.key(elem),
                    rect,
                    rest_rect: rest.scaled(RowStyle::HOME.focus_scale),
                    clip: Rect::new(0.0, floor, SCR_W, SCR_H - floor),
                    hover: Hover::Focus,
                    activate: Activate::Press,
                },
            );
        }
    }
}

// ---- Machine ------------------------------------------------------------------------------------

impl<H: AppLike> Machine<H> for OnlineScreen {
    type Ev = ScreenEvent<H>;
    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, H>, fx: &mut Effects<'_, H>) -> Handled {
        match ev {
            ScreenEvent::Mount | ScreenEvent::Enter(_) => {
                self.sync_config(fx);
                if self.configured && !self.landed {
                    self.request_shelves(fx);
                }
            }
            ScreenEvent::Cover => {
                self.covered = true;
            }
            ScreenEvent::Uncover => {
                self.covered = false;
                self.hero_auto = HERO_AUTO_S;
                self.sync_config(fx);
            }
            ScreenEvent::WillLeave(_) => {
                if self.editing_search.take().is_some() {
                    self.keyboard(false, fx);
                }
                return Handled::No;
            }
            ScreenEvent::Tick(t) => self.tick(*t, cx, fx),
            ScreenEvent::Activate(elem) => self.activate(*elem, fx),
            ScreenEvent::PressCommit(_) => {
                if let Some(key) = cx.focus.current.filter(|k| k.entry == self.entry) {
                    self.activate(key.elem, fx);
                }
            }
            ScreenEvent::FocusMoved { to, by, .. } => {
                if self.searching {
                    if let Some((row, _)) = self.locate(to.elem) {
                        self.search_scroll_target =
                            search_reveal_shelf(self.search_scroll_target, &self.search_rows, row);
                    } else {
                        self.search_scroll_target = 0.0;
                    }
                } else {
                    if *by != By::Pointer {
                        if hero_elem_index(to.elem).is_some()
                            || to.elem >= crate::ui::dispatch::STRIP_BASE
                        {
                            self.snap_target = 0.0;
                        } else if self.locate(to.elem).is_some() {
                            self.snap_target = 1.0;
                        }
                    }
                    if matches!(by, By::Dir | By::Pointer) {
                        self.hero_auto = HERO_AUTO_S;
                    }
                }
                fx.invalidate(Provenance::Input);
            }
            ScreenEvent::Input(InputEvent { kind, .. }) => match kind {
                InputKind::SystemKeyboard(false) if self.editing_search.is_some() => {
                    self.close_keyboard(true, fx);
                }
                InputKind::SystemKeyboard(true) => {}
                InputKind::Text(edit) if self.editing_search.is_some() => {
                    if let Some(buf) = &mut self.editing_search {
                        buf.edit(edit);
                        self.blink_us = 0;
                        fx.invalidate(Provenance::Input);
                    }
                }
                InputKind::Key { key, sym, edge, .. }
                    if *edge != Edge::Up && self.editing_search.is_some() =>
                {
                    let edit = match (key, *sym) {
                        (Key::Left, _) => Some(TextEdit::Left),
                        (Key::Right, _) => Some(TextEdit::Right),
                        (_, crate::ui::consts::SDLK_BACKSPACE) => Some(TextEdit::Backspace),
                        (_, crate::ui::consts::SDLK_CLEAR) => Some(TextEdit::Clear),
                        _ => None,
                    };
                    if let (Some(e), Some(buf)) = (edit, &mut self.editing_search) {
                        buf.edit(&e);
                        self.blink_us = 0;
                        fx.invalidate(Provenance::Input);
                    } else {
                        match key {
                            Key::Back => self.close_keyboard(false, fx),
                            Key::Ok => self.close_keyboard(true, fx),
                            Key::Up | Key::Down => {
                                self.close_keyboard(true, fx);
                                return Handled::No;
                            }
                            _ => return Handled::No,
                        }
                    }
                }
                // Hero horizontal flip at the edges of the hero action row (matching HomeScreen)
                InputKind::Key {
                    key,
                    edge: Edge::Down | Edge::Repeat,
                    at_edge,
                    ..
                } if *at_edge && !self.searching && matches!(key, Key::Left | Key::Right) => {
                    let cur = cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
                    if cur.and_then(hero_elem_index).is_some() {
                        let dir = if *key == Key::Left { -1 } else { 1 };
                        if self.flip_hero(dir) {
                            fx.invalidate(Provenance::Input);
                            return Handled::Yes;
                        }
                    }
                    return Handled::No;
                }
                InputKind::Key {
                    key: Key::Back,
                    edge: Edge::Down,
                    ..
                } => {
                    if self.searching {
                        self.exit_search(fx);
                    } else if self.snap_target >= 0.5 || self.snap.pos >= 0.5 {
                        self.snap_target = 0.0;
                        fx.seat(FocusTarget::Elem(self.key(HERO_PLAY_ELEM)));
                        fx.invalidate(Provenance::Input);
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

impl<H: AppLike> Focusable<H> for OnlineScreen {
    fn groups(&self, cx: &Cx<'_, H>, out: &mut Vec<GroupSpec>) {
        if self.searching {
            out.push(GroupSpec {
                id: SEARCH_FIELD_GROUP,
                kind: GroupKind::Free,
                seat: Seat::First,
                reachable: AxisMask::BOTH,
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Geometric,
                    EdgeRule::Stop,
                    EdgeRule::Stop,
                ],
                extent: SEARCH_FIELD,
                len: 1,
                elem: ElemKind::Bare,
            });
            if let Some(cr) = self.search_clear_rect(cx.measure) {
                out.push(GroupSpec {
                    id: SEARCH_CLEAR_GROUP,
                    kind: GroupKind::Free,
                    seat: Seat::First,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: cr,
                    len: 1,
                    elem: ElemKind::Bare,
                });
            }
            for (i, row) in self.search_rows.iter().enumerate() {
                out.push(GroupSpec {
                    id: shelf_group(i),
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Projected,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: self.search_tile_rect(i, 0, At::SpringTarget),
                    len: row.elems.len(),
                    elem: ElemKind::Card,
                });
            }
            return;
        }

        if let Some(extent) = self.overlay_action_rect(cx.measure) {
            out.push(GroupSpec {
                id: STATUS_GROUP,
                kind: GroupKind::Free,
                seat: Seat::First,
                reachable: AxisMask::BOTH,
                edge: [EdgeRule::Stop; 4],
                extent,
                len: 1,
                elem: ElemKind::Bare,
            });
            return;
        }

        if self.has_content() {
            out.push(GroupSpec {
                id: HERO_GROUP,
                kind: GroupKind::Row { wrap: false },
                seat: Seat::First,
                reachable: AxisMask(0), // reached only via declared strip / first-shelf links
                edge: [
                    EdgeRule::Geometric,
                    EdgeRule::Geometric,
                    EdgeRule::Screen,
                    EdgeRule::Screen,
                ],
                extent: Rect::new(MARGIN_X, HERO_ROW_Y, SCR_W - 2.0 * MARGIN_X, HERO_CTRL_D),
                len: HERO_ELEMS.len(),
                elem: ElemKind::Control,
            });
            let focus_row = cx
                .focus
                .current
                .filter(|k| k.entry == self.entry)
                .and_then(|k| self.locate(k.elem))
                .map(|(r, _)| r)
                .unwrap_or(0);
            for (i, row) in self.rows.iter().enumerate() {
                let top = GRID_TOP_Y + shelf_top_settled(i, focus_row) - self.scroll_target;
                out.push(GroupSpec {
                    id: shelf_group(i),
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::Nearest,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent: Rect::new(
                        MARGIN_X,
                        top + CARD_DY,
                        SCR_W - 2.0 * MARGIN_X,
                        CARD_H + card_row::UNDER_LABEL_H,
                    ),
                    len: row.elems.len(),
                    elem: ElemKind::Card,
                });
            }
        }
    }

    fn group_of(&self, key: &u32, _: &Cx<'_, H>) -> Option<GroupId> {
        if self.searching {
            if *key == SEARCH_FIELD_ELEM {
                return Some(SEARCH_FIELD_GROUP);
            }
            if *key == SEARCH_CLEAR_ELEM && !self.search_query.is_empty() {
                return Some(SEARCH_CLEAR_GROUP);
            }
            return self.locate(*key).map(|(r, _)| shelf_group(r));
        }
        if *key == ACTION_BTN_OVERLAY && !self.has_content() {
            return Some(STATUS_GROUP);
        }
        if hero_elem_index(*key).is_some() && self.has_content() {
            return Some(HERO_GROUP);
        }
        self.locate(*key).map(|(r, _)| shelf_group(r))
    }

    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, _: &Cx<'_, H>) -> Step<u32> {
        if !self.searching {
            if let Some(pos) = hero_elem_index(key.elem) {
                let next = match dir {
                    Dir::Left => pos.checked_sub(1),
                    Dir::Right => Some(pos + 1),
                    _ => None,
                };
                return next
                    .and_then(|i| HERO_ELEMS.get(i))
                    .map_or(Step::Edge, |&e| Step::Move(self.key(e)));
            }
        }
        let Some((row, col)) = self.locate(key.elem) else {
            return Step::Edge;
        };
        let next = match dir {
            Dir::Left => col.checked_sub(1),
            Dir::Right => Some(col + 1),
            _ => None,
        };
        next.and_then(|c| self.active_rows()[row].elems.get(c))
            .map_or(Step::Edge, |&e| Step::Move(self.key(e)))
    }

    fn place(&self, key: &u32, cx: &Cx<'_, H>, at: At) -> Option<Placed> {
        if self.searching {
            if *key == SEARCH_FIELD_ELEM {
                let r = Rect::new(
                    SEARCH_FIELD.x,
                    SEARCH_FIELD.y - self.search_scroll.pos,
                    SEARCH_FIELD.w,
                    SEARCH_FIELD.h,
                );
                return Some(Placed {
                    rect: r,
                    rest_rect: r,
                    clip: Rect::FULL,
                    index: Some(0),
                });
            }
            if *key == SEARCH_CLEAR_ELEM {
                let r = self.search_clear_rect(cx.measure)?;
                let r = Rect::new(r.x, r.y - self.search_scroll.pos, r.w, r.h);
                return Some(Placed {
                    rect: r,
                    rest_rect: r,
                    clip: Rect::FULL,
                    index: Some(0),
                });
            }
            let (row, col) = self.locate(*key)?;
            let rect = self.search_tile_rect(row, col, at);
            let painted = if at == At::Drawn {
                rect.scaled(self.search_rows[row].motion.scale(col))
            } else {
                rect
            };
            let floor = widgets::TOP_BAR_BOTTOM;
            return Some(Placed {
                rect: painted,
                rest_rect: rect,
                clip: Rect::new(0.0, floor, SCR_W, SCR_H - floor),
                index: Some(col as u32),
            });
        }

        if *key == ACTION_BTN_OVERLAY {
            let rect = self.overlay_action_rect(cx.measure)?;
            return Some(Placed {
                rect,
                rest_rect: rect,
                clip: Rect::FULL,
                index: Some(0),
            });
        }

        if let Some(idx) = hero_elem_index(*key) {
            let base = self.hero_control_rect(*key, cx.measure)?;
            return Some(Placed {
                rect: base,
                rest_rect: base,
                clip: Rect::FULL,
                index: Some(idx as u32),
            });
        }

        let (row, col) = self.locate(*key)?;
        let focus_row = cx
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| self.locate(k.elem))
            .map(|(r, _)| r)
            .unwrap_or(row);
        let rect = self.grid_tile_rect(row, col, at, focus_row);
        let painted = if at == At::Drawn {
            rect.scaled(self.rows[row].motion.scale(col))
        } else {
            rect
        };
        let floor = widgets::TOP_BAR_BOTTOM;
        Some(Placed {
            rect: painted,
            rest_rect: rect.scaled(RowStyle::HOME.focus_scale),
            clip: Rect::new(0.0, floor, SCR_W, SCR_H - floor),
            index: Some(col as u32),
        })
    }

    fn reconcile(&self, want: FocusKey<u32>, _: &Cx<'_, H>) -> FocusKey<u32> {
        if self.searching {
            if want.entry == self.entry
                && (want.elem == SEARCH_FIELD_ELEM
                    || (want.elem == SEARCH_CLEAR_ELEM && !self.search_query.is_empty())
                    || self.locate(want.elem).is_some())
            {
                return want;
            }
            return self.key(SEARCH_FIELD_ELEM);
        }
        if want.entry == self.entry {
            if self.has_content()
                && (hero_elem_index(want.elem).is_some() || self.locate(want.elem).is_some())
            {
                return want;
            }
            if !self.has_content() && want.elem == ACTION_BTN_OVERLAY {
                return want;
            }
        }
        if self.has_content() {
            return self.key(HERO_PLAY_ELEM);
        }
        if !self.configured || self.failed.is_some() || self.landed {
            return self.key(ACTION_BTN_OVERLAY);
        }
        self.key(HomeTab::Online.strip_elem())
    }

    fn seat(&self, group: GroupId, from: Placed, _: &Cx<'_, H>) -> FocusKey<u32> {
        if group == SEARCH_FIELD_GROUP {
            return self.key(SEARCH_FIELD_ELEM);
        }
        if group == SEARCH_CLEAR_GROUP {
            return self.key(SEARCH_CLEAR_ELEM);
        }
        if group == HERO_GROUP {
            return self.key(HERO_PLAY_ELEM);
        }
        if group == STATUS_GROUP {
            return self.key(ACTION_BTN_OVERLAY);
        }
        for (i, row) in self.active_rows().iter().enumerate() {
            if shelf_group(i) == group && !row.elems.is_empty() {
                let scroll_x = if self.searching {
                    row.motion.scroll_x()
                } else {
                    self.eff_scroll_x(i)
                };
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    CARD_W + GAP,
                    CARD_W,
                    scroll_x,
                    row.elems.len(),
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(row.elems[col.min(row.elems.len() - 1)]);
            }
        }
        self.key(HomeTab::Online.strip_elem())
    }
}

// ---- Screen -------------------------------------------------------------------------------------

impl<H: AppLike> Screen<H> for OnlineScreen {
    fn name(&self) -> &'static str {
        NAME
    }
    fn strip_reachable(&self) -> bool {
        self.searching || self.snap_target < 0.5 || !self.has_content()
    }
    fn state(&self) -> &dyn LogicalState {
        self
    }
    fn crumb(&self, _: &Cx<'_, H>) -> Option<Cow<'_, str>> {
        None
    }
    fn prepare(&mut self, _: &mut Budget, _: &Cx<'_, H>) {}

    fn draw(&mut self, f: &mut DrawFrame<'_, '_, H>) {
        nj_gfx::gfx::frame_clear(theme::CLEAR_RGB.0, theme::CLEAR_RGB.1, theme::CLEAR_RGB.2);
        let p = f.painter.alpha(f.page_alpha);

        if self.searching {
            self.draw_search_mode(f, p);
            return;
        }

        if !self.has_content() {
            self.ground.draw(p, Rect::FULL);
            let key = self.key(ACTION_BTN_OVERLAY);
            self.overlay(self.wait.ms())
                .focused(f.focus.current == Some(key))
                .draw_measured(&Env::inert(), p, f.measure);
            if let Some(rect) = self.overlay_action_rect(f.measure) {
                f.stop(
                    p,
                    Stop {
                        key,
                        rect,
                        rest_rect: rect,
                        clip: Rect::FULL,
                        hover: Hover::Focus,
                        activate: Activate::Direct,
                    },
                );
            }
            return;
        }

        self.ensure_source_lays(f.measure);
        self.bind_hero_art();
        let hero_a = hero_alpha(self.snap.pos, 0.55);
        let slide = self.slide_offsets();

        self.draw_backdrop(p, hero_a, slide);
        if hero_a > 0.01 {
            self.draw_hero(f, p, hero_a);
        }

        // Draw poster shelves (peeking at bottom when snap=0, full grid when snap=1)
        let focus = f
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| self.locate(k.elem));
        for row in 0..self.rows.len() {
            if !self.shelf_on_screen(row) {
                continue;
            }
            let row_y = self.rows[row].motion.base_y;
            if self.snap.pos > 0.02 {
                card_row::draw_heading(
                    p.alpha(self.snap.pos),
                    &self.rows[row].title,
                    "",
                    MARGIN_X,
                    heading_y(row_y, self.rows[row].motion.lift()),
                    f32::INFINITY,
                    f.measure,
                );
            }
            let focused_col = focus.filter(|(r, _)| *r == row).map(|(_, c)| c);
            for col in 0..self.rows[row].elems.len() {
                if focused_col == Some(col) && self.snap.pos > 0.5 {
                    continue;
                }
                self.draw_grid_tile(row, col, false, f, p);
            }
            if let Some(col) = focused_col.filter(|_| self.snap.pos > 0.5) {
                self.draw_grid_tile(row, col, true, f, p);
            }
        }
    }

    fn render(&self) -> RenderStrategy {
        RenderStrategy::Page
    }

    fn redraw_focused(&self, f: &mut DrawFrame<'_, '_, H>, focus: Option<FocusKey<u32>>) {
        let Some((row, col)) = focus
            .filter(|k| k.entry == self.entry)
            .and_then(|k| self.locate(k.elem))
        else {
            return;
        };
        let p = f.painter.alpha(f.page_alpha);
        let cut = widgets::TOP_BAR_BOTTOM;
        let _clip = f.clip(p, Rect::new(0.0, cut, SCR_W, SCR_H - cut));
        if self.searching {
            self.draw_search_tile(row, col, true, f, p);
        } else if self.snap.pos > 0.5 {
            self.draw_grid_tile(row, col, true, f, p);
        }
    }

    fn links(&self, out: &mut Vec<Link>) {
        use crate::ui::containers::tabs::STRIP;
        let mut chain: Vec<GroupId> = Vec::new();
        if self.searching {
            chain.push(SEARCH_FIELD_GROUP);
            if !self.search_query.is_empty() {
                chain.push(SEARCH_CLEAR_GROUP);
            }
            for i in 0..self.search_rows.len() {
                chain.push(shelf_group(i));
            }
        } else if !self.has_content() {
            if !self.configured || self.failed.is_some() || self.landed {
                chain.push(STATUS_GROUP);
            }
        } else {
            chain.push(HERO_GROUP);
            for i in 0..self.rows.len() {
                chain.push(shelf_group(i));
            }
        }
        if let Some(&first) = chain.first() {
            out.push(Link {
                from: STRIP,
                dir: Dir::Down,
                to: first,
            });
            out.push(Link {
                from: first,
                dir: Dir::Up,
                to: STRIP,
            });
        }
        for pair in chain.windows(2) {
            out.push(Link {
                from: pair[0],
                dir: Dir::Down,
                to: pair[1],
            });
            out.push(Link {
                from: pair[1],
                dir: Dir::Up,
                to: pair[0],
            });
        }
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

impl LogicalState for OnlineScreen {
    fn write(&self, c: &mut Canon) {
        c.bool(self.configured)
            .bool(self.shelves_rx.is_some())
            .bool(self.landed)
            .bool(self.failed.is_some())
            .bool(self.searching)
            .u32(self.rows.len() as u32)
            .f32(self.scroll.pos);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "online configured={} landed={} rows={} search={}",
            self.configured,
            self.landed,
            self.rows.len(),
            self.searching
        ));
    }
}
