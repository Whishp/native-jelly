//! The **Каталог** tab: Native Jelly `HomeScreen`-identical Hero Billboard + Poster Shelves,
//! powered by Videolibarr (TMDB & CUB catalogs).
//!
//! Pure catalog screen — Search lives in the unified `SearchScreen`, Settings live in the unified
//! `Settings → Videolibarr`, and selecting any movie or series opens the unified `DetailScreen`.
//! Only the catalog source switcher (`[ TMDB | CUB ]`) is layered on the right of the hero row.
use std::borrow::Cow;
use std::ffi::CString;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::online::{ApiError, OnlineCard, OnlineKind, OnlineShelf, OnlineSource};
use crate::screens::registry::{AppFx, AppLike, ContentArg, ContentReq, HomeTab, OnlineCmd};
use crate::ui::card_row::{self, CardRow, RowStyle, TileLabel};
use crate::ui::consts::{
    CARD_DY, CARD_H, CARD_W, CONTENT_Y, GAP, GLOW_PAD, GRID_TOP_Y, K_SCROLL, MARGIN_X, MARGIN_Y,
    PEEK_Y, SCR_H, SCR_W, TITLE_DY,
};
use crate::ui::frame::Budget;
use crate::ui::icons::Icon;
use crate::ui::landing_hero::{
    base_scrim_ramp, stack_top as hero_stack_top, COL_W as HERO_COL_W,
    TEXT_BOTTOM as HERO_TEXT_BOTTOM,
};
use crate::ui::screen::{
    Activate, At, AxisMask, By, Dir, DrawFrame, EdgeRule, ElemKind, FocusTarget, Focusable,
    GroupKind, GroupSpec, Hover, Link, Placed, RenderStrategy, Screen, ScreenEvent, Seat, Step,
    Stop,
};
use crate::ui::label::{HAlign, Label, VAlign};
use crate::ui::text_view::TextView;
use crate::ui::theme::{self, space};
use crate::ui::tile::{TileFacts, TileKind};
use crate::ui::widgets::{
    self, AmbientWash, Art, Button, CircleButton, ControlPalette, CtlPop, PageDots, PageGround,
    SelMark, Spinner, StatusKind, StatusOverlay, StripLay, TabGround, TabStrip, WashArt, WashRamp,
};
use crate::ui::{hero_alpha, on_axis, Env, Painter, Rect, Spring, View};
use nj_machine::machine::{
    Canon, Cx, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent, InputKind,
    InstanceId, Key, LogicalState, Machine, Measure,
};
use nj_machine::present::{PresentEvent, Provenance};

pub(crate) const NAME: &str = "online";
pub(crate) const SHAPE: &str =
    "Online{configured:bool,busy:bool,landed:bool,failed:bool,rows:u32,scroll:f32}";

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

const HERO_GROUP: GroupId = GroupId(0x4F4E_4C01);
const STATUS_GROUP: GroupId = GroupId(0x4F4E_4C02);

const ACTION_BTN_OVERLAY: u32 = 1;
const HERO_PLAY_ELEM: u32 = 10;
const HERO_INFO_ELEM: u32 = 11;
const SOURCE_TMDB_ELEM: u32 = 12;
const SOURCE_CUB_ELEM: u32 = 13;

const FIRST_ELEM: u32 = 64;

fn shelf_group(i: usize) -> GroupId {
    GroupId(0x4F4E_4C10 + i as u32)
}

const HERO_ELEMS: [u32; 4] = [
    HERO_PLAY_ELEM,
    HERO_INFO_ELEM,
    SOURCE_TMDB_ELEM,
    SOURCE_CUB_ELEM,
];

fn hero_elem_index(elem: u32) -> Option<usize> {
    HERO_ELEMS.iter().position(|&e| e == elem)
}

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
    cards: Vec<OnlineCard>,
    elems: Vec<u32>,
    page: u32,
    has_more: bool,
    more_rx: Option<Receiver<Result<(Vec<OnlineCard>, bool), ApiError>>>,
    motion: CardRow,
}

pub(crate) struct OnlineScreen {
    entry: EntryId,
    _instance: InstanceId,
    configured: bool,
    source: OnlineSource,
    last_cfg_source: OnlineSource,
    last_url: String,
    covered: bool,

    shelves_rx: Option<Receiver<Result<Vec<OnlineShelf>, ApiError>>>,
    landed: bool,
    failed: Option<String>,
    wait: widgets::PageWait,
    next_elem: u32,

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

    rows: Vec<Row>,
    snap: Spring,
    snap_target: f32,
    scroll: Spring,
    scroll_target: f32,
    hero_pop: CtlPop<2>,
    source_tabs: TabStrip,
    source_pop: CtlPop<1>,
    source_lays: Vec<StripLay>,
    wash: AmbientWash,
    ground: PageGround,
}

impl OnlineScreen {
    pub(crate) fn new(entry: EntryId, instance: InstanceId) -> Self {
        let cfg = crate::online::config_current();
        Self {
            entry,
            _instance: instance,
            configured: cfg.is_configured(),
            source: cfg.default_source,
            last_cfg_source: cfg.default_source,
            last_url: cfg.normalized_url(),
            covered: false,
            shelves_rx: None,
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
            wash: AmbientWash::flat(theme::SURFACE_APP),
            ground: PageGround::new(),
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
        let src_changed = cfg.default_source != self.last_cfg_source;
        if now_cfg != self.configured || now_url != self.last_url || src_changed {
            self.configured = now_cfg;
            self.last_url = now_url;
            self.last_cfg_source = cfg.default_source;
            self.source = cfg.default_source;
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
        self.last_cfg_source = next;
        // Persist user's TMDB / CUB catalog preference immediately to disk.
        let mut cfg = crate::online::config_current();
        if cfg.default_source != next {
            cfg.default_source = next;
            let _ = crate::online::save_config(cfg);
        }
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

    fn mint_elem(&mut self) -> u32 {
        let id = self.next_elem;
        self.next_elem = self.next_elem.wrapping_add(1).max(FIRST_ELEM);
        id
    }

    fn rebuild_rows(&mut self) {
        let mut prev = std::mem::take(&mut self.rows);
        let mut take_motion = |key: &str| -> CardRow {
            prev.iter()
                .position(|r| r.key == key)
                .map(|i| prev.remove(i).motion)
                .unwrap_or_else(CardRow::new)
        };

        let mut next_rows = Vec::new();
        let shelves = self.base_shelves.clone();
        for shelf in &shelves {
            if shelf.items.is_empty() {
                continue;
            }
            let total_slots = shelf.items.len() + usize::from(shelf.has_more);
            let elems: Vec<u32> = (0..total_slots).map(|_| self.mint_elem()).collect();
            next_rows.push(Row {
                key: shelf.key.clone(),
                title: shelf.title.clone(),
                cards: shelf.items.clone(),
                elems,
                page: 1,
                has_more: shelf.has_more,
                more_rx: None,
                motion: take_motion(&shelf.key),
            });
        }
        self.rows = next_rows;

        // Build hero carousel from items that carry a wide backdrop (deduped by kind+tmdb_id)
        let mut heroes: Vec<OnlineCard> = Vec::new();
        for shelf in &self.base_shelves {
            for card in &shelf.items {
                if card.backdrop.is_empty() {
                    continue;
                }
                if heroes
                    .iter()
                    .any(|h| h.tmdb_id == card.tmdb_id && h.kind == card.kind)
                {
                    continue;
                }
                heroes.push(card.clone());
                if heroes.len() >= HERO_MAX {
                    break;
                }
            }
            if heroes.len() >= HERO_MAX {
                break;
            }
        }
        if heroes.is_empty() {
            if let Some(first) = self.rows.first().and_then(|r| r.cards.first()) {
                heroes.push(first.clone());
            }
        }
        self.heroes = heroes;
        if self.hero_idx >= self.heroes.len() {
            self.hero_idx = 0;
        }
    }

    fn eff_scroll_x(&self, row: usize) -> f32 {
        self.rows
            .get(row)
            .map_or(0.0, |r| r.motion.scroll_x() * self.snap.pos)
    }

    fn shelf_on_screen(&self, row: usize) -> bool {
        let shelf = &self.rows[row].motion;
        let top = heading_y(shelf.base_y, shelf.lift());
        let bottom = shelf.base_y + CARD_H + shelf.under_band();
        on_axis(top, bottom - top, SCR_H, 0.0)
    }

    fn locate(&self, elem: u32) -> Option<(usize, usize)> {
        self.rows
            .iter()
            .enumerate()
            .find_map(|(r, row)| row.elems.iter().position(|&e| e == elem).map(|c| (r, c)))
    }

    fn ensure_source_lays(&mut self, measure: &dyn Measure) {
        if !self.source_lays.is_empty() {
            return;
        }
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
        // Flush right to SCR_W - MARGIN_X (clean catalog source switcher, zero Search/Settings clutter!)
        let strip_left = SCR_W - MARGIN_X - strip_w;
        self.source_lays = widgets::strip_layout_measured(
            ["TMDB", "CUB"].into_iter().map(str::to_owned),
            strip_left + widgets::STRIP_PAD,
            theme::size::BODY,
            widgets::STRIP_GAP,
            measure,
        );
    }

    fn hero_control_rect(&self, elem: u32, measure: &dyn Measure) -> Option<Rect> {
        let play_w = hero_pill_w(measure, c"Открыть");
        let play = Rect::new(MARGIN_X, HERO_ROW_Y, play_w, HERO_CTRL_D);
        let info = Rect::new(
            play.x + play.w + HERO_CTRL_GAP,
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
                .or_else(|| Some(Rect::new(SCR_W - MARGIN_X - 220.0, HERO_ROW_Y, 100.0, HERO_CTRL_D))),
            SOURCE_CUB_ELEM => self
                .source_lays
                .get(1)
                .map(|l| widgets::strip_pill_rect(l, HERO_ROW_Y, HERO_CTRL_D))
                .or_else(|| Some(Rect::new(SCR_W - MARGIN_X - 110.0, HERO_ROW_Y, 96.0, HERO_CTRL_D))),
            _ => None,
        }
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
                .reason(c"Укажите URL сервера Videolibarr в Настройках → Videolibarr.")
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
        if self.has_content() {
            return None;
        }
        self.overlay(0).action_frame_measured(measure)
    }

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
                            if first_landing && self.has_content() {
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

        // Poll per-shelf "Показать ещё" page fetches.
        let mut seat_elem: Option<u32> = None;
        let mut page_dirty = false;
        for row_idx in 0..self.rows.len() {
            let result = match self.rows[row_idx].more_rx.as_ref() {
                Some(rx) => match rx.try_recv() {
                    Ok(res) => Some(Some(res)),
                    Err(TryRecvError::Disconnected) => Some(None),
                    Err(TryRecvError::Empty) => None,
                },
                None => None,
            };
            let Some(outcome) = result else { continue };
            self.rows[row_idx].more_rx = None;
            page_dirty = true;
            if let Some(Ok((new_cards, has_more))) = outcome {
                let first_new = self.rows[row_idx].cards.len();
                let mut added = Vec::new();
                for card in new_cards {
                    let dup = self.rows[row_idx]
                        .cards
                        .iter()
                        .any(|c| c.tmdb_id == card.tmdb_id && c.kind == card.kind);
                    if !dup {
                        added.push(card);
                    }
                }
                let added_n = added.len();
                self.rows[row_idx].page += 1;
                self.rows[row_idx].has_more = has_more && added_n > 0;
                // Keep existing card elems intact; reuse old "more" elem as first newly added card
                // so focus naturally lands on the first new title!
                let old_more_elem = if self.rows[row_idx].elems.len() > first_new {
                    self.rows[row_idx].elems.pop()
                } else {
                    None
                };
                self.rows[row_idx].cards.extend(added);
                for i in 0..added_n {
                    let elem = if i == 0 {
                        old_more_elem.unwrap_or_else(|| self.mint_elem())
                    } else {
                        self.mint_elem()
                    };
                    self.rows[row_idx].elems.push(elem);
                }
                if self.rows[row_idx].has_more {
                    let tail = self.mint_elem();
                    self.rows[row_idx].elems.push(tail);
                }
                if added_n > 0 {
                    seat_elem = self.rows[row_idx].elems.get(first_new).copied();
                } else if let Some(&last_card) = self.rows[row_idx].elems.last() {
                    seat_elem = Some(last_card);
                }
            }
        }
        if let Some(elem) = seat_elem {
            fx.seat(FocusTarget::Elem(self.key(elem)));
        }
        if page_dirty {
            fx.invalidate(Provenance::Landing(fx.from()));
        }
    }

    fn bind_hero_art(&mut self) {
        let srv = crate::online::server_id().raw();
        if self.snap.pos < HERO_ART_CULL {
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
        if self.snap.pos >= 0.05 || self.heroes.len() <= 1 {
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

    fn open_detail<H: AppLike>(&self, card: &OnlineCard, fx: &mut Effects<'_, H>) {
        fx.push(Fx::App(AppFx::Content(ContentReq::Push(ContentArg::Detail {
            sid: crate::online::POSTER_SERVER_ID,
            rk: crate::online::format_rk(card.kind, card.tmdb_id),
        }))));
    }

    fn activate<H: AppLike>(&mut self, elem: u32, fx: &mut Effects<'_, H>) {
        if elem >= crate::ui::dispatch::STRIP_BASE {
            let request = match HomeTab::from_strip_elem(elem) {
                Some(HomeTab::Online) => return,
                Some(tab) => ContentReq::MainTab(tab),
                None if elem == crate::ui::dispatch::STRIP_BASE + 4 => ContentReq::Account,
                None => return,
            };
            fx.push(Fx::App(AppFx::Content(request)));
            return;
        }
        match elem {
            HERO_PLAY_ELEM | HERO_INFO_ELEM => {
                if let Some(card) = self.selected_hero().cloned() {
                    self.open_detail(&card, fx);
                }
            }
            SOURCE_TMDB_ELEM => self.switch_source(OnlineSource::Tmdb, fx),
            SOURCE_CUB_ELEM => self.switch_source(OnlineSource::Cub, fx),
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
                    if col == self.rows[row].cards.len() {
                        // "Показать ещё" card at the tail of this shelf
                        if self.rows[row].has_more && self.rows[row].more_rx.is_none() {
                            let (reply, rx) = mpsc::channel();
                            self.rows[row].more_rx = Some(rx);
                            let key = self.rows[row].key.clone();
                            let page = self.rows[row].page + 1;
                            let source = self.source;
                            fx.push(Fx::App(AppFx::Online(OnlineCmd::LoadShelfPage {
                                source,
                                key,
                                page,
                                reply,
                            })));
                            fx.invalidate(Provenance::Input);
                        }
                    } else if let Some(card) = self.rows[row].cards.get(col).cloned() {
                        self.open_detail(&card, fx);
                    }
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
        if (self.snap.pos - self.snap_target).abs() <= SNAP_REST_POS
            && self.snap.vel.abs() <= SNAP_REST_VEL
        {
            self.snap.jump(self.snap_target);
        }

        self.bind_hero_art();
        self.prefetch_hero_neighbours();
        self.hero_art.step(f32::from(self.hero_tex.0 != 0), 120.0, dt);
        self.outgoing_art
            .step(f32::from(self.outgoing_tex.0 != 0), 120.0, dt);

        let cur_elem = cx.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);
        let focus = cur_elem.and_then(|e| self.locate(e));

        // Update hero button pops
        let pop_idx = match cur_elem {
            Some(HERO_PLAY_ELEM) => Some(0),
            Some(HERO_INFO_ELEM) => Some(1),
            _ => None,
        };
        self.hero_pop.step(pop_idx, dt);

        let source_focus = match cur_elem {
            Some(SOURCE_TMDB_ELEM) => Some(0),
            Some(SOURCE_CUB_ELEM) => Some(1),
            _ => None,
        };
        let active_source: i32 = match self.source {
            OnlineSource::Tmdb => 0,
            OnlineSource::Cub => 1,
        };
        let mut present = fx.present();
        if !self.source_lays.is_empty() {
            let lays = &self.source_lays;
            self.source_tabs.update(
                active_source,
                source_focus.map_or(-1, |i| i as i32),
                |i| lays.get(i).map(|l| {
                    let r = widgets::strip_pill_rect(l, 0.0, HERO_CTRL_D);
                    (r.x, r.w)
                }),
                SelMark::Travels,
                dt,
            );
            self.source_pop.step(source_focus.map(|_| 0), dt);
        }

        // Scroll grid to keep focused shelf in view
        if let Some((row, _)) = focus {
            let top = shelf_top_settled(row, row);
            let (lo, hi) = row_reveal_band(top);
            let max_y = grid_max_scroll(self.rows.len());
            self.scroll_target = card_row::reveal(self.scroll_target, lo, hi, max_y);
        } else {
            self.scroll_target = 0.0;
        }
        nj_machine::motion::spring(
            &mut self.scroll.pos,
            &mut self.scroll.vel,
            self.scroll_target,
            K_SCROLL,
            t,
            &mut present,
        );

        let mut y = PEEK_Y + (GRID_TOP_Y - self.scroll.pos - PEEK_Y) * self.snap.pos;
        for (i, row) in self.rows.iter_mut().enumerate() {
            let col = if self.snap.pos > 0.05 {
                focus.filter(|(r, _)| *r == i).map(|(_, c)| c)
            } else {
                None
            };
            row.motion.update(row.elems.len(), col, &RowStyle::HOME, dt);
            row.motion.base_y = y;
            y += card_row::ROW_PITCH_FIXED + row.motion.under_band();
        }

        self.ground.key(None, PageGround::CARD_W, dt);

        let any_more_loading = self.rows.iter().any(|r| r.more_rx.is_some());
        if self.outgoing_hero.is_some()
            || any_more_loading
            || (self.snap.pos - self.snap_target).abs() > SNAP_REST_POS
        {
            present.note(PresentEvent::Motion);
        }
    }

    fn draw_backdrop(&self, p: Painter, hero_a: f32, slide: Option<(f32, f32)>) {
        let mut arts: Vec<WashArt> = Vec::new();
        if let Some((out_x, in_x)) = slide {
            if self.outgoing_tex.0 != 0 && self.outgoing_art.pos > 0.01 {
                arts.push(WashArt {
                    tex: self.outgoing_tex.0,
                    rect: art_rect(self.outgoing_tex, self.snap.pos, out_x),
                    uv: nj_gfx::gfx::UV_FULL,
                    tint: theme::with_a(theme::TINT_WHITE, self.outgoing_art.pos * hero_a),
                });
            }
            if self.hero_tex.0 != 0 && self.hero_art.pos > 0.01 {
                arts.push(WashArt {
                    tex: self.hero_tex.0,
                    rect: art_rect(self.hero_tex, self.snap.pos, in_x),
                    uv: nj_gfx::gfx::UV_FULL,
                    tint: theme::with_a(theme::TINT_WHITE, self.hero_art.pos * hero_a),
                });
            }
        } else if self.hero_tex.0 != 0 && self.hero_art.pos > 0.01 {
            arts.push(WashArt {
                tex: self.hero_tex.0,
                rect: art_rect(self.hero_tex, self.snap.pos, 0.0),
                uv: nj_gfx::gfx::UV_FULL,
                tint: theme::with_a(theme::TINT_WHITE, self.hero_art.pos * hero_a),
            });
        }
        let ramp = (hero_a > 0.01).then(|| hero_ramp(hero_a));
        if arts.len() <= 1 {
            let taken = self.wash.draw_ground(p, Rect::FULL, arts.first().copied(), ramp);
            if let Some(r) = ramp.filter(|_| !taken) {
                let y0 = r.stops[0].0;
                p.rect(
                    Rect::new(0.0, y0, SCR_W, SCR_H - y0),
                    0.0,
                    theme::scrim(0.0),
                    theme::scrim(r.stops[1].1),
                    0.0,
                );
            }
        } else {
            self.wash.draw(p, Rect::FULL);
            for a in &arts {
                p.tex_uv(a.tex, a.uv, a.rect, 0.0, a.tint);
            }
            if let Some(r) = ramp {
                let y0 = r.stops[0].0;
                p.rect(
                    Rect::new(0.0, y0, SCR_W, SCR_H - y0),
                    0.0,
                    theme::scrim(0.0),
                    theme::scrim(r.stops[1].1),
                    0.0,
                );
            }
        }
        if hero_a > 0.01 {
            widgets::hero_scrim(p, hero_a, false);
        }
    }

    fn draw_hero<H: AppLike>(&self, f: &mut DrawFrame<'_, '_, H>, p: Painter, hero_a: f32) {
        let Some(hero) = self.selected_hero() else {
            return;
        };
        let hp = p.alpha(hero_a);
        let measure = f.measure;
        let cur = f.focus.current.filter(|k| k.entry == self.entry).map(|k| k.elem);

        if let Some((out_x, in_x)) = self.slide_offsets() {
            if let Some(old) = self.outgoing_hero.as_ref() {
                let po = hp.translate(out_x, 0.0);
                hero_content(old, po, out_x, measure);
                self.draw_hero_left_actions(po, out_x, false, f.page_alpha, None, measure, 1.0);
            }
            let pi = hp.translate(in_x, 0.0);
            hero_content(hero, pi, in_x, measure);
            self.draw_hero_left_actions(pi, in_x, true, f.page_alpha, cur, measure, f.press.scale);
        } else {
            hero_content(hero, hp, 0.0, measure);
            self.draw_hero_left_actions(hp, 0.0, true, f.page_alpha, cur, measure, f.press.scale);
        }

        // Right-aligned [ TMDB | CUB ] catalog source switcher
        if !self.source_lays.is_empty() {
            let pop = self.source_pop.scale_with(0, f.press.scale);
            widgets::draw_strip(
                hp,
                &self.source_tabs,
                &self.source_lays,
                HERO_ROW_Y,
                HERO_CTRL_D,
                0.0,
                TabGround::Plated { pop },
            );
        }

        if self.heroes.len() > 1 {
            PageDots::new(self.heroes.len())
                .active(self.hero_idx)
                .centered_at(SCR_W * 0.5, HERO_ROW_Y + HERO_CTRL_D + space::SM)
                .draw(&Env::inert(), hp);
        }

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
        let label = c"Открыть";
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
            if col >= model.cards.len() {
                // "Показать ещё" tail card
                let r = RowStyle::HOME.tile_radius(rect, scale);
                let fill = if focused && self.snap.pos > 0.5 {
                    theme::ACCENT
                } else {
                    [1.0, 1.0, 1.0, 0.08]
                };
                let ink = if focused && self.snap.pos > 0.5 {
                    theme::ACCENT_INK
                } else {
                    theme::TEXT_PRIMARY
                };
                p.rrect(rect, r, r, fill);
                let cx = rect.x + rect.w * 0.5;
                let cy = rect.y + rect.h * 0.44;
                if model.more_rx.is_some() {
                    Spinner::new(cx, cy, 24.0 * scale)
                        .phase(self.wait.ms())
                        .tint(ink)
                        .draw(&Env::inert(), p);
                } else {
                    let icon_d = 46.0 * scale;
                    crate::ui::icons::draw(
                        p,
                        Icon::Plus,
                        Rect::new(cx - icon_d * 0.5, cy - icon_d * 0.5, icon_d, icon_d),
                        ink,
                    );
                }
                let txt = if model.more_rx.is_some() {
                    c"Загрузка…"
                } else {
                    c"Показать ещё"
                };
                Label::new(txt.as_ptr(), theme::size::BODY, ink)
                    .bold()
                    .h(HAlign::Center)
                    .v(VAlign::Middle)
                    .draw(
                        p,
                        Rect::new(rect.x + 12.0, cy + 36.0 * scale, rect.w - 24.0, 40.0 * scale),
                    );
            } else {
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
}

impl<H: AppLike> Machine<H> for OnlineScreen {
    type Ev = ScreenEvent<H>;

    fn step(&mut self, ev: &Self::Ev, cx: &Cx<'_, H>, fx: &mut Effects<'_, H>) -> Handled {
        match ev {
            ScreenEvent::Enter(_) => {
                self.sync_config(fx);
                if self.configured && !self.landed && self.shelves_rx.is_none() {
                    self.request_shelves(fx);
                }
                if self.has_content() {
                    if self.snap_target < 0.5 {
                        fx.seat(FocusTarget::Elem(self.key(HERO_PLAY_ELEM)));
                    }
                } else if !self.configured || self.failed.is_some() || self.landed {
                    fx.seat(FocusTarget::Elem(self.key(ACTION_BTN_OVERLAY)));
                }
                fx.invalidate(Provenance::Input);
            }
            ScreenEvent::Cover => {
                self.covered = true;
            }
            ScreenEvent::Uncover => {
                self.covered = false;
                self.hero_auto = HERO_AUTO_S;
                self.sync_config(fx);
            }
            ScreenEvent::Tick(t) => self.tick(*t, cx, fx),
            ScreenEvent::Activate(elem) => self.activate(*elem, fx),
            ScreenEvent::PressCommit(_) => {
                if let Some(key) = cx.focus.current.filter(|k| k.entry == self.entry) {
                    self.activate(key.elem, fx);
                }
            }
            ScreenEvent::FocusMoved { to, by, .. } => {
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
                fx.invalidate(Provenance::Input);
            }
            ScreenEvent::Input(InputEvent { kind, .. }) => match kind {
                InputKind::Key {
                    key,
                    edge: Edge::Down | Edge::Repeat,
                    at_edge,
                    ..
                } if *at_edge && matches!(key, Key::Left | Key::Right) => {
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
                    if self.snap_target >= 0.5 || self.snap.pos >= 0.5 {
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

impl<H: AppLike> Focusable<H> for OnlineScreen {
    fn groups(&self, cx: &Cx<'_, H>, out: &mut Vec<GroupSpec>) {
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
                reachable: AxisMask(0),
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
        if *key == ACTION_BTN_OVERLAY && !self.has_content() {
            return Some(STATUS_GROUP);
        }
        if hero_elem_index(*key).is_some() && self.has_content() {
            return Some(HERO_GROUP);
        }
        self.locate(*key).map(|(r, _)| shelf_group(r))
    }

    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, _: &Cx<'_, H>) -> Step<u32> {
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
        let Some((row, col)) = self.locate(key.elem) else {
            return Step::Edge;
        };
        let next = match dir {
            Dir::Left => col.checked_sub(1),
            Dir::Right => Some(col + 1),
            _ => None,
        };
        next.and_then(|c| self.rows[row].elems.get(c))
            .map_or(Step::Edge, |&e| Step::Move(self.key(e)))
    }

    fn place(&self, key: &u32, cx: &Cx<'_, H>, at: At) -> Option<Placed> {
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
        if group == HERO_GROUP {
            return self.key(HERO_PLAY_ELEM);
        }
        if group == STATUS_GROUP {
            return self.key(ACTION_BTN_OVERLAY);
        }
        for (i, row) in self.rows.iter().enumerate() {
            if shelf_group(i) == group && !row.elems.is_empty() {
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    MARGIN_X,
                    CARD_W + GAP,
                    CARD_W,
                    self.eff_scroll_x(i),
                    row.elems.len(),
                    from.index.unwrap_or(0) as usize,
                );
                return self.key(row.elems[col.min(row.elems.len() - 1)]);
            }
        }
        self.key(HomeTab::Online.strip_elem())
    }
}

impl<H: AppLike> Screen<H> for OnlineScreen {
    fn name(&self) -> &'static str {
        NAME
    }
    fn strip_reachable(&self) -> bool {
        self.snap_target < 0.5 || !self.has_content()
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
        if self.snap.pos > 0.5 {
            self.draw_grid_tile(row, col, true, f, p);
        }
    }

    fn links(&self, out: &mut Vec<Link>) {
        use crate::ui::containers::tabs::STRIP;
        let mut chain: Vec<GroupId> = Vec::new();
        if !self.has_content() {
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
            .u32(self.rows.len() as u32)
            .f32(self.scroll.pos);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "online configured={} landed={} rows={}",
            self.configured,
            self.landed,
            self.rows.len()
        ));
    }
}
