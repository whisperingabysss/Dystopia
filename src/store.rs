use crate::eq::EqSettings;
use crate::library::default_music_folders;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomPlaylist {
    pub name: String,
    pub tracks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStore {
    pub music_folders: Vec<PathBuf>,
    pub favorites: HashSet<String>,
    pub playlists: Vec<CustomPlaylist>,
    #[serde(default)]
    pub eq: EqSettings,
    #[serde(default)]
    pub light_theme: bool,
    #[serde(skip)]
    state_file: PathBuf,
}

impl Default for AppStore {
    fn default() -> Self {
        Self {
            music_folders: default_music_folders(),
            favorites: HashSet::new(),
            playlists: Vec::new(),
            eq: EqSettings::default(),
            light_theme: false,
            state_file: default_state_file(None),
        }
    }
}

fn default_state_file(data_dir_override: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = data_dir_override {
        return dir.join("state.json");
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Some(cfg) = dirs::config_dir() {
            return cfg.join("dystopia").join("state.json");
        }
    }
    PathBuf::from("dystopia-state.json")
}

impl AppStore {
    pub fn load(data_dir_override: Option<PathBuf>) -> Self {
        let path = default_state_file(data_dir_override);

        #[cfg(not(target_os = "android"))]
        let legacy_path = dirs::config_dir().map(|c| c.join("luno-player").join("state.json"));
        #[cfg(target_os = "android")]
        let legacy_path: Option<PathBuf> = None;

        let raw = std::fs::read_to_string(&path).ok().or_else(|| {
            legacy_path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
        });

        let mut store = raw
            .and_then(|r| serde_json::from_str::<AppStore>(&r).ok())
            .unwrap_or_default();
        store.state_file = path;

        if store.music_folders.is_empty() {
            store.music_folders = default_music_folders();
        }

        // Optional CLI folder arg on desktop
        #[cfg(not(target_os = "android"))]
        if let Some(arg) = std::env::args().nth(1) {
            let p = PathBuf::from(arg);
            if p.exists() && !store.music_folders.contains(&p) {
                store.music_folders.push(p);
            }
        }

        store
    }

    pub fn save(&self) {
        if let Some(parent) = self.state_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&self.state_file, json);
        }
    }

    pub fn lyrics_cache_dir(&self) -> PathBuf {
        self.state_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("lyrics_cache")
    }

    pub fn library_cache_file(&self) -> PathBuf {
        self.state_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("library_cache.json")
    }

    pub fn thumb_cache_dir(&self) -> PathBuf {
        self.state_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("thumb_cache")
    }

    pub fn path_key(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    pub fn is_favorite(&self, p: &Path) -> bool {
        self.favorites.contains(&Self::path_key(p))
    }

    pub fn toggle_favorite(&mut self, p: &Path) -> bool {
        let key = Self::path_key(p);
        let added = if self.favorites.contains(&key) {
            self.favorites.remove(&key);
            false
        } else {
            self.favorites.insert(key);
            true
        };
        self.save();
        added
    }

    pub fn create_playlist(&mut self, name: &str) -> Option<usize> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(idx) = self
            .playlists
            .iter()
            .position(|pl| pl.name.eq_ignore_ascii_case(trimmed))
        {
            return Some(idx);
        }
        self.playlists.push(CustomPlaylist {
            name: trimmed.to_string(),
            tracks: Vec::new(),
        });
        self.save();
        Some(self.playlists.len() - 1)
    }

    pub fn delete_playlist(&mut self, name: &str) {
        self.playlists.retain(|pl| pl.name != name);
        self.save();
    }

    pub fn playlist_contains(&self, playlist_name: &str, p: &Path) -> bool {
        let key = Self::path_key(p);
        self.playlists
            .iter()
            .find(|pl| pl.name == playlist_name)
            .is_some_and(|pl| pl.tracks.contains(&key))
    }

    pub fn toggle_track_in_playlist(&mut self, playlist_name: &str, p: &Path) -> bool {
        let key = Self::path_key(p);
        let mut added = false;
        if let Some(pl) = self.playlists.iter_mut().find(|pl| pl.name == playlist_name) {
            if let Some(pos) = pl.tracks.iter().position(|t| t == &key) {
                pl.tracks.remove(pos);
            } else {
                pl.tracks.push(key);
                added = true;
            }
        }
        self.save();
        added
    }

    pub fn add_folder(&mut self, raw: &str) -> Result<PathBuf, String> {
        let trimmed = raw.trim().trim_matches('"');
        let expanded = if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            #[cfg(not(target_os = "android"))]
            let base = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            #[cfg(target_os = "android")]
            let base = PathBuf::from("/storage/emulated/0");
            base.join(rest)
        } else {
            PathBuf::from(trimmed)
        };

        if !expanded.exists() || !expanded.is_dir() {
            return Err(format!("Folder not found: {}", expanded.display()));
        }
        let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if self.music_folders.iter().any(|f| f == &canonical) {
            return Err("Folder already added".to_string());
        }
        self.music_folders.push(canonical.clone());
        self.save();
        Ok(canonical)
    }

    pub fn remove_folder(&mut self, idx: usize) {
        if idx < self.music_folders.len() {
            self.music_folders.remove(idx);
            self.save();
        }
    }
}
