use egui::Color32;
use image::GenericImageView;
use lofty::file::AudioFile;
use lofty::prelude::{Accessor, ItemKey, TaggedFileExt};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub path: PathBuf,
    pub playlist: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f32,
    pub codec: String,
    pub bit_depth: Option<u8>,
    pub sample_rate: Option<u32>,
    pub audio_bitrate: Option<u32>,
    pub has_lyrics: bool,
    #[serde(default)]
    pub file_size: u64,
    #[serde(default)]
    pub modified_secs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryCache {
    pub tracks: Vec<Track>,
    pub playlists: Vec<String>,
}

impl LibraryCache {
    pub fn load(cache_file: &Path) -> Self {
        std::fs::read_to_string(cache_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<LibraryCache>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, cache_file: &Path) {
        if let Some(parent) = cache_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = std::fs::write(cache_file, json);
        }
    }
}

impl Track {
    pub fn quality_badge(&self) -> String {
        let sr_str = self.sample_rate.map(|sr| {
            let khz = sr as f32 / 1000.0;
            if (khz - khz.round()).abs() < 0.05 {
                format!("{:.0} kHz", khz)
            } else {
                format!("{:.1} kHz", khz)
            }
        });

        match (self.bit_depth, sr_str, self.audio_bitrate) {
            (Some(bits), Some(sr), Some(kbps)) if kbps > 0 => {
                format!("{} · {}-bit / {} · {} kbps", self.codec, bits, sr, kbps)
            }
            (Some(bits), Some(sr), _) => format!("{} · {}-bit / {}", self.codec, bits, sr),
            (None, Some(sr), Some(kbps)) if kbps > 0 => {
                format!("{} · {} kbps · {}", self.codec, kbps, sr)
            }
            (None, None, Some(kbps)) if kbps > 0 => format!("{} · {} kbps", self.codec, kbps),
            (None, Some(sr), _) => format!("{} · {}", self.codec, sr),
            _ => self.codec.clone(),
        }
    }
}

pub struct CoverArtData {
    pub cover_rgba: (usize, usize, Vec<u8>),
    pub backdrop_rgba: (usize, usize, Vec<u8>),
    pub dominant_color: Color32,
    pub raw_bytes: Vec<u8>,
}

pub fn default_music_folders() -> Vec<PathBuf> {
    #[cfg(target_os = "android")]
    {
        let mut out = Vec::new();
        for p in ["/storage/emulated/0/Music", "/storage/emulated/0/Download"] {
            let pb = PathBuf::from(p);
            if pb.exists() {
                out.push(pb);
            }
        }
        if out.is_empty() {
            out.push(PathBuf::from("/storage/emulated/0/Music"));
        }
        return out;
    }

    #[cfg(not(target_os = "android"))]
    {
        if let Some(arg) = std::env::args().nth(1) {
            let p = PathBuf::from(arg);
            if p.exists() {
                return vec![p];
            }
        }
        #[cfg(target_os = "linux")]
        {
            let storage = PathBuf::from("/run/media/life/Storage/Music");
            if storage.exists() {
                return vec![storage];
            }
        }
        if let Some(audio) = dirs::audio_dir() {
            return vec![audio];
        }
        if let Some(home) = dirs::home_dir() {
            return vec![home.join("Music")];
        }
        vec![PathBuf::from(".")]
    }
}

pub fn scan_libraries_cached(roots: &[PathBuf], cache_file: &Path) -> (Vec<Track>, Vec<String>) {
    let prev = LibraryCache::load(cache_file);
    let mut cached_by_path: HashMap<PathBuf, Track> = prev
        .tracks
        .into_iter()
        .map(|t| (t.path.clone(), t))
        .collect();

    let mut tracks = Vec::new();
    let mut playlists = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();
    let mut dirty = false;

    for root in roots {
        if !root.exists() {
            continue;
        }
        let root_fallback = root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Library")
            .to_string();

        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();

            if !matches!(ext.as_str(), "flac" | "mp3" | "ogg" | "m4a" | "aac" | "wav") {
                continue;
            }

            let (file_size, modified_secs) = match entry.metadata() {
                Ok(meta) => {
                    if meta.len() < 4096 {
                        continue;
                    }
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (meta.len(), mtime)
                }
                Err(_) => continue,
            };

            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !seen_paths.insert(canonical.clone()) {
                continue;
            }

            let playlist = path
                .strip_prefix(root)
                .ok()
                .and_then(|rel| rel.parent())
                .and_then(|p| p.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| root_fallback.clone());

            playlists.insert(playlist.clone());

            let track = if let Some(cached) = cached_by_path.remove(&canonical) {
                if cached.file_size == file_size
                    && cached.modified_secs == modified_secs
                    && cached.playlist == playlist
                {
                    cached
                } else {
                    dirty = true;
                    read_track_metadata(&canonical, playlist, &ext, file_size, modified_secs)
                }
            } else {
                dirty = true;
                read_track_metadata(&canonical, playlist, &ext, file_size, modified_secs)
            };
            tracks.push(track);
        }
    }

    if !cached_by_path.is_empty() {
        dirty = true;
    }

    tracks.sort_by(|a, b| {
        a.artist
            .to_lowercase()
            .cmp(&b.artist.to_lowercase())
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });

    let playlist_vec: Vec<String> = playlists.into_iter().collect();
    if dirty || playlist_vec != prev.playlists {
        LibraryCache {
            tracks: tracks.clone(),
            playlists: playlist_vec.clone(),
        }
        .save(cache_file);
    }

    (tracks, playlist_vec)
}

fn read_track_metadata(
    path: &Path,
    playlist: String,
    ext: &str,
    file_size: u64,
    modified_secs: u64,
) -> Track {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track");

    let (fallback_artist, fallback_title) = match stem.split_once(" - ") {
        Some((a, t)) => (a.trim().to_string(), t.trim().to_string()),
        None => ("Unknown Artist".to_string(), stem.to_string()),
    };

    let mut has_lyrics = path.with_extension("lrc").exists();
    let codec = ext.to_ascii_uppercase();

    let mut title = fallback_title;
    let mut artist = fallback_artist;
    let mut album = playlist.clone();
    let mut duration_secs = 0.0f32;
    let mut bit_depth = None;
    let mut sample_rate = None;
    let mut audio_bitrate = None;

    if let Ok(tagged) = lofty::read_from_path(path) {
        let props = tagged.properties();
        duration_secs = props.duration().as_secs_f32();
        bit_depth = props.bit_depth();
        sample_rate = props.sample_rate();
        audio_bitrate = props.audio_bitrate();

        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(t) = tag.title() {
                if !t.trim().is_empty() {
                    title = t.trim().to_string();
                }
            }
            if let Some(a) = tag.artist() {
                if !a.trim().is_empty() {
                    artist = a.trim().to_string();
                }
            }
            if let Some(al) = tag.album() {
                if !al.trim().is_empty() {
                    album = al.trim().to_string();
                }
            }
            if !has_lyrics && tag.get_string(&ItemKey::Lyrics).is_some_and(|s| !s.trim().is_empty()) {
                has_lyrics = true;
            }
        }
    }

    Track {
        path: path.to_path_buf(),
        playlist,
        title,
        artist,
        album,
        duration_secs,
        codec,
        bit_depth,
        sample_rate,
        audio_bitrate,
        has_lyrics,
        file_size,
        modified_secs,
    }
}

pub fn extract_cover_art(path: &Path) -> Option<CoverArtData> {
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let pic = tag.pictures().first()?;
    let img = image::load_from_memory(pic.data()).ok()?;

    // Square center-cropped cover (512x512) with true antialiased rounded corners!
    let cover_sq = img.resize_to_fill(512, 512, image::imageops::FilterType::Triangle);
    let mut cover_raw = cover_sq.to_rgba8().into_raw();
    apply_rounded_corners(&mut cover_raw, 512, 512, 42.0);

    // Apple Music ambient mesh backdrop: vibrant blurred wash
    let small = img.resize_exact(80, 80, image::imageops::FilterType::Triangle);
    let blurred = image::imageops::blur(&small, 12.0);
    let (bw, bh) = blurred.dimensions();
    let mut backdrop_raw = blurred.into_raw();
    boost_saturation(&mut backdrop_raw, 1.45);

    let dominant_color = compute_vibrant_accent(&small);

    Some(CoverArtData {
        cover_rgba: (512, 512, cover_raw),
        backdrop_rgba: (bw as usize, bh as usize, backdrop_raw),
        dominant_color,
        raw_bytes: pic.data().to_vec(),
    })
}

/// Fast 84x84 rounded square thumbnail for every song row in the sidebar, with raw RGBA disk cache.
pub fn extract_thumbnail_cached(
    path: &Path,
    album_key: &str,
    cache_dir: &Path,
) -> Option<(usize, usize, Vec<u8>)> {
    const DIM: usize = 84;
    const EXPECTED_BYTES: usize = DIM * DIM * 4;

    let mut hasher = DefaultHasher::new();
    album_key.hash(&mut hasher);
    let cache_path = cache_dir.join(format!("{:016x}.rgba", hasher.finish()));

    if let Ok(bytes) = std::fs::read(&cache_path) {
        if bytes.len() == EXPECTED_BYTES {
            return Some((DIM, DIM, bytes));
        }
    }

    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let pic = tag.pictures().first()?;
    let img = image::load_from_memory(pic.data()).ok()?;

    let thumb = img.resize_to_fill(DIM as u32, DIM as u32, image::imageops::FilterType::Triangle);
    let mut raw = thumb.to_rgba8().into_raw();
    apply_rounded_corners(&mut raw, DIM as u32, DIM as u32, 14.0);

    let _ = std::fs::create_dir_all(cache_dir);
    let _ = std::fs::write(&cache_path, &raw);
    Some((DIM, DIM, raw))
}

/// True antialiased rounded-rectangle alpha mask so album art NEVER bleeds square corners.
pub fn apply_rounded_corners(rgba: &mut [u8], width: u32, height: u32, radius: f32) {
    let w = width as f32;
    let h = height as f32;
    let r = radius.min(w * 0.5).min(h * 0.5);
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let bx = half_w - r;
    let by = half_h - r;

    for y in 0..height {
        let py = (y as f32 + 0.5 - half_h).abs();
        if py <= by {
            continue;
        }
        for x in 0..width {
            let px = (x as f32 + 0.5 - half_w).abs();
            if px <= bx {
                continue;
            }
            let dx = px - bx;
            let dy = py - by;
            let dist = (dx * dx + dy * dy).sqrt() - r;
            if dist > 0.5 {
                let idx = ((y * width + x) * 4) as usize;
                rgba[idx + 3] = 0;
            } else if dist > -0.5 {
                let coverage = (0.5 - dist).clamp(0.0, 1.0);
                let idx = ((y * width + x) * 4) as usize;
                rgba[idx + 3] = (rgba[idx + 3] as f32 * coverage) as u8;
            }
        }
    }
}

fn boost_saturation(rgba: &mut [u8], factor: f32) {
    for px in rgba.chunks_exact_mut(4) {
        let r = px[0] as f32;
        let g = px[1] as f32;
        let b = px[2] as f32;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        px[0] = (luma + (r - luma) * factor).clamp(0.0, 255.0) as u8;
        px[1] = (luma + (g - luma) * factor).clamp(0.0, 255.0) as u8;
        px[2] = (luma + (b - luma) * factor).clamp(0.0, 255.0) as u8;
    }
}

fn compute_vibrant_accent(img: &image::DynamicImage) -> Color32 {
    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut weight_sum = 0.0f64;

    for (_, _, px) in img.pixels() {
        let r = px[0] as f64;
        let g = px[1] as f64;
        let b = px[2] as f64;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 1.0 { (max - min) / max } else { 0.0 };
        let lum = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
        let w = (sat * 2.8 + 0.12) * (1.0 - (lum - 0.55).abs()).max(0.1);
        r_sum += r * w;
        g_sum += g * w;
        b_sum += b * w;
        weight_sum += w;
    }

    if weight_sum <= 0.0 {
        return Color32::from_rgb(204, 189, 255);
    }

    let mut r = (r_sum / weight_sum) as f32;
    let mut g = (g_sum / weight_sum) as f32;
    let mut b = (b_sum / weight_sum) as f32;

    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    if lum < 145.0 {
        let boost = (155.0 / lum.max(25.0)).min(2.6);
        r = (r * boost).min(248.0);
        g = (g * boost).min(248.0);
        b = (b * boost).min(248.0);
    }

    Color32::from_rgb(r as u8, g as u8, b as u8)
}
