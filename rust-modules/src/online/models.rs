//! Typed DTOs for `videolibarr` catalog, release search, and TorrServer stream responses.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OnlineSource {
    #[default]
    Tmdb,
    Cub,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OnlineKind {
    Movie,
    Series,
}

impl OnlineKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Movie => "movie",
            Self::Series => "series",
        }
    }

    pub(crate) fn from_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("series") || s.eq_ignore_ascii_case("tv") {
            Self::Series
        } else {
            Self::Movie
        }
    }
}

/// Stable `ratingKey` encoding for online catalog items (`"movie:<tmdb_id>"` / `"series:<tmdb_id>"`).
pub(crate) fn format_rk(kind: OnlineKind, tmdb_id: i64) -> String {
    format!("{}:{tmdb_id}", kind.as_str())
}

/// Parse an online item `ratingKey` (`"movie:<id>"` or `"series:<id>"`).
pub(crate) fn parse_rk(rk: &str) -> Option<(OnlineKind, i64)> {
    let (prefix, rest) = rk.split_once(':')?;
    let kind = match prefix {
        "movie" => OnlineKind::Movie,
        "series" => OnlineKind::Series,
        _ => return None,
    };
    let id = rest.parse::<i64>().ok()?;
    (id > 0).then_some((kind, id))
}

/// Convert TMDB full image URL or `/api/img/...` path into a relative `/api/img/...` path
/// served by `videolibarr`'s local disk image cache.
pub(crate) fn normalize_img_path(raw: Option<&str>) -> String {
    let s = raw.unwrap_or("").trim();
    if s.is_empty() {
        return String::new();
    }
    if s.starts_with("/api/img/") {
        return s.to_owned();
    }
    if let Some(rest) = s.strip_prefix("https://image.tmdb.org/t/p/") {
        return format!("/api/img/{rest}");
    }
    if let Some(rest) = s.strip_prefix("http://image.tmdb.org/t/p/") {
        return format!("/api/img/{rest}");
    }
    if s.starts_with('/') {
        // Bare TMDB file path like `/abc123.jpg`
        return format!("/api/img/w342{s}");
    }
    String::new()
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OnlineCard {
    pub tmdb_id: i64,
    pub kind: OnlineKind,
    pub title: String,
    pub title_ru: String,
    pub year: Option<i32>,
    pub poster: String,
    pub backdrop: String,
    pub rating: f32,
    pub overview: String,
    pub in_library: bool,
}

impl Default for OnlineKind {
    fn default() -> Self {
        Self::Movie
    }
}

impl OnlineCard {
    pub(crate) fn display_title(&self) -> &str {
        if !self.title_ru.is_empty() {
            &self.title_ru
        } else {
            &self.title
        }
    }

    pub(crate) fn from_json(v: &Value, default_kind: Option<OnlineKind>) -> Option<Self> {
        let tmdb_id = v.get("tmdb_id")?.as_i64()?;
        let kind = v
            .get("kind")
            .and_then(Value::as_str)
            .map(OnlineKind::from_str)
            .or(default_kind)
            .unwrap_or(OnlineKind::Movie);
        let title = v.get("title").and_then(Value::as_str).unwrap_or("").trim().to_owned();
        let title_ru = v
            .get("title_ru")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        if title.is_empty() && title_ru.is_empty() {
            return None;
        }
        let year = v.get("year").and_then(|y| {
            y.as_i64()
                .map(|n| n as i32)
                .or_else(|| y.as_str().and_then(|s| s.parse::<i32>().ok()))
        });
        let poster = normalize_img_path(v.get("poster").and_then(Value::as_str));
        let backdrop = normalize_img_path(v.get("backdrop").and_then(Value::as_str));
        let rating = v
            .get("rating")
            .or_else(|| v.get("vote_average"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let overview = v
            .get("overview")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        Some(Self {
            tmdb_id,
            kind,
            title: if title.is_empty() { title_ru.clone() } else { title },
            title_ru,
            year,
            poster,
            backdrop,
            rating,
            overview,
            in_library: v.get("in_library").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OnlineShelf {
    pub key: String,
    pub title: String,
    pub items: Vec<OnlineCard>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OnlineCredit {
    pub name: String,
    pub character: String,
    pub profile: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OnlineDetails {
    pub card: OnlineCard,
    /// Local media-server item ID (Jellyfin ItemId or Plex ratingKey) when the title is on disk.
    pub library_item_id: Option<String>,
    pub in_watchlist: bool,
    pub genres: Vec<String>,
    pub tagline: String,
    pub runtime: Option<i32>,
    pub imdb_rating: Option<f32>,
    pub tomato_rating: Option<i32>,
    pub vote_average: f32,
    pub status: String,
    pub cast: Vec<OnlineCredit>,
    pub recommendations: Vec<OnlineCard>,
}

#[derive(Clone, Debug)]
pub(crate) struct OnlineEpisode {
    pub episode: i32,
    pub title: String,
    pub overview: String,
    pub still: String,
    pub air_date: String,
    pub runtime: Option<i32>,
    pub have: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct OnlineSeason {
    pub season: i32,
    pub name: String,
    pub episodes: Vec<OnlineEpisode>,
}

#[derive(Clone, Debug)]
pub(crate) struct OnlineRelease {
    pub title: String,
    pub indexer: String,
    pub seeders: i64,
    pub leechers: i64,
    pub size: u64,
    pub publish_date: i64,
    pub score: i64,
    pub resolution: String,
    pub source: String,
    pub codec: String,
    pub audio_codec: String,
    pub hdr: Vec<String>,
    pub eps: Vec<(i32, i32)>,
    pub ru_groups: Vec<String>,
    pub voices_by_type: Vec<(String, Vec<String>)>,
    pub no_ru_audio: Option<String>,
    pub is_banned: bool,
    pub tv_compat_warnings: Vec<String>,
    /// Exact JSON object returned by `POST /api/search/releases`, passed back verbatim to `/api/stream/prepare`.
    pub raw: Value,
}

/// Starfish Load declaration derived from a release's attributes.
#[derive(Clone, Debug)]
pub(crate) struct PlaybackDecl {
    pub vcodec: String,
    pub acodec: String,
    pub is_4k: bool,
    pub dovi_profile: u8,
    pub atmos: bool,
}

impl OnlineRelease {
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        let title = v.get("title")?.as_str()?.trim().to_owned();
        if title.is_empty() {
            return None;
        }
        let indexer = v
            .get("indexer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let seeders = v.get("seeders").and_then(Value::as_i64).unwrap_or(0);
        let leechers = v.get("leechers").and_then(Value::as_i64).unwrap_or(0);
        let size = v.get("size").and_then(Value::as_u64).unwrap_or(0);
        let publish_date = v.get("publish_date").and_then(Value::as_i64).unwrap_or(0);
        let score = v.get("score").and_then(Value::as_i64).unwrap_or(0);
        let resolution = v
            .get("resolution")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let source = v
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let codec = v.get("codec").and_then(Value::as_str).unwrap_or("").to_owned();
        let audio_codec = v
            .get("audioCodec")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let hdr = v
            .get("hdr")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let eps = v
            .get("eps")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|pair| {
                        let p = pair.as_array()?;
                        let s = p.first()?.as_i64()? as i32;
                        let e = p.get(1)?.as_i64()? as i32;
                        (s > 0 && e >= 0).then_some((s, e))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ru_groups = v
            .get("ruGroups")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let is_banned = v.get("isBanned").and_then(Value::as_bool).unwrap_or(false);
        let tv_compat = v.get("tvCompat");
        let tv_compat_warnings = tv_compat
            .and_then(|c| c.get("warnings"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        Some(Self {
            title,
            indexer,
            seeders,
            leechers,
            size,
            publish_date,
            score,
            resolution,
            source,
            codec,
            audio_codec,
            hdr,
            eps,
            ru_groups,
            voices_by_type: Vec::new(),
            no_ru_audio: None,
            is_banned,
            tv_compat_warnings,
            raw: v.clone(),
        })
    }

    /// Derive Starfish Load codec declaration from `videolibarr` scoring metadata.
    pub(crate) fn playback_decl(&self) -> PlaybackDecl {
        let is_4k = self.resolution.eq_ignore_ascii_case("2160p")
            || self.title.to_ascii_lowercase().contains("2160p")
            || self.title.to_ascii_lowercase().contains("4k");
        let vcodec = match self.codec.to_ascii_lowercase().as_str() {
            "h265" | "hevc" | "x265" => "hevc",
            "av1" => "av1",
            "h264" | "avc" | "x264" => "h264",
            _ if is_4k => "hevc",
            _ => "h264",
        }
        .to_owned();
        let audio_lc = self.audio_codec.to_ascii_lowercase();
        let acodec = match audio_lc.as_str() {
            "dd+" | "eac3" | "atmos" => "eac3",
            "aac" => "aac",
            "dts" | "dts-es" | "dts-hd-hra" | "dts-hdma" | "dts-x" => "dts",
            // TrueHD/FLAC/LPCM/DD/unknown → AC-3 (native-jelly converts lossless audio to AC-3 on-device).
            _ => "ac3",
        }
        .to_owned();
        let has_dv = self.hdr.iter().any(|h| h.eq_ignore_ascii_case("dolby-vision"));
        let dovi_profile = if !has_dv {
            0
        } else if vcodec == "av1" {
            10
        } else if is_dv_profile_5(&self.title) {
            5
        } else {
            // Both Profile 8.1 and UHD Blu-Ray Profile 7 declare `DolbyHdrInfo profileId=8`:
            // `ff::demux` inspects the actual container `dovi_conf` and automatically engages
            // on-device `P7 -> P8.1` RPU conversion (dropping EL) when the file is Profile 7.
            8
        };
        let atmos = audio_lc == "atmos";
        PlaybackDecl {
            vcodec,
            acodec,
            is_4k,
            dovi_profile,
            atmos,
        }
    }

    fn short_source(&self) -> Option<&'static str> {
        match self.source.to_ascii_lowercase().as_str() {
            "remux" => Some("BDRemux"),
            "webdl" | "web-dl" => Some("WEB-DL"),
            "webrip" | "web-rip" => Some("WEBRip"),
            "bluray" | "bdrip" => Some("BDRip"),
            "hdtv" => Some("HDTV"),
            "dvd" | "dvdrip" => Some("DVD"),
            _ => {
                let lc = self.title.to_ascii_lowercase();
                if lc.contains("remux") {
                    Some("BDRemux")
                } else if lc.contains("web-dl") || lc.contains("webdl") {
                    Some("WEB-DL")
                } else if lc.contains("bdrip") || lc.contains("blu-ray") || lc.contains("bluray") {
                    Some("BDRip")
                } else if lc.contains("webrip") {
                    Some("WEBRip")
                } else {
                    None
                }
            }
        }
    }

    fn short_hdr(&self) -> String {
        let mut tags: Vec<&str> = Vec::new();
        for h in &self.hdr {
            let tag = match h.to_ascii_lowercase().as_str() {
                "dolby-vision" | "dv" => "DV",
                "hdr10+" | "hdr10plus" => "HDR10+",
                "hdr10" => "HDR10",
                "hdr" => "HDR",
                "hlg" => "HLG",
                _ => continue,
            };
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        if tags.contains(&"HDR10+") {
            tags.retain(|t| *t != "HDR10" && *t != "HDR");
        } else if tags.contains(&"HDR10") {
            tags.retain(|t| *t != "HDR");
        }
        tags.join("/")
    }

    fn fmt_size_short(&self) -> Option<String> {
        if self.size == 0 {
            return None;
        }
        let gb = (self.size as f64) / (1024.0 * 1024.0 * 1024.0);
        if gb >= 1.0 {
            Some(format!("{gb:.1} GB"))
        } else {
            let mb = (self.size as f64) / (1024.0 * 1024.0);
            Some(format!("{mb:.0} MB"))
        }
    }

    /// True when the release carries a warning that still applies on `native-jelly`
    /// (Profile 7 MKV is converted to Profile 8.1 on-device by `ff::demux`, so it is not a blocker).
    pub(crate) fn has_blocking_tv_warn(&self) -> bool {
        self.tv_compat_warnings.iter().any(|w| w != "dv_mkv_p7")
    }

    pub(crate) fn is_live(&self) -> bool {
        self.seeders > 0
    }

    pub(crate) fn is_4k(&self) -> bool {
        self.resolution.eq_ignore_ascii_case("2160p")
            || self.title.to_ascii_lowercase().contains("2160p")
            || self.title.to_ascii_lowercase().contains("4k")
    }

    pub(crate) fn is_1080p(&self) -> bool {
        !self.is_4k()
            && (self.resolution.eq_ignore_ascii_case("1080p")
                || self.title.to_ascii_lowercase().contains("1080p"))
    }

    pub(crate) fn has_hdr(&self) -> bool {
        !self.short_hdr().is_empty()
    }

    pub(crate) fn quality_badge(&self) -> Option<&'static str> {
        if self.is_4k() {
            Some("4K")
        } else if self.is_1080p() {
            Some("1080p")
        } else if self.resolution.eq_ignore_ascii_case("720p") {
            Some("720p")
        } else {
            None
        }
    }

    pub(crate) fn source_badge(&self) -> Option<&'static str> {
        self.short_source()
    }

    pub(crate) fn hdr_badge(&self) -> String {
        let hdr = self.short_hdr();
        if hdr.is_empty() {
            "SDR".to_owned()
        } else {
            hdr
        }
    }

    pub(crate) fn size_label(&self) -> String {
        self.fmt_size_short().unwrap_or_default()
    }

    /// Upload date formatted as `DD.MM.YYYY` from Unix timestamp seconds (`publish_date`).
    pub(crate) fn publish_date_label(&self) -> Option<String> {
        if self.publish_date <= 0 {
            return None;
        }
        let (y, m, d) = unix_days_to_ymd(self.publish_date.div_euclid(86_400));
        if !(1990..=2100).contains(&y) {
            return None;
        }
        Some(format!("{d:02}.{m:02}.{y:04}"))
    }

    /// Compact season / episode coverage label for series releases (e.g. `Сезон 3 · 1–8 из 10`,
    /// `Сезон 3 · 5 серия`, `Сезон 3`, `Сезоны 1–4`). Returns `None` for movies.
    pub(crate) fn series_scope_label(&self) -> Option<String> {
        if self.eps.is_empty() {
            return None;
        }
        let mut by_season: std::collections::BTreeMap<i32, Vec<i32>> =
            std::collections::BTreeMap::new();
        for &(s, e) in &self.eps {
            let entry = by_season.entry(s).or_default();
            if e > 0 && !entry.contains(&e) {
                entry.push(e);
            }
        }
        if by_season.is_empty() {
            return None;
        }
        if by_season.len() == 1 {
            let (&season, eps_raw) = by_season.iter().next()?;
            let mut eps = eps_raw.clone();
            eps.sort_unstable();
            if eps.is_empty() {
                return Some(format!("Сезон {season}"));
            }
            if eps.len() == 1 {
                return Some(format!("Сезон {season} \u{b7} {} серия", eps[0]));
            }
            let ranges = format_int_ranges(&eps);
            if let Some(total) = total_episodes_in_title(&self.title) {
                if total >= *eps.last().unwrap_or(&0) {
                    return Some(format!("Сезон {season} \u{b7} {ranges} из {total}"));
                }
            }
            return Some(format!("Сезон {season} \u{b7} {ranges} серии"));
        }

        // Multiple seasons in one pack
        let all_full = by_season.values().all(Vec::is_empty);
        if all_full {
            let seasons: Vec<i32> = by_season.keys().copied().collect();
            return Some(format!("Сезоны {}", format_int_ranges(&seasons)));
        }
        let parts: Vec<String> = by_season
            .into_iter()
            .map(|(s, mut eps)| {
                eps.sort_unstable();
                if eps.is_empty() {
                    format!("S{s:02}")
                } else {
                    format!("S{s:02} ({})", format_int_ranges(&eps))
                }
            })
            .collect();
        Some(parts.join(", "))
    }

    /// Clean voiceover / audio description for a release row — strips technical video/source/HDR/resolution
    /// tokens (which already live in the right-hand badges `[WEB-DL] [4K] [DV]` / `[SDR]`).
    pub(crate) fn voices_line(&self) -> String {
        if let Some(ref msg) = self.no_ru_audio {
            return msg.clone();
        }
        if !self.voices_by_type.is_empty() {
            let formatted = format_voices_by_type(&self.voices_by_type);
            if !formatted.is_empty() {
                return formatted;
            }
        }
        if !self.ru_groups.is_empty() {
            return self.ru_groups.join(", ");
        }
        let dub_tag = rutor_dub_tag(&self.title);
        if let Some(idx) = self.title.find('|') {
            let mut tokens: Vec<String> = Vec::new();
            for seg in self.title[idx + 1..].split('|') {
                let s = seg.trim();
                if s.is_empty() || is_video_tech_segment(s) {
                    continue;
                }
                let expanded = expand_audio_segment(s);
                if expanded.is_empty() {
                    continue;
                }
                if !tokens.iter().any(|t| t.eq_ignore_ascii_case(&expanded)) {
                    tokens.push(expanded);
                }
            }
            if !tokens.is_empty() {
                return tokens.join(" \u{b7} ");
            }
        }
        if let Some(tag) = dub_tag {
            return tag.to_owned();
        }
        "Оригинал / без описания озвучки".to_owned()
    }

    /// Honest playback mode label for LG webOS online streaming (no internal DV conversion clutter):
    /// `Direct` for all native-decodable streams (including UHD BDRemux DV), or `Нужен транскод`
    /// only when the container/audio cannot direct-play on LG TV (AVI / DTS-only).
    pub(crate) fn playback_mode_label(&self) -> &'static str {
        if self.has_blocking_tv_warn() {
            "Нужен транскод"
        } else {
            "Direct"
        }
    }

    /// Compact primary row title readable from 3 m on a TV without getting clipped by a repeated movie name.
    #[cfg(test)]
    pub(crate) fn row_title(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.has_blocking_tv_warn() {
            parts.push("[TV!]".into());
        }
        if !self.resolution.is_empty() && self.resolution != "unknown" {
            parts.push(self.resolution.to_ascii_lowercase());
        }
        if let Some(src) = self.short_source() {
            parts.push(src.into());
        }
        let hdr = self.short_hdr();
        if !hdr.is_empty() {
            parts.push(hdr);
        }
        if let Some(sz) = self.fmt_size_short() {
            parts.push(sz);
        }
        parts.push(format!("S:{}", self.seeders));
        if parts.len() <= 1 {
            return self.title.clone();
        }
        parts.join(" · ")
    }
}

/// Howard Hinnant's civil-from-days algorithm: Unix days (1970-01-01 = 0) -> `(year, month, day)`.
fn unix_days_to_ymd(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    (y, m as u32, d as u32)
}

/// Format sorted unique integers as compact ranges (`[1,2,3,5]` -> `"1–3, 5"`).
fn format_int_ranges(nums: &[i32]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < nums.len() {
        let start = nums[i];
        let mut end = start;
        while i + 1 < nums.len() && nums[i + 1] == end + 1 {
            i += 1;
            end = nums[i];
        }
        if start == end {
            parts.push(start.to_string());
        } else {
            parts.push(format!("{start}\u{2013}{end}"));
        }
        i += 1;
    }
    parts.join(", ")
}

/// Extract total episode count from common RU tracker markers like `из 10` / `of 10`.
fn total_episodes_in_title(title: &str) -> Option<i32> {
    let lower = title.to_lowercase();
    for needle in [" из ", " of "] {
        if let Some(pos) = lower.find(needle) {
            let rest = &lower[pos + needle.len()..];
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(n) = digits.parse::<i32>() {
                if (2..=200).contains(&n) {
                    return Some(n);
                }
            }
        }
    }
    None
}

/// Format type-grouped studios from `/api/search/voices` into a readable TV line:
/// `Дубляж: Bravo Records, Red Head Sound · MVO: LostFilm, TVShows · Автор.: Юрий Сербин`.
fn format_voices_by_type(groups: &[(String, Vec<String>)]) -> String {
    let mut dub: Vec<String> = Vec::new();
    let mut mvo: Vec<String> = Vec::new();
    let mut dvo: Vec<String> = Vec::new();
    let mut avo: Vec<String> = Vec::new();
    let mut other: Vec<String> = Vec::new();

    let push_uniq = |dst: &mut Vec<String>, names: &[String]| {
        for n in names {
            let t = n.trim();
            if !t.is_empty() && !dst.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                dst.push(t.to_owned());
            }
        }
    };

    for (kind, names) in groups {
        match kind.to_ascii_uppercase().as_str() {
            "DUB" => push_uniq(&mut dub, names),
            "MVO" => push_uniq(&mut mvo, names),
            "DVO" => push_uniq(&mut dvo, names),
            "AVO" | "VO" => push_uniq(&mut avo, names),
            _ => push_uniq(&mut other, names),
        }
    }

    // Keep each studio under its highest-priority type (DUB > MVO > DVO > Автор.)
    // so summary lines without a repeated type tag never duplicate DUB studios into MVO.
    let contains_ci = |list: &[String], name: &str| list.iter().any(|x| x.eq_ignore_ascii_case(name));
    mvo.retain(|n| !contains_ci(&dub, n));
    dvo.retain(|n| !contains_ci(&dub, n) && !contains_ci(&mvo, n));
    avo.retain(|n| !contains_ci(&dub, n) && !contains_ci(&mvo, n) && !contains_ci(&dvo, n));
    other.retain(|n| {
        !contains_ci(&dub, n)
            && !contains_ci(&mvo, n)
            && !contains_ci(&dvo, n)
            && !contains_ci(&avo, n)
    });

    let mut parts: Vec<String> = Vec::new();
    if !dub.is_empty() {
        parts.push(format!("Дубляж: {}", dub.join(", ")));
    }
    if !mvo.is_empty() {
        parts.push(format!("MVO: {}", mvo.join(", ")));
    }
    if !dvo.is_empty() {
        parts.push(format!("DVO: {}", dvo.join(", ")));
    }
    if !avo.is_empty() {
        parts.push(format!("Автор.: {}", avo.join(", ")));
    }
    if !other.is_empty() {
        parts.push(other.join(", "));
    }
    parts.join(" \u{b7} ")
}

/// Recognize standard RuTor single-letter audio type markers (`| D`, `| P`, `| M`, `| L`, `| A`).
fn rutor_dub_tag(title: &str) -> Option<&'static str> {
    for seg in title.split('|').skip(1) {
        for part in seg.split(',') {
            match part.trim().to_ascii_uppercase().as_str() {
                "D" | "DUB" => return Some("Дубляж"),
                "P" | "MVO" => return Some("Проф. озвучка"),
                "M" => return Some("Многоголосая"),
                "L" | "AVO" => return Some("Любительская"),
                "A" => return Some("Авторская"),
                _ => {}
            }
        }
    }
    None
}

/// True when a pipe-separated release segment describes only video resolution / HDR / source / codec
/// (which are already rendered as clean badges on the right).
fn is_video_tech_segment(seg: &str) -> bool {
    let lc = seg.trim().to_ascii_lowercase();
    if lc.is_empty() {
        return true;
    }
    let exact = [
        "4k", "uhd", "2160p", "1080p", "720p", "hdr", "hdr10", "hdr10+", "hdr10plus",
        "dolby vision", "dv", "hlg", "sdr", "dv/hdr", "dv/hdr10", "dv/hdr10+",
        "dolby vision profile 5", "dolby vision profile 7", "dolby vision profile 8",
        "dolby vision profile 8.1", "profile 5", "profile 7", "profile 8", "profile 8.1",
        "p5", "p7", "p8", "p8.1", "hybrid", "hevc", "h265", "h.265", "x265", "h264", "h.264",
        "x264", "avc", "av1", "10-bit", "10bit", "8-bit", "60fps", "60 fps", "open matte",
        "imax", "imax enhanced", "remux", "bdremux", "uhd bdremux", "web-dl", "webdl",
        "web-dlrip", "webrip", "web-rip", "bdrip", "blu-ray", "bluray", "hdtv", "dvdrip",
        "itunes", "netflix", "amazon", "amzn", "dsnp", "disney+", "apple tv+", "atvp", "nf",
        "hmax", "max", "ma", "vudu", "hulu", "ddp", "dd+", "dd5.1", "ddp5.1", "atmos",
        "dolby atmos", "truehd", "dts", "dts-hd", "dts-hd ma", "ac3", "eac3", "aac", "flac",
        "mkv", "mp4", "ts", "m2ts",
    ];
    if exact.contains(&lc.as_str()) {
        return true;
    }
    if lc.starts_with("dolby vision") || lc.starts_with("hdr10") || lc.starts_with("profile ") {
        return true;
    }
    let words: Vec<&str> = lc
        .split(|c: char| c.is_whitespace() || matches!(c, '/' | ',' | '+' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .collect();
    !words.is_empty()
        && words.iter().all(|w| {
            exact.contains(w)
                || w.ends_with("fps")
                || w.ends_with("bit")
                || matches!(*w, "dolby" | "vision" | "profile" | "enhanced" | "matte" | "open" | "uhd" | "sdr" | "hdr" | "dv" | "4k" | "5" | "7" | "8" | "8.1" | "10" | "2160p" | "1080p" | "720p" | "5.1" | "7.1" | "2.0")
        })
}

/// Expand RuTor audio flag lists (`"D, P, A"` -> `"Дубляж, Проф., Автор."`) while keeping studio names intact.
fn expand_audio_segment(seg: &str) -> String {
    let trimmed = seg.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.to_ascii_uppercase().as_str() {
        "D" | "DUB" => return "Дубляж".to_owned(),
        "P" | "MVO" => return "Проф. озвучка".to_owned(),
        "M" => return "Многоголосая".to_owned(),
        "L" | "AVO" => return "Любительская".to_owned(),
        "A" => return "Авторская".to_owned(),
        "SUB" | "SUBS" => return "Субтитры".to_owned(),
        "UKR" | "UA" => return "Укр.".to_owned(),
        "ENG" | "ORIGINAL" | "ORIG" => return "Оригинал".to_owned(),
        _ => {}
    }
    if trimmed.contains(',') {
        let mut out: Vec<String> = Vec::new();
        for piece in trimmed.split(',') {
            let p = piece.trim();
            if p.is_empty() || is_video_tech_segment(p) {
                continue;
            }
            let mapped = match p.to_ascii_uppercase().as_str() {
                "D" | "DUB" => "Дубляж",
                "P" | "MVO" => "Проф.",
                "M" => "Многоголосая",
                "L" | "AVO" => "Любит.",
                "A" => "Автор.",
                "SUB" | "SUBS" => "Субтитры",
                "UKR" | "UA" => "Укр.",
                "ENG" | "ORIGINAL" | "ORIG" => "Оригинал",
                _ => p,
            };
            if !out.iter().any(|x| x.eq_ignore_ascii_case(mapped)) {
                out.push(mapped.to_owned());
            }
        }
        return out.join(", ");
    }
    trimmed.to_owned()
}

/// Detect explicit Dolby Vision Profile 5 markers (`P5`, `Profile 5`, `Profile5`, `DV5`) in a release title.
fn is_dv_profile_5(title: &str) -> bool {
    let lc = title.to_ascii_lowercase();
    let bytes = lc.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric();
    for pat in ["profile 5", "profile5", "profile.5", "dv5", "p5"] {
        let mut start = 0;
        while let Some(pos) = lc[start..].find(pat) {
            let abs = start + pos;
            let end = abs + pat.len();
            let left_ok = abs == 0 || !is_word(bytes[abs - 1]);
            let right_ok = end == bytes.len() || !is_word(bytes[end]);
            if left_ok && right_ok {
                return true;
            }
            start = abs + 1;
        }
    }
    false
}

#[derive(Clone, Debug)]
pub(crate) struct StreamFile {
    pub id: i32,
    pub name: String,
    pub size: u64,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub stream_url: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedStream {
    pub hash: String,
    pub recommended_file_id: Option<i32>,
    pub files: Vec<StreamFile>,
}

/// Persisted online playback progress (synced with `videolibarr` `/api/stream/progress` + local JSON cache).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct OnlineProgressEntry {
    pub key: String,
    pub kind: OnlineKind,
    pub tmdb_id: i64,
    pub title: String,
    #[serde(default)]
    pub title_ru: String,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub poster: String,
    #[serde(default)]
    pub backdrop: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub season: Option<i32>,
    #[serde(default)]
    pub episode: Option<i32>,
    #[serde(default)]
    pub episode_title: String,
    #[serde(default)]
    pub still: String,
    #[serde(default)]
    pub position_ms: i64,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub watched: bool,
    #[serde(default)]
    pub torrent_hash: String,
    #[serde(default)]
    pub file_id: Option<i32>,
    #[serde(default)]
    pub stream_url: String,
    #[serde(default)]
    pub release_title: String,
    #[serde(default)]
    pub release_json: String,
    #[serde(default)]
    pub updated_at: i64,
}

impl OnlineProgressEntry {
    pub(crate) fn display_title(&self) -> &str {
        if !self.title_ru.is_empty() {
            &self.title_ru
        } else {
            &self.title
        }
    }

    pub(crate) fn is_in_progress(&self) -> bool {
        !self.watched
            && self.position_ms >= 15_000
            && (self.duration_ms <= 0 || self.position_ms < (self.duration_ms * 9) / 10)
    }

    /// Convert a cached progress entry with a known TorrServer `stream_url` into ready-to-play
    /// direct stream inputs `(title, ctx, stream_url, PlaybackDecl, OnlinePlayMeta)`.
    pub(crate) fn into_direct_play(
        self,
        resume_ms: i64,
    ) -> (String, String, String, PlaybackDecl, OnlinePlayMeta) {
        let decl = serde_json::from_str::<Value>(&self.release_json)
            .ok()
            .and_then(|v| OnlineRelease::from_json(&v))
            .map(|r| r.playback_decl())
            .unwrap_or(PlaybackDecl {
                vcodec: "hevc".into(),
                acodec: "aac".into(),
                is_4k: false,
                dovi_profile: 0,
                atmos: false,
            });
        let title = self.display_title().to_owned();
        let ctx = match (self.season, self.episode) {
            (Some(s), Some(e)) if !self.episode_title.is_empty() => {
                format!("S{s:02}E{e:02} \u{b7} {}", self.episode_title)
            }
            (Some(s), Some(e)) => format!("S{s:02}E{e:02}"),
            _ => self.release_title.clone(),
        };
        let url = self.stream_url.clone();
        let meta = OnlinePlayMeta {
            key: self.key,
            kind: self.kind,
            tmdb_id: self.tmdb_id,
            title: self.title,
            title_ru: self.title_ru,
            year: self.year,
            poster: self.poster,
            backdrop: self.backdrop,
            overview: self.overview,
            season: self.season,
            episode: self.episode,
            episode_title: self.episode_title,
            still: self.still,
            resume_ms,
            torrent_hash: self.torrent_hash,
            file_id: self.file_id,
            stream_url: self.stream_url,
            release_title: self.release_title,
            release_json: self.release_json,
        };
        (title, ctx, url, decl, meta)
    }

    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        let key = v.get("key")?.as_str()?.trim().to_owned();
        if key.is_empty() {
            return None;
        }
        let kind = OnlineKind::from_str(v.get("kind").and_then(Value::as_str).unwrap_or("movie"));
        let tmdb_id = v.get("tmdb_id")?.as_i64()?;
        let title = v.get("title").and_then(Value::as_str).unwrap_or("").trim().to_owned();
        if title.is_empty() {
            return None;
        }
        Some(Self {
            key,
            kind,
            tmdb_id,
            title,
            title_ru: v.get("title_ru").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            year: v.get("year").and_then(Value::as_i64).map(|n| n as i32),
            poster: normalize_img_path(v.get("poster").and_then(Value::as_str)),
            backdrop: normalize_img_path(v.get("backdrop").and_then(Value::as_str)),
            overview: v.get("overview").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            season: v.get("season").and_then(Value::as_i64).map(|n| n as i32),
            episode: v.get("episode").and_then(Value::as_i64).map(|n| n as i32),
            episode_title: v.get("episode_title").and_then(Value::as_str).unwrap_or("").trim().to_owned(),
            still: normalize_img_path(v.get("still").and_then(Value::as_str)),
            position_ms: v.get("position_ms").and_then(Value::as_i64).unwrap_or(0).max(0),
            duration_ms: v.get("duration_ms").and_then(Value::as_i64).unwrap_or(0).max(0),
            watched: v.get("watched").and_then(Value::as_bool).unwrap_or(false),
            torrent_hash: v.get("torrent_hash").and_then(Value::as_str).unwrap_or("").to_owned(),
            file_id: v.get("file_id").and_then(Value::as_i64).map(|n| n as i32),
            stream_url: v.get("stream_url").and_then(Value::as_str).unwrap_or("").to_owned(),
            release_title: v.get("release_title").and_then(Value::as_str).unwrap_or("").to_owned(),
            release_json: v.get("release_json").and_then(Value::as_str).unwrap_or("").to_owned(),
            updated_at: v.get("updated_at").and_then(Value::as_i64).unwrap_or(0),
        })
    }
}

/// Playback metadata attached to an active direct/TorrServer stream so the player can
/// resume at `resume_ms` and persist Continue Watching progress on pause/stop/tick.
#[derive(Clone, Debug, Default)]
pub(crate) struct OnlinePlayMeta {
    pub key: String,
    pub kind: OnlineKind,
    pub tmdb_id: i64,
    pub title: String,
    pub title_ru: String,
    pub year: Option<i32>,
    pub poster: String,
    pub backdrop: String,
    pub overview: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub episode_title: String,
    pub still: String,
    pub resume_ms: i64,
    pub torrent_hash: String,
    pub file_id: Option<i32>,
    pub stream_url: String,
    pub release_title: String,
    pub release_json: String,
}

#[derive(Clone, Debug)]
pub(crate) struct StreamStatus {
    pub configured: bool,
    pub public_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rel(title: &str, codec: &str, hdr: &[&str], warnings: &[&str]) -> OnlineRelease {
        OnlineRelease::from_json(&json!({
            "title": title,
            "indexer": "RuTor",
            "seeders": 42,
            "size": 25_000_000_000u64,
            "score": 600,
            "resolution": "2160p",
            "source": "remux",
            "codec": codec,
            "audioCodec": "eac3",
            "hdr": hdr,
            "tvCompat": {
                "level": if warnings.is_empty() { "ok" } else { "warn" },
                "warnings": warnings,
            }
        }))
        .expect("valid release")
    }

    #[test]
    fn playback_decl_maps_dv_profiles_for_native_tv_decoding() {
        // Profile 7 BDRemux declares profile 8 so Starfish enables DV and ff::demux auto-converts P7 -> P8.1.
        let p7 = rel("Movie (2026) UHD BDRemux 2160p Dolby Vision Profile 7", "hevc", &["dolby-vision", "hdr10"], &["dv_mkv_p7"]);
        assert_eq!(p7.playback_decl().dovi_profile, 8);
        assert!(!p7.row_title().starts_with("[TV!]"));

        // Profile 8 WEB-DL declares profile 8.
        let p8 = rel("Movie (2026) WEB-DL 2160p DV P8 HDR10+", "hevc", &["dolby-vision", "hdr10+", "hdr10"], &[]);
        assert_eq!(p8.playback_decl().dovi_profile, 8);
        assert!(p8.row_title().contains("DV/HDR10+"));
        assert!(!p8.row_title().contains("HDR10+/HDR10"));

        // Profile 5 WEB-DL (no HDR10 base) declares profile 5.
        let p5 = rel("Movie (2026) WEB-DL 2160p Dolby Vision Profile 5", "hevc", &["dolby-vision"], &[]);
        assert_eq!(p5.playback_decl().dovi_profile, 5);

        // AV1 DV declares profile 10.
        let p10 = rel("Movie (2026) WEB-DL 2160p AV1 DV", "av1", &["dolby-vision"], &[]);
        assert_eq!(p10.playback_decl().dovi_profile, 10);

        // Non-DV HDR10 declares profile 0.
        let hdr = rel("Movie (2026) WEB-DL 2160p HDR10", "hevc", &["hdr10"], &["dts"]);
        assert_eq!(hdr.playback_decl().dovi_profile, 0);
        assert!(hdr.row_title().starts_with("[TV!]"));
        assert_eq!(hdr.playback_mode_label(), "Нужен транскод");

        // RuTor pipe marker `| D, P, A` expands cleanly, strips video tech, and non-HDR gets SDR badge.
        let dub = rel("Фильм (2026) WEB-DL 1080p | 4K | HDR | Dolby Vision | D, P, A", "h264", &[], &[]);
        assert_eq!(dub.voices_line(), "Дубляж, Проф., Автор.");
        assert_eq!(dub.hdr_badge(), "SDR");
        assert_eq!(dub.playback_mode_label(), "Direct");
        assert_eq!(p7.playback_mode_label(), "Direct");
        assert_eq!(dub.indexer, "RuTor");

        // Type-grouped voices clearly separate Дубляж / MVO / Автор.
        let mut grouped = rel("Дюна 2 (2024) UHD BDRemux 2160p", "hevc", &["dolby-vision"], &[]);
        grouped.voices_by_type = vec![
            ("DUB".into(), vec!["Bravo Records".into(), "Red Head Sound".into()]),
            ("MVO".into(), vec!["LostFilm".into(), "TVShows".into()]),
            ("VO".into(), vec!["Юрий Сербин".into()]),
            ("AVO".into(), vec!["Яроцкий".into()]),
        ];
        assert_eq!(
            grouped.voices_line(),
            "Дубляж: Bravo Records, Red Head Sound \u{b7} MVO: LostFilm, TVShows \u{b7} Автор.: Юрий Сербин, Яроцкий"
        );

        // Verified non-Russian release shows clear notice instead of misleading fallback tags.
        grouped.no_ru_audio = Some("Без русской озвучки".into());
        assert_eq!(grouped.voices_line(), "Без русской озвучки");

        // Publish date formatting (1715806800 = 2024-05-15 UTC).
        grouped.publish_date = 1_715_806_800;
        assert_eq!(grouped.publish_date_label().as_deref(), Some("15.05.2024"));

        // Series season/episode labels.
        let mut s_full = rel("Извне / From [S03] (2024) WEB-DL 1080p", "h264", &[], &[]);
        s_full.eps = vec![(3, 0)];
        assert_eq!(s_full.series_scope_label().as_deref(), Some("Сезон 3"));

        let mut s_multi = rel("Извне / From [S01-S04] (2022-2026) WEB-DL 1080p", "h264", &[], &[]);
        s_multi.eps = vec![(1, 0), (2, 0), (3, 0), (4, 0)];
        assert_eq!(s_multi.series_scope_label().as_deref(), Some("Сезоны 1\u{2013}4"));

        let mut s_part = rel("Извне / From [04x01-08 из 10] (2026) WEB-DL 1080p", "h264", &[], &[]);
        s_part.eps = (1..=8).map(|e| (4, e)).collect();
        assert_eq!(
            s_part.series_scope_label().as_deref(),
            Some("Сезон 4 \u{b7} 1\u{2013}8 из 10")
        );

        let mut s_one = rel("Извне / From S03E05 (2024) WEB-DL 1080p", "h264", &[], &[]);
        s_one.eps = vec![(3, 5)];
        assert_eq!(
            s_one.series_scope_label().as_deref(),
            Some("Сезон 3 \u{b7} 5 серия")
        );
    }
}
