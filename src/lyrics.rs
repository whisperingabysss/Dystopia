use lofty::prelude::{ItemKey, TaggedFileExt};
use serde::Deserialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub time_secs: f32,
    pub text: String,
    pub is_instrumental: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
    pub has_timestamps: bool,
}

impl SyncedLyrics {
    pub fn load_local(audio_path: &Path, cache_dir: Option<&Path>) -> Self {
        let lrc_path = audio_path.with_extension("lrc");
        if let Ok(content) = std::fs::read_to_string(&lrc_path) {
            let parsed = Self::parse(&content);
            if !parsed.lines.is_empty() {
                return parsed;
            }
        }

        // Fallback 1: read embedded LYRICS / USLT tag inside the audio file itself
        // (works on Android with READ_MEDIA_AUDIO alone, no All-Files permission needed!)
        if let Ok(tagged) = lofty::read_from_path(audio_path) {
            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                if let Some(raw) = tag.get_string(&ItemKey::Lyrics) {
                    let parsed = Self::parse(raw);
                    if !parsed.lines.is_empty() {
                        return parsed;
                    }
                }
            }
        }

        // Fallback 2: previously fetched online lyrics cached locally
        if let Some(dir) = cache_dir {
            let cached = cache_path_for(dir, audio_path);
            if let Ok(content) = std::fs::read_to_string(&cached) {
                let parsed = Self::parse(&content);
                if !parsed.lines.is_empty() {
                    return parsed;
                }
            }
        }

        Self::default()
    }

    /// Online fallback via LRCLIB (free, no API key). Caches result locally when found.
    pub fn fetch_online(
        audio_path: &Path,
        title: &str,
        artist: &str,
        album: &str,
        duration_secs: f32,
        cache_dir: Option<&Path>,
    ) -> Option<Self> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return None;
        }
        let clean_artist = artist.trim();
        let clean_album = album.trim();

        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(4))
            .timeout_read(Duration::from_secs(6))
            .user_agent("Dystopia/0.2.3 (https://github.com/whisperingabysss/Dystopia)")
            .build();

        // 1. Try exact match via /api/get
        let mut req = agent
            .get("https://lrclib.net/api/get")
            .query("track_name", clean_title);
        if !clean_artist.is_empty() && !clean_artist.eq_ignore_ascii_case("unknown artist") {
            req = req.query("artist_name", clean_artist);
        }
        if !clean_album.is_empty() && !clean_album.eq_ignore_ascii_case("unknown album") {
            req = req.query("album_name", clean_album);
        }
        if duration_secs > 5.0 {
            let dur = format!("{}", duration_secs.round() as u32);
            req = req.query("duration", &dur);
        }

        let mut raw_text: Option<String> = None;
        if let Ok(resp) = req.call() {
            if let Ok(item) = resp.into_json::<LrcLibItem>() {
                raw_text = pick_best_lyrics(&item);
            }
        }

        // 2. Fallback to fuzzy /api/search if exact match missed
        if raw_text.is_none() {
            let mut sreq = agent
                .get("https://lrclib.net/api/search")
                .query("track_name", clean_title);
            if !clean_artist.is_empty() && !clean_artist.eq_ignore_ascii_case("unknown artist") {
                sreq = sreq.query("artist_name", clean_artist);
            }
            if let Ok(resp) = sreq.call() {
                if let Ok(items) = resp.into_json::<Vec<LrcLibItem>>() {
                    // Prefer a synced result whose duration is closest to our track
                    let best = items
                        .into_iter()
                        .filter(|it| pick_best_lyrics(it).is_some())
                        .min_by_key(|it| {
                            let synced_penalty: i64 = if it
                                .synced_lyrics
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty())
                            {
                                0
                            } else {
                                10_000
                            };
                            let dur_diff = it
                                .duration
                                .map(|d| (d as f32 - duration_secs).abs() as i64)
                                .unwrap_or(30);
                            synced_penalty + dur_diff
                        });
                    if let Some(it) = best {
                        raw_text = pick_best_lyrics(&it);
                    }
                }
            }
        }

        let raw = raw_text?;
        let parsed = Self::parse(&raw);
        if parsed.lines.is_empty() {
            return None;
        }

        if let Some(dir) = cache_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(cache_path_for(dir, audio_path), &raw);
        }
        Some(parsed)
    }

    pub fn parse(input: &str) -> Self {
        let mut offset_ms: f32 = 0.0;
        let mut parsed: Vec<LyricLine> = Vec::new();
        let mut plain_lines: Vec<String> = Vec::new();

        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }

            if let Some(rest) = line.strip_prefix("[offset:").and_then(|s| s.strip_suffix(']')) {
                if let Ok(ms) = rest.trim().parse::<f32>() {
                    offset_ms = ms;
                }
                continue;
            }

            let mut rest = line;
            let mut timestamps: Vec<f32> = Vec::new();

            while rest.starts_with('[') {
                if let Some(end) = rest.find(']') {
                    let tag = &rest[1..end];
                    if let Some(secs) = parse_timestamp(tag) {
                        timestamps.push(secs);
                        rest = &rest[end + 1..];
                        continue;
                    }
                    // Metadata tag like [ar:...], [ti:...], [al:...]
                    if tag.contains(':') && timestamps.is_empty() {
                        rest = "";
                        break;
                    }
                }
                break;
            }

            if !timestamps.is_empty() {
                let text = rest.trim().to_string();
                let is_inst = text.is_empty();
                for ts in timestamps {
                    parsed.push(LyricLine {
                        time_secs: (ts + offset_ms / 1000.0).max(0.0),
                        text: text.clone(),
                        is_instrumental: is_inst,
                    });
                }
            } else if !rest.is_empty() {
                plain_lines.push(rest.to_string());
            }
        }

        if !parsed.is_empty() {
            parsed.sort_by(|a, b| a.time_secs.partial_cmp(&b.time_secs).unwrap_or(std::cmp::Ordering::Equal));
            // Collapse consecutive empty instrumental markers
            let mut cleaned: Vec<LyricLine> = Vec::with_capacity(parsed.len());
            for item in parsed {
                if item.is_instrumental {
                    if let Some(last) = cleaned.last() {
                        if last.is_instrumental {
                            continue;
                        }
                    }
                }
                cleaned.push(item);
            }
            return Self {
                lines: cleaned,
                has_timestamps: true,
            };
        }

        if !plain_lines.is_empty() {
            return Self {
                lines: plain_lines
                    .into_iter()
                    .map(|text| LyricLine {
                        time_secs: 0.0,
                        text,
                        is_instrumental: false,
                    })
                    .collect(),
                has_timestamps: false,
            };
        }

        Self::default()
    }

    /// Returns index of the active lyric line for `pos_secs`, plus 0..1 progress through that line.
    pub fn active_index(&self, pos_secs: f32) -> (Option<usize>, f32) {
        if !self.has_timestamps || self.lines.is_empty() {
            return (None, 0.0);
        }
        // Slight lookahead (0.12s) makes Apple Music-style transitions feel snappier
        let t = pos_secs + 0.12;
        if t < self.lines[0].time_secs {
            return (None, 0.0);
        }
        let mut active = 0usize;
        for (i, line) in self.lines.iter().enumerate() {
            if line.time_secs <= t {
                active = i;
            } else {
                break;
            }
        }
        let start = self.lines[active].time_secs;
        let end = self
            .lines
            .get(active + 1)
            .map(|l| l.time_secs)
            .unwrap_or(start + 5.0);
        let span = (end - start).max(0.25);
        let frac = ((t - start) / span).clamp(0.0, 1.0);
        (Some(active), frac)
    }
}

fn parse_timestamp(tag: &str) -> Option<f32> {
    let mut parts = tag.split(':');
    let mins: f32 = parts.next()?.trim().parse().ok()?;
    let secs: f32 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(mins * 60.0 + secs)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibItem {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    duration: Option<f64>,
}

fn pick_best_lyrics(item: &LrcLibItem) -> Option<String> {
    if let Some(s) = item.synced_lyrics.as_deref() {
        if !s.trim().is_empty() {
            return Some(s.to_string());
        }
    }
    if let Some(p) = item.plain_lyrics.as_deref() {
        if !p.trim().is_empty() {
            return Some(p.to_string());
        }
    }
    None
}

fn cache_path_for(cache_dir: &Path, audio_path: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    audio_path.to_string_lossy().hash(&mut hasher);
    cache_dir.join(format!("{:016x}.lrc", hasher.finish()))
}
