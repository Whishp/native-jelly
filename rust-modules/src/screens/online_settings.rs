//! Videolibarr connection settings page (`SettingsPage::Videolibarr`), mounted inside the
//! Settings family stack and reachable directly from the Online tab.
//!
//! Uses `FormTable` + `TableScreen` + `TextBuffer` (mirroring `screens::root_back`) so the
//! webOS on-screen keyboard works identically on LG TV and in the simulator.
use std::borrow::Cow;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::online::{OnlineConfig, OnlineSource, StreamStatus};
use crate::ui::form::{Form, FormId, FormSection, FormTable, RowKey, RowKind};
use crate::ui::frame::Budget;
use crate::ui::route_screen::RouteLayout;
use crate::ui::screen::{
    DrawFrame, FocusSource, FocusTarget, HitSource, RenderStrategy, Screen, ScreenEvent,
};
use crate::ui::table::Row;
use crate::ui::table_screen::{Header, TableScreen};
use crate::ui::text_buffer::TextBuffer;
use crate::ui::Rect;
use nj_machine::machine::{
    Canon, Cx, Delivery, Edge, Effects, EntryId, FocusKey, Fx, GroupId, Handled, InputEvent,
    InputKind, InstanceId, Key, LogicalState, Machine, MachineId, TextEdit,
};
use nj_machine::present::Provenance;
use nj_platform::i18n::msg;

use super::family::{form_activate, form_focus, form_right_target, InnerHost, SettingsPage};
use super::registry::{AppFx, OnlineCmd, BAND};

/// Heartbeat word & text-input routing marker (checked by `app::bridge::text_field_owns_input`).
pub(crate) const NAME: &str = "videolibarr";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowId {
    Url,
    ApiKey,
    DefaultSource,
    SaveAndTest,
    Clear,
}

impl FormId for RowId {
    fn key(&self) -> RowKey {
        RowKey(match self {
            RowId::Url => 0,
            RowId::ApiKey => 1,
            RowId::DefaultSource => 2,
            RowId::SaveAndTest => 3,
            RowId::Clear => 4,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditField {
    Url,
    ApiKey,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Notice {
    Idle,
    Testing,
    Connected(String),
    Error(String),
    Cleared,
}

struct State {
    sel: RowKey,
    url: String,
    api_key: String,
    default_source: OnlineSource,
    editing: Option<EditField>,
    draft: Option<TextBuffer>,
    busy: bool,
    notice: Notice,
}

impl LogicalState for State {
    fn write(&self, w: &mut Canon) {
        w.u32(self.sel.0)
            .u32(self.url.len() as u32)
            .u32(self.api_key.len() as u32)
            .bool(self.editing.is_some())
            .bool(self.busy);
    }
    fn probe(&self, out: &mut String) {
        out.push_str(&format!(
            "videolibarr sel={} url_len={} key_len={} editing={} busy={}",
            self.sel.0,
            self.url.len(),
            self.api_key.len(),
            self.editing.is_some(),
            self.busy
        ));
    }
}

fn mask_key(key: &str) -> String {
    if key.is_empty() {
        return "Не задан (если авторизация выключена)".into();
    }
    let n = key.chars().count();
    if n <= 4 {
        "••••".into()
    } else {
        let tail: String = key.chars().skip(n - 4).collect();
        format!("••••••••{tail}")
    }
}

fn caret_text(buf: &TextBuffer) -> String {
    let t = buf.text();
    let c = buf.caret().min(t.len());
    format!("{}|{}", &t[..c], &t[c..])
}

fn build_form(state: &State) -> Form<RowId, RowId, SettingsPage> {
    let url_detail = match (state.editing, &state.draft) {
        (Some(EditField::Url), Some(buf)) => caret_text(buf),
        _ if !state.url.is_empty() => state.url.clone(),
        _ => "Нажмите OK, чтобы ввести адрес сервера (например http://videolibarr.local:8092)".into(),
    };
    let key_detail = match (state.editing, &state.draft) {
        (Some(EditField::ApiKey), Some(buf)) => caret_text(buf),
        _ => mask_key(&state.api_key),
    };
    let mut url_row = Row::new("URL сервера Videolibarr")
        .detail(&url_detail)
        .dim(state.busy);
    if !state.url.is_empty() || state.editing == Some(EditField::Url) {
        url_row = url_row.server_detail();
    }
    let mut key_row = Row::new("API-ключ (X-Api-Key)")
        .detail(&key_detail)
        .dim(state.busy);
    if state.editing == Some(EditField::ApiKey) {
        key_row = key_row.server_detail();
    }
    let save_detail = if state.busy {
        "Проверка соединения с Videolibarr и TorrServer…"
    } else {
        "Сохранить настройки и проверить доступность TorrServer"
    };
    let src_val = match state.default_source {
        OnlineSource::Tmdb => "TMDB",
        OnlineSource::Cub => "CUB (cub.red)",
    };
    let conn = FormSection::new("Подключение")
        .item(RowId::Url, RowKind::Button, RowId::Url, url_row)
        .item(RowId::ApiKey, RowKind::Button, RowId::ApiKey, key_row)
        .item(
            RowId::DefaultSource,
            RowKind::Button,
            RowId::DefaultSource,
            Row::new("Каталог по умолчанию")
                .detail("Источник при открытии «Каталог» (OK — сменить)")
                .value(src_val)
                .dim(state.busy),
        );
    let actions = FormSection::new("Действия")
        .item(
            RowId::SaveAndTest,
            RowKind::Button,
            RowId::SaveAndTest,
            Row::new("Сохранить и проверить")
                .detail(save_detail)
                .dim(state.busy),
        )
        .item(
            RowId::Clear,
            RowKind::Button,
            RowId::Clear,
            Row::new("Очистить настройки")
                .detail("Удалить сохранённый URL и ключ")
                .dim(state.busy),
        );
    Form::new().section(conn).section(actions)
}

pub(crate) struct OnlineSettingsPage {
    entry: EntryId,
    form: FormTable<RowId, RowId, SettingsPage>,
    state: State,
    header_copy: String,
    pending: Option<Receiver<Result<StreamStatus, String>>>,
}

impl OnlineSettingsPage {
    pub(crate) fn new(entry: EntryId) -> Self {
        let saved = crate::online::config_current();
        let initial_url = if saved.url.is_empty() {
            crate::online::default_url_hint()
        } else {
            saved.url
        };
        let mut page = Self {
            entry,
            form: FormTable::new(BAND),
            state: State {
                sel: RowId::Url.key(),
                url: initial_url,
                api_key: saved.api_key,
                default_source: saved.default_source,
                editing: None,
                draft: None,
                busy: false,
                notice: Notice::Idle,
            },
            header_copy: String::new(),
            pending: None,
        };
        page.rebuild();
        page
    }

    fn rebuild(&mut self) {
        self.header_copy = match &self.state.notice {
            Notice::Idle => {
                "Укажите адрес вашего сервера Videolibarr в локальной сети (обычно порт 8092)."
                    .into()
            }
            Notice::Testing => "Сохранение и проверка подключения к Videolibarr…".into(),
            Notice::Connected(info) => format!("Подключено ({info}). Откройте вкладку «Каталог»."),
            Notice::Error(err) => format!("Ошибка подключения: {err}"),
            Notice::Cleared => "Настройки Videolibarr очищены.".into(),
        };
        let keep = self.form.selected_id().copied().unwrap_or(RowId::Url);
        self.form.table.compact = false;
        self.form.set(build_form(&self.state), Some(&keep));
        self.form.table.list_focused = true;
    }

    fn view(&self) -> TableScreen<'_> {
        TableScreen::new(
            Header::new(
                RouteLayout::screen(),
                Some(msg::settings_title()),
                "Videolibarr",
                &self.header_copy,
            ),
            &self.form.table,
            GroupId(0),
            self.entry,
        )
        .keyed(&self.form)
    }

    fn keyboard(&self, up: bool, fx: &mut Effects<'_, InnerHost>) {
        fx.push(Fx::Deliver(
            MachineId::Instance(InstanceId(0)),
            Delivery::Keyboard { up },
        ));
    }

    fn start_edit(&mut self, field: EditField, fx: &mut Effects<'_, InnerHost>) {
        let seed = match field {
            EditField::Url => self.state.url.clone(),
            EditField::ApiKey => self.state.api_key.clone(),
        };
        self.state.editing = Some(field);
        self.state.draft = Some(TextBuffer::new(seed, usize::MAX));
        self.state.notice = Notice::Idle;
        self.keyboard(true, fx);
        self.changed(fx);
    }

    fn finish_edit(&mut self, commit: bool, fx: &mut Effects<'_, InnerHost>) {
        let Some(field) = self.state.editing.take() else {
            return;
        };
        if let Some(buf) = self.state.draft.take() {
            if commit {
                let text = buf.text().trim().to_owned();
                match field {
                    EditField::Url => self.state.url = text,
                    EditField::ApiKey => self.state.api_key = text,
                }
            }
        }
        self.keyboard(false, fx);
        self.changed(fx);
    }

    fn submit_save(&mut self, fx: &mut Effects<'_, InnerHost>) {
        if self.state.busy {
            return;
        }
        let url = self.state.url.trim().to_owned();
        if url.is_empty() {
            self.state.notice = Notice::Error("URL пуст".into());
            self.changed(fx);
            return;
        }
        let (reply, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.state.busy = true;
        self.state.notice = Notice::Testing;
        fx.push(Fx::App(AppFx::Online(OnlineCmd::SaveAndTest {
            url,
            api_key: self.state.api_key.trim().to_owned(),
            default_source: self.state.default_source,
            reply,
        })));
        self.changed(fx);
    }

    fn activate(&mut self, key: u32, fx: &mut Effects<'_, InnerHost>) {
        let Some(id) = form_activate(&self.form, key, fx) else {
            return;
        };
        if self.state.busy {
            return;
        }
        match id {
            RowId::Url => self.start_edit(EditField::Url, fx),
            RowId::ApiKey => self.start_edit(EditField::ApiKey, fx),
            RowId::DefaultSource => {
                self.state.default_source = match self.state.default_source {
                    OnlineSource::Tmdb => OnlineSource::Cub,
                    OnlineSource::Cub => OnlineSource::Tmdb,
                };
                if !self.state.url.trim().is_empty() {
                    let _ = crate::online::save_config(OnlineConfig {
                        url: self.state.url.trim().to_owned(),
                        api_key: self.state.api_key.trim().to_owned(),
                        default_source: self.state.default_source,
                    });
                }
                self.changed(fx);
            }
            RowId::SaveAndTest => self.submit_save(fx),
            RowId::Clear => {
                self.state.url.clear();
                self.state.api_key.clear();
                self.state.default_source = OnlineSource::Tmdb;
                let _ = crate::online::save_config(OnlineConfig::default());
                self.state.notice = Notice::Cleared;
                self.changed(fx);
            }
        }
    }

    fn changed(&mut self, fx: &mut Effects<'_, InnerHost>) {
        self.rebuild();
        fx.invalidate(Provenance::Input);
    }

    fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        let res = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Disconnected) => Err("cancelled".into()),
            Err(TryRecvError::Empty) => return false,
        };
        self.pending = None;
        self.state.busy = false;
        self.state.notice = match res {
            Ok(st) => {
                let info = if st.configured {
                    st.public_url.unwrap_or_else(|| "TorrServer готов".into())
                } else {
                    "TorrServer не настроен в Videolibarr".into()
                };
                nj_base::eventlog::log(&format!(
                    "online: settings verified (torrserver_configured={})",
                    st.configured
                ));
                Notice::Connected(info)
            }
            Err(err) => {
                nj_base::eventlog::log(&format!("online: settings test failed: {err}"));
                Notice::Error(err)
            }
        };
        self.rebuild();
        true
    }

    fn editing_key(&mut self, key: Key, sym: u32, fx: &mut Effects<'_, InnerHost>) -> Option<Handled> {
        let edit = match (key, sym) {
            (Key::Left, _) => Some(TextEdit::Left),
            (Key::Right, _) => Some(TextEdit::Right),
            (_, crate::ui::consts::SDLK_BACKSPACE) => Some(TextEdit::Backspace),
            (_, crate::ui::consts::SDLK_CLEAR) => Some(TextEdit::Clear),
            _ => None,
        };
        if let (Some(edit), Some(draft)) = (edit, &mut self.state.draft) {
            draft.edit(&edit);
            self.changed(fx);
            return Some(Handled::Yes);
        }
        match key {
            Key::Back => {
                self.finish_edit(false, fx);
                Some(Handled::Yes)
            }
            Key::Ok => {
                self.finish_edit(true, fx);
                Some(Handled::Yes)
            }
            Key::Up | Key::Down => {
                self.finish_edit(true, fx);
                Some(Handled::No)
            }
            _ => None,
        }
    }
}

impl Machine<InnerHost> for OnlineSettingsPage {
    type Ev = ScreenEvent<InnerHost>;
    fn step(
        &mut self,
        ev: &Self::Ev,
        cx: &Cx<'_, InnerHost>,
        fx: &mut Effects<'_, InnerHost>,
    ) -> Handled {
        match ev {
            ScreenEvent::Mount => {
                fx.seat(FocusTarget::Elem(FocusKey {
                    entry: self.entry,
                    elem: self.state.sel.0,
                }));
                Handled::Yes
            }
            ScreenEvent::Tick(t) => {
                if self.poll() {
                    fx.invalidate(Provenance::Input);
                }
                self.form
                    .table
                    .update(t.dt(), RouteLayout::screen().sectioned_table().h);
                Handled::Yes
            }
            ScreenEvent::FocusMoved { to, .. } => {
                form_focus(&mut self.form, to.elem);
                if let Some(key) = self.form.key_at(self.form.table.sel.max(0) as usize) {
                    self.state.sel = key;
                }
                Handled::Yes
            }
            ScreenEvent::Activate(key) => {
                self.activate(*key, fx);
                Handled::Yes
            }
            ScreenEvent::WillLeave(_) => {
                self.finish_edit(false, fx);
                Handled::No
            }
            ScreenEvent::Input(InputEvent { kind, .. }) => match kind {
                InputKind::SystemKeyboard(false) => {
                    if self.state.editing.is_some() {
                        self.finish_edit(true, fx);
                    }
                    Handled::Yes
                }
                InputKind::SystemKeyboard(true) => Handled::Yes,
                InputKind::Text(edit) => {
                    if let Some(draft) = &mut self.state.draft {
                        draft.edit(edit);
                        self.changed(fx);
                    }
                    Handled::Yes
                }
                InputKind::Key { key, sym, edge, .. }
                    if *edge != Edge::Up && self.state.editing.is_some() =>
                {
                    self.editing_key(*key, *sym, fx).unwrap_or(Handled::No)
                }
                InputKind::Key {
                    key: Key::Right,
                    at_edge: true,
                    ..
                } => {
                    if let Some(key) = cx
                        .focus
                        .current
                        .and_then(|k| form_right_target(&self.form, k.elem))
                    {
                        self.activate(key, fx);
                    }
                    Handled::Yes
                }
                _ => Handled::No,
            },
            _ => Handled::No,
        }
    }
}

crate::focusable_via_view!(OnlineSettingsPage, InnerHost, view);

impl Screen<InnerHost> for OnlineSettingsPage {
    fn name(&self) -> &'static str {
        NAME
    }
    fn state(&self) -> &dyn LogicalState {
        &self.state
    }
    fn crumb(&self, _cx: &Cx<'_, InnerHost>) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(msg::settings_title()))
    }
    fn prepare(&mut self, _b: &mut Budget, _cx: &Cx<'_, InnerHost>) {}
    fn draw(&mut self, f: &mut DrawFrame<'_, '_, InnerHost>) {
        crate::ui::screen::Part::<InnerHost>::draw(&mut self.view(), f, Rect::FULL);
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
