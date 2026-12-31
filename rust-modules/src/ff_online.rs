//! Container audio/subtitle track discovery for direct external HTTP streams
//! (Videolibarr / TorrServer). Kept out of `ff.rs` for minimal upstream merge diff.

use super::*;

fn display_lang_name(code: &str) -> String {
    match code {
        "rus" | "ru" => "Russian".into(),
        "eng" | "en" => "English".into(),
        "ukr" | "uk" => "Ukrainian".into(),
        "bel" | "be" => "Belarusian".into(),
        "jpn" | "ja" => "Japanese".into(),
        "kor" | "ko" => "Korean".into(),
        "fre" | "fra" | "fr" => "French".into(),
        "ger" | "deu" | "de" => "German".into(),
        "spa" | "es" => "Spanish".into(),
        "ita" | "it" => "Italian".into(),
        "chi" | "zho" | "zh" => "Chinese".into(),
        "por" | "pt" => "Portuguese".into(),
        "pol" | "pl" => "Polish".into(),
        "tur" | "tr" => "Turkish".into(),
        "ces" | "cze" | "cs" => "Czech".into(),
        "" | "und" => "Unknown".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn normalize_ff_codec(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "dts" => "dca".into(),
        "subrip" => "srt".into(),
        "hdmv_pgs_subtitle" => "pgs".into(),
        "dvd_subtitle" => "vobsub".into(),
        "webvtt" => "vtt".into(),
        "ssa" => "ass".into(),
        other => other.to_owned(),
    }
}

/// Build `metadata::Stream` lists for every audio and subtitle stream in an opened container
/// and publish them to the player so direct external playback (TorrServer/Online) has a
/// native Audio/Subtitles track picker.
pub(super) unsafe fn publish_container_tracks(fmt: *mut AVFormatContext, active_ai: c_int) {
    let mut audio = Vec::new();
    let mut subs = Vec::new();
    let mut active_audio_ordinal = None;
    let streams = (*fmt).streams;
    for i in 0..(*fmt).nb_streams {
        let st = *streams.add(i as usize);
        let cp = stream_codecpar(st);
        let codec_type = (*cp).codec_type;
        if codec_type != AVMEDIA_TYPE_AUDIO && codec_type != AVMEDIA_TYPE_SUBTITLE {
            continue;
        }
        let idx = stream_index(st) as i64;
        let title = stream_name(st);
        let lang_code = stream_tag(st, c"language")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let lang = display_lang_name(&lang_code);
        let cname_ptr = avcodec_get_name((*cp).codec_id);
        let raw_codec = if cname_ptr.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(cname_ptr)
                .to_string_lossy()
                .into_owned()
        };
        let codec = normalize_ff_codec(&raw_codec);
        let title_lc = title.to_ascii_lowercase();
        let forced = title_lc.contains("forced") || title_lc.contains("форс");
        let sdh = title_lc.contains("sdh");

        if codec_type == AVMEDIA_TYPE_AUDIO {
            let ordinal = audio.len();
            let selected = (i as c_int) == active_ai;
            if selected {
                active_audio_ordinal = Some(ordinal);
            }
            let channels = i64::from((*cp).ch_layout.nb_channels).max(0);
            let layout = match channels {
                1 => "mono",
                2 => "stereo",
                6 => "5.1",
                8 => "7.1",
                _ => "",
            }
            .to_owned();
            let bitrate = ((*cp).bit_rate / 1000).max(0);
            audio.push(crate::metadata::Stream {
                id: (ordinal as i64) + 1,
                index: idx,
                lang,
                lang_code,
                language_tag: String::new(),
                codec,
                channels,
                layout,
                bitrate,
                profile: String::new(),
                bit_depth: 0,
                chroma: String::new(),
                title,
                sdh,
                ad: false,
                forced,
                default: ordinal == 0,
                external: false,
                key: String::new(),
                selected,
                can_normalize_loudness: false,
            });
        } else {
            let ordinal = subs.len();
            subs.push(crate::metadata::Stream {
                id: 1000 + (ordinal as i64) + 1,
                index: idx,
                lang,
                lang_code,
                language_tag: String::new(),
                codec,
                channels: 0,
                layout: String::new(),
                bitrate: 0,
                profile: String::new(),
                bit_depth: 0,
                chroma: String::new(),
                title,
                sdh,
                ad: false,
                forced,
                default: false,
                external: false,
                key: String::new(),
                selected: false,
                can_normalize_loudness: false,
            });
        }
    }
    if !audio.is_empty() || !subs.is_empty() {
        crate::player::publish_discovered_tracks(crate::player::DiscoveredTracks {
            audio,
            subs,
            active_audio_ordinal,
        });
    }
}
