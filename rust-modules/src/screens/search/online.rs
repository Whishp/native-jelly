//! Online catalog "В библиотеке" badge & subtitle enrichment for Search tiles.
//! Kept out of `screens/search/render.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use crate::search::{Item, Kind, Shelf};
use crate::ui::label::{HAlign, Label, VAlign};
use crate::ui::{theme, Painter, Rect};
use nj_machine::machine::Measure;

pub(super) fn is_in_local_library(shelves: &[Shelf], kind: Kind, item: &Item) -> bool {
    if !matches!(kind, Kind::OnlineMovie | Kind::OnlineShow) {
        return false;
    }
    let Item::Media(media) = item else {
        return false;
    };
    if media.part == "in_library" {
        return true;
    }
    let local_kind = match kind {
        Kind::OnlineMovie => Kind::Movie,
        Kind::OnlineShow => Kind::Show,
        _ => return false,
    };
    let needle = media.title.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    shelves.iter().any(|s| {
        s.kind == local_kind
            && s.items.iter().any(|it| match it {
                Item::Media(local) => {
                    let same_title = local.title.trim().to_lowercase() == needle;
                    let year_ok = media.year <= 0
                        || local.year <= 0
                        || (media.year - local.year).abs() <= 1;
                    same_title && year_ok
                }
                _ => false,
            })
    })
}

pub(super) fn append_in_library_fact(fact: &mut String, in_library: bool) {
    if !in_library {
        return;
    }
    if fact.is_empty() {
        *fact = "В библиотеке".to_owned();
    } else {
        fact.push_str(" \u{b7} В библиотеке");
    }
}

pub(super) fn draw_in_library_badge(p: Painter, measure: &dyn Measure, rect: Rect, scale: f32) {
    let lbl = c"В библиотеке";
    let pad_x = 10.0 * scale;
    let tw = measure.width(lbl, theme::size::CAPTION, true);
    let bh = 28.0 * scale;
    let bw = (tw + pad_x * 2.0).min(rect.w - 16.0 * scale);
    let bx = rect.x + 10.0 * scale;
    let by = rect.y + 10.0 * scale;
    p.rrect(Rect::new(bx, by, bw, bh), bh * 0.5, bh * 0.5, [0.06, 0.08, 0.10, 0.84]);
    Label::new(lbl.as_ptr(), theme::size::CAPTION, theme::TEXT_PRIMARY)
        .bold()
        .h(HAlign::Center)
        .v(VAlign::Middle)
        .draw(p, Rect::new(bx, by, bw, bh));
}
