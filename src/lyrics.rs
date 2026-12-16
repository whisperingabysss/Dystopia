use lofty::prelude::{ItemKey, TaggedFileExt};
use std::path::Path;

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
    pub fn load_for_audio(audio_path: &Path) -> Self {
        let lrc_path = audio_path.with_extension("lrc");
        if let Ok(content) = std::fs::read_to_string(&lrc_path) {
            let parsed = Self::parse(&content);
            if !parsed.lines.is_empty() {
                return parsed;
            }
        }

        // Fallback: read embedded LYRICS / USLT tag inside the audio file itself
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

        Self::default()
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
