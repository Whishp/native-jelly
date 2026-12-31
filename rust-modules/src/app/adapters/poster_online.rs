//! Videolibarr artwork proxy hooks (`/api/img/*`) for `app/adapters/poster.rs`.
//! Kept out of `poster.rs` for minimal upstream merge diff and clean portability to Plex (`plyn`).

use super::*;

pub(super) fn is_online_srv(srv: ServerId) -> bool {
    srv == crate::online::POSTER_SERVER_ID
}

pub(super) fn server_gens(srv: ServerId) -> Option<(u32, u32)> {
    if is_online_srv(srv) {
        let gen = crate::online::poster_gen();
        return crate::online::config_current()
            .is_configured()
            .then_some((gen, gen));
    }
    crate::catalog::client_for(srv).map(|c| (c.token_gen(), c.grant_epoch()))
}

pub(super) fn built_online_key(
    srv: ServerId,
    path: &str,
    w: c_int,
    h: c_int,
    png: bool,
) -> Option<&'static str> {
    if !path.starts_with("/api/img/") {
        return None;
    }
    let (tok_gen, _) = server_gens(srv)?;
    let memo = unsafe {
        (*std::ptr::addr_of_mut!(KEY_MEMO)).get_or_insert_with(|| KeyMemo {
            map: std::collections::HashMap::new(),
        })
    };
    let s = memo.get_or_build(srv.raw(), path, w, h, png, tok_gen, || path.to_owned());
    if s.len() > KEY_MAX {
        warn_key_refused(s.len());
        return None;
    }
    Some(s)
}

pub(super) fn fetch_online_artwork(
    srv: ServerId,
    key_s: &str,
    idx: usize,
    gen: u32,
    cache_gen: u64,
    token_gen: u32,
) -> (*mut u8, c_int, c_int, bool, bool) {
    let (mut px, mut w, mut h) = (std::ptr::null_mut(), 0, 0);
    let (mut transient, mut server_error) = (false, false);
    if cache_gen == nj_platform::imgcache::generation() {
        FETCHES.fetch_add(1, Ordering::Relaxed);
        match crate::online::fetch_poster(key_s, token_gen) {
            Some(crate::catalog::ArtFetch::Bytes(b)) if !b.is_empty() => {
                if let Some((iw, ih, rgba)) = img::img_decode_owned(&b) {
                    let p = img::img_malloc_copy(&rgba, || {
                        format!("{iw}x{ih} online artwork, {} bytes fetched", b.len())
                    });
                    if !p.is_null() {
                        (px, w, h) = (p, iw as c_int, ih as c_int);
                    }
                }
            }
            Some(crate::catalog::ArtFetch::Bytes(_)) => {
                transient = true;
                warn_fetch_failed(srv, ArtFail::Empty);
            }
            Some(outcome) => {
                server_error = matches!(outcome, crate::catalog::ArtFetch::Status(s) if is_server_error(s));
                transient = is_transient(&outcome) && !server_error;
                warn_fetch_failed(srv, ArtFail::NoResponse);
            }
            None => {
                transient = true;
                warn_fetch_failed(srv, ArtFail::NoServer);
            }
        }
        trace::disk(idx, gen, "net");
    }
    (px, w, h, transient, server_error)
}
