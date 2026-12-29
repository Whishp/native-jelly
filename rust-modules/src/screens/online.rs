//! The Online tab: Lampa-style TMDB shelves & search powered by the user's `videolibarr` server.
//!
//! Modeled directly on `screens::favourites` (`CardRow` horizontal poster shelves, `PageGround`,
//! `StatusOverlay`, D-pad + Magic Remote focus engine), with a top action bar for Search
//! (raising the webOS virtual keyboard), Refresh, and Videolibarr Settings.
use std::borrow::Cow;
use std::ffi::CString;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::online::{ApiError, OnlineCard, OnlineKind, OnlineShelf, OnlineSource};
use crate::screens::registry::{
    AppFx, AppLike, ContentReq, HomeTab, OnlineCmd, OnlineDetailArg,
};
use crate::ui::card_row::{self, CardRow, RowStyle, TileLabel};
use crate::ui::consts::{CARD_H, CARD_W, MARGIN_X, MARGIN_Y, SCR_H, SCR_W};
use crate::ui::frame::Budget;
use crate::ui::screen::{
    Activate, At, AxisMask, Dir, DrawFrame, EdgeRule, ElemKind, Focusable, GroupKind, GroupSpec,
    Hover, Link, Placed, RenderStrategy, Screen, ScreenEvent, Seat, Step, Stop,
};
use crate::ui::text_buffer::TextBuffer;
use crate::ui::tile::{TileFacts, TileKind};
use crate::ui::theme::{self, space};
use crate::ui::widgets::{self, Art, Button, PageGround, StatusKind, StatusOverlay, CONTROL_GAP};
use crate::ui::{Env, Painter, Rect, Spring, View};
use nj_machine::machine::{
    Canon, Cx, Delivery, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent,
    InputKind, InstanceId, Key, LogicalState, Machine, MachineId, Measure, TextEdit,
};
use nj_machine::present::Provenance;

pub(crate) const NAME: &str = "online";
pub(crate) const SHAPE: &str = "Online{configured:bool,busy:bool,landed:bool,failed:bool,searching:bool,rows:u32,scroll:f32}";

const BAR_TOP: f32 = widgets::TOP_BAR_BOTTOM + space::MD;
const BAR_H: f32 = 60.0;
const CONTENT_TOP: f32 = BAR_TOP + BAR_H + space::LG;
const HEAD_TO_ROW: f32 = 60.0;

const SEARCH_BTN: u32 = 10;
const SOURCE_BTN: u32 = 14;
const REFRESH_BTN: u32 = 11;
const SETTINGS_BTN: u32 = 12;
const CLEAR_SEARCH_BTN: u32 = 13;
const ACTION_BTN_OVERLAY: u32 = 1;

const BAR_GROUP: GroupId = GroupId(0x4F4E_4C01);
const STATUS_GROUP: GroupId = GroupId(0x4F4E_4C02);
const FIRST_ELEM: u32 = 64;

fn shelf_group(i: usize) -> GroupId {
    GroupId(0x4F4E_4C10 + i as u32)
}

fn poster_style() -> RowStyle {
    RowStyle {
        w: CARD_W,
        h: CARD_H,
        circular: false,
        ..RowStyle::HOME
    }
}

fn block_h(expansion: f32) -> f32 {
    HEAD_TO_ROW
        + CARD_H
        + crate::ui::consts::UNDER_LABEL_AIR
        + card_row::under_band(expansion)
}

fn shelf_top(index: usize, rows: &[Row]) -> f32 {
    CONTENT_TOP
        + rows
            .iter()
            .take(index)
            .map(|r| block_h(r.motion.band_expand()))
            .sum::<f32>()
}

fn reveal_shelf(scroll: f32, rows: &[Row], focused: usize) -> f32 {
    if focused >= rows.len() {
        return 0.0;
    }
    let origin = CONTENT_TOP
        + (0..focused)
            .map(|i| block_h(if i == focused { 1.0 } else { 0.0 }))
            .sum::<f32>();
    let total_h = CONTENT_TOP
        + (0..rows.len())
            .map(|i| block_h(if i == focused { 1.0 } else { 0.0 }))
            .sum::<f32>()
        + MARGIN_Y;
    card_row::reveal(
        scroll,
        origin + block_h(1.0) - (SCR_H - MARGIN_Y),
        origin - CONTENT_TOP,
        (total_h - SCR_H).max(0.0),
    )
}

struct Row {
    key: String,
    title: String,
    cards: Vec<OnlineCard>,
    elems: Vec<u32>,
    motion: CardRow,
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

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

pub(crate) struct OnlineScreen {
    entry: EntryId,
    instance: InstanceId,
    configured: bool,
    source: OnlineSource,
    last_url: String,
    shelves_rx: Option<Receiver<Result<Vec<OnlineShelf>, ApiError>>>,
    search_rx: Option<Receiver<Result<Vec<OnlineCard>, ApiError>>>,
    landed: bool,
    failed: Option<String>,
    wait: widgets::PageWait,
    next_elem: u32,
    base_shelves: Vec<OnlineShelf>,
    search_query: String,
    search_results: Option<Vec<OnlineCard>>,
    editing_search: Option<TextBuffer>,
    rows: Vec<Row>,
    scroll: Spring,
    scroll_target: f32,
    ground: PageGround,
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
            shelves_rx: None,
            search_rx: None,
            landed: false,
            failed: None,
            wait: Default::default(),
            next_elem: FIRST_ELEM,
            base_shelves: Vec::new(),
            search_query: String::new(),
            search_results: None,
            editing_search: None,
            rows: Vec::new(),
            scroll: Spring::at(0.0),
            scroll_target: 0.0,
            ground: PageGround::new(),
        }
    }

    fn key(&self, elem: u32) -> FocusKey<u32> {
        FocusKey {
            entry: self.entry,
            elem,
        }
    }

    fn sync_config<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        let cfg = crate::online::config_current();
        let now_cfg = cfg.is_configured();
        let now_url = cfg.normalized_url();
        if now_cfg != self.configured || now_url != self.last_url {
            self.configured = now_cfg;
            self.last_url = now_url;
            self.base_shelves.clear();
            self.rows.clear();
            self.landed = false;
            self.failed = None;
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
        fx.push(Fx::App(AppFx::Online(OnlineCmd::LoadShelves { source, reply })));
    }

    fn request_search<H: AppLike>(&mut self, query: String, fx: &mut Effects<'_, H>) {
        let q = query.trim().to_owned();
        if q.is_empty() {
            self.search_query.clear();
            self.search_results = None;
            self.rebuild_rows();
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

    fn open_search<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        self.editing_search = Some(TextBuffer::new(self.search_query.clone(), usize::MAX));
        self.keyboard(true, fx);
    }

    fn close_search<H: AppLike>(&mut self, submit: bool, fx: &mut Effects<'_, H>) {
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
        if let Some(ref items) = self.search_results {
            if !items.is_empty() {
                let key = format!("search:{}", self.search_query);
                let elems = (0..items.len())
                    .map(|_| {
                        let e = self.next_elem;
                        self.next_elem += 1;
                        e
                    })
                    .collect();
                let motion = take_motion(&key);
                self.rows.push(Row {
                    key,
                    title: format!("Поиск: {}", self.search_query),
                    cards: items.clone(),
                    elems,
                    motion,
                });
            }
        }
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
                cards: shelf.items.clone(),
                elems,
                motion,
            });
        }
        self.scroll_target = self.scroll_target.min(self.max_scroll());
    }

    fn max_scroll(&self) -> f32 {
        (shelf_top(self.rows.len(), &self.rows) + MARGIN_Y - SCR_H).max(0.0)
    }

    fn poll<H: AppLike>(&mut self, fx: &mut Effects<'_, H>) {
        if let Some(rx) = &self.shelves_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.shelves_rx = None;
                    match res {
                        Ok(shelves) => {
                            self.base_shelves = shelves;
                            self.landed = true;
                            self.failed = None;
                            self.rebuild_rows();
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
                            self.rebuild_rows();
                            self.scroll_target = 0.0;
                        }
                        Err(e) => {
                            nj_base::eventlog::log(&format!("online: search failed: {}", e.message()));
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

    fn bar_buttons(&self) -> Vec<(u32, String)> {
        let search_label = if let Some(ref buf) = self.editing_search {
            format!("Поиск: {}|", buf.text())
        } else if !self.search_query.is_empty() {
            format!("Поиск: {}", self.search_query)
        } else {
            "Поиск фильмов и сериалов".into()
        };
        let mut out = vec![
            (SEARCH_BTN, search_label),
            (SOURCE_BTN, self.source.button_label().into()),
            (REFRESH_BTN, "Обновить".into()),
            (SETTINGS_BTN, "Настройки Videolibarr".into()),
        ];
        if !self.search_query.is_empty() {
            out.push((CLEAR_SEARCH_BTN, "Сбросить поиск".into()));
        }
        out
    }

    fn bar_rects(&self, measure: &dyn Measure) -> Vec<(u32, String, Rect)> {
        let mut x = MARGIN_X;
        let mut out = Vec::new();
        for (elem, label) in self.bar_buttons() {
            let cs = cstr(&label);
            let w = Button::pill_w_measured(&cs, theme::size::BODY, false, false, measure).max(160.0);
            out.push((elem, label, Rect::new(x, BAR_TOP, w, BAR_H)));
            x += w + CONTROL_GAP;
        }
        out
    }

    fn locate(&self, elem: u32) -> Option<(usize, usize)> {
        self.rows
            .iter()
            .enumerate()
            .find_map(|(r, row)| row.elems.iter().position(|&e| e == elem).map(|c| (r, c)))
    }

    fn tile_rect(&self, row: usize, col: usize, at: At) -> Rect {
        let style = poster_style();
        let scroll = if at == At::Drawn {
            self.scroll.pos
        } else {
            self.scroll_target
        };
        let origin = shelf_top(row, &self.rows);
        card_row::tile_rect(
            col,
            style.margin_x,
            style.w + style.gap,
            self.rows[row].motion.scroll_x(),
            origin + HEAD_TO_ROW - scroll,
            (style.w, style.h),
        )
    }

    fn reveal(&mut self, key: FocusKey<u32>) {
        if let Some((row, _)) = self.locate(key.elem) {
            self.scroll_target = reveal_shelf(self.scroll_target, &self.rows, row);
        } else {
            self.scroll_target = 0.0;
        }
    }

    fn overlay(&self, ms: u32) -> StatusOverlay<'static> {
        let band = Rect::new(0.0, CONTENT_TOP, SCR_W, SCR_H - CONTENT_TOP - MARGIN_Y);
        if !self.configured {
            StatusOverlay::new(band, c"Videolibarr не настроен", StatusKind::Empty)
                .reason(c"Укажите URL сервера Videolibarr в настройках для онлайн-просмотра.")
                .action(c"Настроить Videolibarr")
        } else if self.shelves_rx.is_some() && !self.landed {
            StatusOverlay::new(band, c"Загрузка каталога Online…", StatusKind::Working).phase(ms)
        } else if self.failed.is_some() {
            StatusOverlay::new(
                band,
                c"Не удалось загрузить каталог Videolibarr",
                StatusKind::Failed,
            )
            .reason(c"Проверьте, что сервер Videolibarr доступен в локальной сети.")
            .action(c"Повторить")
            .phase(ms)
        } else {
            StatusOverlay::new(band, c"Каталог пуст", StatusKind::Empty)
                .reason(c"Проверьте TMDB API-ключ в настройках Videolibarr.")
                .action(c"Обновить")
        }
    }

    fn overlay_action_rect(&self, measure: &dyn Measure) -> Option<Rect> {
        if !self.rows.is_empty() {
            return None;
        }
        self.overlay(0).action_frame_measured(measure)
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
            SEARCH_BTN => self.open_search(fx),
            SOURCE_BTN => {
                self.source = self.source.toggle();
                self.search_query.clear();
                self.search_results = None;
                self.shelves_rx = None;
                self.landed = false;
                self.base_shelves.clear();
                self.rebuild_rows();
                self.request_shelves(fx);
                fx.invalidate(Provenance::Input);
            }
            REFRESH_BTN => {
                self.shelves_rx = None;
                self.request_shelves(fx);
                fx.invalidate(Provenance::Input);
            }
            SETTINGS_BTN => {
                fx.push(Fx::App(AppFx::Content(ContentReq::OpenVideolibarrSettings)));
            }
            CLEAR_SEARCH_BTN => {
                self.search_query.clear();
                self.search_results = None;
                self.rebuild_rows();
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
                    let card = self.rows[row].cards[col].clone();
                    fx.push(Fx::App(AppFx::Content(ContentReq::OpenOnlineDetail(
                        OnlineDetailArg { card },
                    ))));
                }
            }
        }
    }

    fn tick<H: AppLike>(&mut self, t: nj_machine::machine::Tick, cx: &Cx<'_, H>, fx: &mut Effects<'_, H>) {
        self.sync_config(fx);
        self.poll(fx);
        self.wait.tick(
            self.configured && !self.landed && self.shelves_rx.is_some(),
            t,
            &mut fx.present(),
        );
        let style = poster_style();
        let focus = cx
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| self.locate(k.elem));
        for (i, row) in self.rows.iter_mut().enumerate() {
            let focused = focus.filter(|(r, _)| *r == i).map(|(_, col)| col);
            row.motion.update(row.elems.len(), focused, &style, t.dt());
        }
        self.ground.key(None, PageGround::CARD_W, t.dt());
        let mut present = fx.present();
        nj_machine::motion::spring(
            &mut self.scroll.pos,
            &mut self.scroll.vel,
            self.scroll_target,
            crate::ui::consts::K_SCROLL,
            t,
            &mut present,
        );
    }

    fn draw_tile<H: AppLike>(
        &self,
        row: usize,
        col: usize,
        focused: bool,
        f: &mut DrawFrame<'_, '_, H>,
        p: Painter,
    ) {
        let model = &self.rows[row];
        let style = poster_style();
        let rest = self.tile_rect(row, col, At::Drawn);
        let press = if focused && f.press.scale > 0.0 {
            f.press.scale
        } else {
            1.0
        };
        let scale = model.motion.scale(col) * press;
        let rect = rest.scaled(scale);
        if crate::ui::on_axis(rect.x, rect.w, SCR_W, 32.0) {
            let srv = crate::online::server_id().raw();
            let card = &model.cards[col];
            let facts = card_facts(card, srv);
            let art = Art::Poster(Some(facts));
            if focused {
                let settle = model.motion.settle_lag(model.elems.len(), col, &style);
                let reveal = model.motion.band_reveal();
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
                }
                .revealed(reveal)
                .settling(settle);
                card_row::draw_focused(p, art, rect, scale, &style, None, &label, f.measure);
            } else {
                card_row::draw_tile(p, art, rect, scale, &style, None);
            }
        }
        if !f.records_stops() {
            return;
        }
        let elem = model.elems[col];
        let Some(placed) = <Self as Focusable<H>>::place(self, &elem, f.cx, At::Drawn) else {
            return;
        };
        f.stop(
            p,
            Stop {
                key: self.key(elem),
                rect: placed.rect,
                rest_rect: placed.rest_rect,
                clip: placed.clip,
                hover: Hover::Focus,
                activate: Activate::Press,
            },
        );
    }
}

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
            ScreenEvent::Uncover => {
                self.sync_config(fx);
            }
            ScreenEvent::WillLeave(_) => {
                self.close_search(false, fx);
                return Handled::No;
            }
            ScreenEvent::Tick(t) => self.tick(*t, cx, fx),
            ScreenEvent::Activate(elem) => self.activate(*elem, fx),
            ScreenEvent::PressCommit(_) => {
                if let Some(key) = cx.focus.current.filter(|k| k.entry == self.entry) {
                    self.activate(key.elem, fx);
                }
            }
            ScreenEvent::FocusMoved { to, .. } => {
                self.reveal(*to);
                fx.invalidate(Provenance::Input);
            }
            ScreenEvent::Input(InputEvent { kind, .. }) => match kind {
                InputKind::SystemKeyboard(false) if self.editing_search.is_some() => {
                    self.close_search(true, fx);
                }
                InputKind::SystemKeyboard(true) => {}
                InputKind::Text(edit) if self.editing_search.is_some() => {
                    if let Some(buf) = &mut self.editing_search {
                        buf.edit(edit);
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
                        fx.invalidate(Provenance::Input);
                    } else {
                        match key {
                            Key::Back => self.close_search(false, fx),
                            Key::Ok => self.close_search(true, fx),
                            Key::Up | Key::Down => {
                                self.close_search(true, fx);
                                return Handled::No;
                            }
                            _ => return Handled::No,
                        }
                    }
                }
                InputKind::Key {
                    key: Key::Back,
                    edge: Edge::Down,
                    ..
                } => {
                    if !self.search_query.is_empty() {
                        self.search_query.clear();
                        self.search_results = None;
                        self.rebuild_rows();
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
        if self.configured {
            let btns = self.bar_rects(cx.measure);
            if let (Some(first), Some(last)) = (btns.first(), btns.last()) {
                let extent = Rect::new(
                    first.2.x,
                    first.2.y,
                    (last.2.x + last.2.w) - first.2.x,
                    BAR_H,
                );
                out.push(GroupSpec {
                    id: BAR_GROUP,
                    kind: GroupKind::Row { wrap: false },
                    seat: Seat::First,
                    reachable: AxisMask::BOTH,
                    edge: [
                        EdgeRule::Geometric,
                        EdgeRule::Geometric,
                        EdgeRule::Stop,
                        EdgeRule::Stop,
                    ],
                    extent,
                    len: btns.len(),
                    elem: ElemKind::Bare,
                });
            }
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
        }
        for (i, row) in self.rows.iter().enumerate() {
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
                extent: self.tile_rect(i, 0, At::SpringTarget),
                len: row.elems.len(),
                elem: ElemKind::Card,
            });
        }
    }

    fn group_of(&self, key: &u32, _: &Cx<'_, H>) -> Option<GroupId> {
        if matches!(*key, SEARCH_BTN | SOURCE_BTN | REFRESH_BTN | SETTINGS_BTN | CLEAR_SEARCH_BTN) {
            return self.configured.then_some(BAR_GROUP);
        }
        if *key == ACTION_BTN_OVERLAY {
            return self.rows.is_empty().then_some(STATUS_GROUP);
        }
        self.locate(*key).map(|(r, _)| shelf_group(r))
    }

    fn neighbour(&self, key: FocusKey<u32>, dir: Dir, _: &Cx<'_, H>) -> Step<u32> {
        let btns = self.bar_buttons();
        if let Some(pos) = btns.iter().position(|(e, _)| *e == key.elem) {
            let next = match dir {
                Dir::Left => pos.checked_sub(1),
                Dir::Right => Some(pos + 1),
                _ => None,
            };
            return next
                .and_then(|i| btns.get(i))
                .map_or(Step::Edge, |(e, _)| Step::Move(self.key(*e)));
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
            .map_or(Step::Edge, |e| Step::Move(self.key(*e)))
    }

    fn place(&self, key: &u32, cx: &Cx<'_, H>, at: At) -> Option<Placed> {
        if matches!(*key, SEARCH_BTN | SOURCE_BTN | REFRESH_BTN | SETTINGS_BTN | CLEAR_SEARCH_BTN) {
            let btns = self.bar_rects(cx.measure);
            let (idx, (_, _, rect)) = btns.iter().enumerate().find(|(_, (e, _, _))| e == key)?;
            return Some(Placed {
                rect: *rect,
                rest_rect: *rect,
                clip: Rect::FULL,
                index: Some(idx as u32),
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
        let (row, col) = self.locate(*key)?;
        let rect = self.tile_rect(row, col, at);
        let painted = if at == At::Drawn {
            rect.scaled(self.rows[row].motion.scale(col))
        } else {
            rect
        };
        let floor = widgets::TOP_BAR_BOTTOM;
        Some(Placed {
            rect: painted,
            rest_rect: rect,
            clip: Rect::new(0.0, floor, SCR_W, SCR_H - floor),
            index: Some(col as u32),
        })
    }

    fn reconcile(&self, want: FocusKey<u32>, _: &Cx<'_, H>) -> FocusKey<u32> {
        if want.entry == self.entry {
            if self.locate(want.elem).is_some() {
                return want;
            }
            if self.configured
                && matches!(
                    want.elem,
                    SEARCH_BTN | SOURCE_BTN | REFRESH_BTN | SETTINGS_BTN | CLEAR_SEARCH_BTN
                )
            {
                return want;
            }
        }
        if let Some(row) = self.rows.first() {
            return self.key(row.elems[0]);
        }
        if !self.configured || self.failed.is_some() {
            return self.key(ACTION_BTN_OVERLAY);
        }
        if self.configured {
            return self.key(SEARCH_BTN);
        }
        self.key(HomeTab::Online.strip_elem())
    }

    fn seat(&self, group: GroupId, from: Placed, _: &Cx<'_, H>) -> FocusKey<u32> {
        if group == BAR_GROUP {
            return self.key(SEARCH_BTN);
        }
        if group == STATUS_GROUP {
            return self.key(ACTION_BTN_OVERLAY);
        }
        for (i, row) in self.rows.iter().enumerate() {
            if shelf_group(i) == group {
                let style = poster_style();
                let col = card_row::column_near_x(
                    from.rect.cx(),
                    style.margin_x,
                    style.w + style.gap,
                    style.w,
                    row.motion.scroll_x(),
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
        true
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
        self.ground.draw(p, Rect::FULL);

        if self.configured {
            let btns = self.bar_rects(f.measure);
            for (elem, label, rect) in btns {
                let focused = f.focus.current == Some(self.key(elem));
                let cs = cstr(&label);
                Button::new(cs.as_ptr(), theme::size::BODY, rect)
                    .focused(focused)
                    .draw(&Env::inert(), p);
                if f.records_stops() {
                    f.stop(
                        p,
                        Stop {
                            key: self.key(elem),
                            rect,
                            rest_rect: rect,
                            clip: Rect::FULL,
                            hover: Hover::Focus,
                            activate: Activate::Direct,
                        },
                    );
                }
            }
        }

        if self.rows.is_empty() {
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

        let focus = f
            .focus
            .current
            .filter(|k| k.entry == self.entry)
            .and_then(|k| self.locate(k.elem));
        for (i, row) in self.rows.iter().enumerate() {
            let y = shelf_top(i, &self.rows) - self.scroll.pos;
            if !crate::ui::on_axis(y, block_h(row.motion.band_expand()), SCR_H, 0.0) {
                continue;
            }
            card_row::draw_heading(
                p,
                &row.title,
                "",
                MARGIN_X,
                y - row.motion.lift(),
                f32::INFINITY,
                f.measure,
            );
            let focused = focus.filter(|(r, _)| *r == i).map(|(_, col)| col);
            for col in (0..row.elems.len()).filter(|c| Some(*c) != focused) {
                self.draw_tile(i, col, false, f, p);
            }
            if let Some(col) = focused {
                self.draw_tile(i, col, true, f, p);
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
        self.draw_tile(row, col, true, f, p);
    }

    fn links(&self, out: &mut Vec<Link>) {
        use crate::ui::containers::tabs::STRIP;
        let mut chain: Vec<GroupId> = Vec::new();
        if self.configured {
            chain.push(BAR_GROUP);
        }
        if self.rows.is_empty() {
            if !self.configured || self.failed.is_some() || self.landed {
                chain.push(STATUS_GROUP);
            }
        } else {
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
            .bool(self.editing_search.is_some())
            .u32(self.rows.len() as u32)
            .f32(self.scroll.pos);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "online configured={} landed={} rows={} search={}",
            self.configured,
            self.landed,
            self.rows.len(),
            !self.search_query.is_empty()
        ));
    }
}
