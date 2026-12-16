mod audio;
mod eq;
mod icons;
mod library;
mod lyrics;
mod media_controls;
mod store;
mod theme;

use audio::{AudioEngine, QueueTrack, RepeatMode};
use eframe::egui;
use egui::{
    Align, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Layout, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, UiBuilder, Vec2,
};
use eq::{EQ_BANDS, EQ_LABELS, EQ_PRESETS};
use library::{
    extract_cover_art, extract_thumbnail_cached, scan_libraries_cached, CoverArtData, LibraryCache,
    Track,
};
use lyrics::SyncedLyrics;
use media_controls::{MediaAction, SystemMediaBridge};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use store::AppStore;
use theme::Theme;

const HEART_COLOR: Color32 = Color32::from_rgb(255, 102, 138);

#[derive(Debug, Clone, PartialEq, Eq)]
enum LibraryFilter {
    All,
    Favorites,
    Folder(String),
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MobileTab {
    Library,
    NowPlaying,
}

/// Spotify/iOS-style inertial fling scroller so touch swipes coast smoothly and decelerate naturally.
#[derive(Debug, Default)]
struct InertialScroller {
    offset: f32,
    vel: f32,
    dragging: bool,
    last_y: Option<f32>,
    drag_distance: f32,
}

impl InertialScroller {
    fn update(&mut self, ui: &egui::Ui, viewport: Rect, max_offset: f32) -> bool {
        let max_offset = max_offset.max(0.0);
        self.offset = self.offset.clamp(0.0, max_offset);
        let dt = ui.input(|i| i.unstable_dt).clamp(0.001, 0.05);
        let mut user_interacted = false;

        if ui.rect_contains_pointer(viewport) {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel.abs() > 0.1 {
                self.offset = (self.offset - wheel).clamp(0.0, max_offset);
                self.vel = 0.0;
                user_interacted = true;
            }
        }

        let (pressed, down, pos) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });

        if pressed {
            if let Some(p) = pos {
                if viewport.contains(p) {
                    self.dragging = true;
                    self.vel = 0.0;
                    self.drag_distance = 0.0;
                    self.last_y = Some(p.y);
                    user_interacted = true;
                }
            }
        }

        if self.dragging && down {
            if let Some(p) = pos {
                if let Some(prev_y) = self.last_y {
                    let dy = p.y - prev_y;
                    if dy.abs() > 0.0 {
                        self.drag_distance += dy.abs();
                        self.offset = (self.offset - dy).clamp(0.0, max_offset);
                        let inst_vel = (-dy / dt).clamp(-5000.0, 5000.0);
                        self.vel = self.vel * 0.40 + inst_vel * 0.60;
                        user_interacted = true;
                    }
                }
                self.last_y = Some(p.y);
            }
        } else {
            if self.dragging {
                self.dragging = false;
                self.last_y = None;
            }
            if self.vel.abs() > 12.0 {
                self.offset += self.vel * dt;
                self.vel *= (-2.6 * dt).exp();
                if self.offset <= 0.0 {
                    self.offset = 0.0;
                    self.vel = 0.0;
                } else if self.offset >= max_offset {
                    self.offset = max_offset;
                    self.vel = 0.0;
                }
            } else {
                self.vel = 0.0;
            }
        }

        user_interacted
    }

    fn is_moving(&self) -> bool {
        self.dragging || self.vel.abs() > 12.0
    }

    fn was_drag(&self) -> bool {
        self.drag_distance > 10.0
    }
}

fn bold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn semibold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub struct DystopiaApp {
    store: AppStore,
    theme: Theme,
    audio: AudioEngine,
    tracks: Vec<Track>,
    folder_playlists: Vec<String>,
    filter: LibraryFilter,
    mobile_tab: MobileTab,
    search_query: String,
    current_path: Option<PathBuf>,
    current_lyrics: SyncedLyrics,
    cover_tex: Option<TextureHandle>,
    backdrop_tex: Option<TextureHandle>,
    target_accent: Color32,

    // Per-track rounded cover art thumbnails
    thumbs: HashMap<PathBuf, TextureHandle>,
    thumbs_requested: HashSet<PathBuf>,
    thumb_rx: Option<Receiver<(PathBuf, (usize, usize, Vec<u8>))>>,

    shuffle: bool,
    repeat: RepeatMode,
    focus_mode: bool,
    muted: bool,
    pre_mute_volume: f32,

    // Modals & inline creators
    show_eq: bool,
    show_folders: bool,
    creating_playlist: bool,
    new_playlist_name: String,
    manual_folder_input: String,
    folder_picker_rx: Option<Receiver<Option<String>>>,
    track_menu_path: Option<(PathBuf, Pos2)>,

    // Smooth inertial scroll state (library + synced lyrics)
    lib_scroll: InertialScroller,
    lyric_scroll: InertialScroller,
    lyric_max_offset: f32,
    user_scroll_until: Instant,
    last_active_lyric: Option<usize>,

    // Background library rescan + cover art + online lyrics loader
    last_scan: Instant,
    scan_rx: Option<Receiver<(Vec<Track>, Vec<String>)>>,
    art_rx: Option<(PathBuf, Receiver<(SyncedLyrics, Option<CoverArtData>)>)>,
    online_lyrics_rx: Option<(PathBuf, Receiver<Option<SyncedLyrics>>)>,
    fetching_online_lyrics: bool,
    last_dominant_color: Option<Color32>,
    status_toast: Option<(String, Instant)>,

    // OS Media Controls (Linux MPRIS2 / Quickshell + Windows SMTC)
    media: SystemMediaBridge,
    last_mpris_playing: Option<bool>,
    last_mpris_sync: Instant,
}

impl DystopiaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, data_dir_override: Option<PathBuf>) -> Self {
        install_custom_fonts(&cc.egui_ctx);
        let store = AppStore::load(data_dir_override);
        let theme = Theme::load(store.light_theme);
        configure_egui_style(&cc.egui_ctx, &theme);
        #[cfg(target_os = "android")]
        media_controls::android_set_system_bars_light(store.light_theme);

        let initial_accent = theme.accent;
        let audio = AudioEngine::new(store.eq.clone());
        let media = SystemMediaBridge::new(cc);
        let cached_lib = LibraryCache::load(&store.library_cache_file());

        let mut app = Self {
            store,
            theme,
            audio,
            tracks: cached_lib.tracks,
            folder_playlists: cached_lib.playlists,
            filter: LibraryFilter::All,
            mobile_tab: MobileTab::Library,
            search_query: String::new(),
            current_path: None,
            current_lyrics: SyncedLyrics::default(),
            cover_tex: None,
            backdrop_tex: None,
            target_accent: initial_accent,
            thumbs: HashMap::new(),
            thumbs_requested: HashSet::new(),
            thumb_rx: None,
            shuffle: false,
            repeat: RepeatMode::All,
            focus_mode: false,
            muted: false,
            pre_mute_volume: 0.85,
            show_eq: false,
            show_folders: false,
            creating_playlist: false,
            new_playlist_name: String::new(),
            manual_folder_input: String::new(),
            folder_picker_rx: None,
            track_menu_path: None,
            lib_scroll: InertialScroller::default(),
            lyric_scroll: InertialScroller::default(),
            lyric_max_offset: 0.0,
            user_scroll_until: Instant::now() - Duration::from_secs(10),
            last_active_lyric: None,
            last_scan: Instant::now(),
            scan_rx: None,
            art_rx: None,
            online_lyrics_rx: None,
            fetching_online_lyrics: false,
            last_dominant_color: None,
            status_toast: None,
            media,
            last_mpris_playing: None,
            last_mpris_sync: Instant::now() - Duration::from_secs(10),
        };

        if !app.tracks.is_empty() {
            app.sync_audio_queue();
            app.spawn_missing_thumbs();
        }
        app.trigger_background_scan();
        app
    }

    fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.store.light_theme = !self.store.light_theme;
        self.store.save();
        self.theme = Theme::load(self.store.light_theme);
        self.target_accent = match self.last_dominant_color {
            Some(dom) => self.theme.adapt_accent(dom),
            None => self.theme.accent,
        };
        self.theme.dynamic_accent = self.target_accent;
        configure_egui_style(ctx, &self.theme);
        #[cfg(target_os = "android")]
        media_controls::android_set_system_bars_light(self.store.light_theme);
        self.toast(if self.store.light_theme {
            "Light theme"
        } else {
            "Dark theme"
        });
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
    }

    /// Playback order: respects current LibraryFilter (All / Favorites / Folder / Playlist),
    /// deliberately IGNORING `search_query` so skipping after a search moves through the full list.
    fn playback_indices(&self) -> Vec<usize> {
        self.tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| match &self.filter {
                LibraryFilter::All => true,
                LibraryFilter::Favorites => self.store.is_favorite(&t.path),
                LibraryFilter::Folder(f) => &t.playlist == f,
                LibraryFilter::Custom(name) => self.store.playlist_contains(name, &t.path),
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Visible library list: applies both LibraryFilter and search_query.
    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.search_query.trim().to_lowercase();
        let base = self.playback_indices();
        if q.is_empty() {
            return base;
        }
        base.into_iter()
            .filter(|&i| {
                let t = &self.tracks[i];
                t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
            })
            .collect()
    }

    fn sync_audio_queue(&self) {
        let queue: Vec<QueueTrack> = self
            .playback_indices()
            .into_iter()
            .map(|i| {
                let t = &self.tracks[i];
                QueueTrack {
                    path: t.path.clone(),
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    duration_secs: t.duration_secs,
                }
            })
            .collect();
        self.audio.sync_queue(queue);
    }

    fn current_track(&self) -> Option<&Track> {
        let p = self.current_path.as_ref()?;
        self.tracks.iter().find(|t| &t.path == p)
    }

    fn request_track_visuals(&mut self, track: &Track) {
        self.lyric_scroll = InertialScroller::default();
        self.last_active_lyric = None;
        self.online_lyrics_rx = None;
        self.fetching_online_lyrics = false;

        let path = track.path.clone();
        let cache_dir = self.store.lyrics_cache_dir();
        let (tx, rx) = mpsc::channel();
        self.art_rx = Some((path.clone(), rx));
        std::thread::spawn(move || {
            let lyrics = SyncedLyrics::load_local(&path, Some(&cache_dir));
            let art = extract_cover_art(&path);
            let _ = tx.send((lyrics, art));
        });
    }

    fn poll_track_visuals(&mut self, ctx: &egui::Context) {
        if let Some((path, rx)) = &self.art_rx {
            if let Ok((lyrics, art)) = rx.try_recv() {
                let path = path.clone();
                self.art_rx = None;
                let missing_lyrics = lyrics.lines.is_empty();
                self.current_lyrics = lyrics;
                if let Some(art) = art {
                    let cover_img = ColorImage::from_rgba_unmultiplied(
                        [art.cover_rgba.0, art.cover_rgba.1],
                        &art.cover_rgba.2,
                    );
                    let backdrop_img = ColorImage::from_rgba_unmultiplied(
                        [art.backdrop_rgba.0, art.backdrop_rgba.1],
                        &art.backdrop_rgba.2,
                    );
                    self.cover_tex = Some(ctx.load_texture(
                        format!("cover:{}", path.display()),
                        cover_img,
                        TextureOptions::LINEAR,
                    ));
                    self.backdrop_tex = Some(ctx.load_texture(
                        format!("backdrop:{}", path.display()),
                        backdrop_img,
                        TextureOptions::LINEAR,
                    ));
                    self.last_dominant_color = Some(art.dominant_color);
                    self.target_accent = self.theme.adapt_accent(art.dominant_color);
                    if self.current_path.as_ref() == Some(&path) {
                        if let Some(t) = self.tracks.iter().find(|t| t.path == path).cloned() {
                            self.media.set_metadata(
                                &t.title,
                                &t.artist,
                                &t.album,
                                t.duration_secs,
                                Some(&art.raw_bytes),
                            );
                        }
                    }
                } else {
                    self.cover_tex = None;
                    self.backdrop_tex = None;
                    self.last_dominant_color = None;
                    self.target_accent = self.theme.accent;
                }

                // Online lyrics fallback via LRCLIB when local/embedded/cached lyrics are missing
                if missing_lyrics && self.current_path.as_ref() == Some(&path) {
                    if let Some(t) = self.tracks.iter().find(|t| t.path == path).cloned() {
                        let cache_dir = self.store.lyrics_cache_dir();
                        let (tx, rx) = mpsc::channel();
                        self.online_lyrics_rx = Some((path.clone(), rx));
                        self.fetching_online_lyrics = true;
                        std::thread::spawn(move || {
                            let res = SyncedLyrics::fetch_online(
                                &t.path,
                                &t.title,
                                &t.artist,
                                &t.album,
                                t.duration_secs,
                                Some(&cache_dir),
                            );
                            let _ = tx.send(res);
                        });
                    }
                }
            }
        }

        if let Some((path, rx)) = &self.online_lyrics_rx {
            if let Ok(fetched) = rx.try_recv() {
                let path = path.clone();
                self.online_lyrics_rx = None;
                self.fetching_online_lyrics = false;
                if self.current_path.as_ref() == Some(&path) {
                    if let Some(lyrics) = fetched {
                        self.current_lyrics = lyrics;
                        self.lyric_scroll = InertialScroller::default();
                        self.last_active_lyric = None;
                    }
                }
            }
        }
    }

    fn poll_system_media(&mut self) {
        let actions = self.media.poll_actions();
        for action in actions {
            match action {
                MediaAction::Play => {
                    if self.current_path.is_none() {
                        if let Some(first) = self.filtered_indices().first().copied() {
                            self.play_track_by_index(first);
                        }
                    } else {
                        self.audio.set_playing(true);
                    }
                }
                MediaAction::Pause | MediaAction::Stop => {
                    self.audio.set_playing(false);
                }
                MediaAction::Toggle => {
                    if self.current_path.is_none() {
                        if let Some(first) = self.filtered_indices().first().copied() {
                            self.play_track_by_index(first);
                        }
                    } else {
                        self.audio.toggle_pause();
                    }
                }
                MediaAction::Next => self.play_next(true),
                MediaAction::Previous => self.play_prev(),
                MediaAction::SeekTo(secs) => {
                    self.audio.seek(secs);
                    self.last_mpris_sync = Instant::now() - Duration::from_secs(10);
                }
                MediaAction::SeekBy(delta) => {
                    let target = (self.audio.position_secs() + delta).max(0.0);
                    self.audio.seek(target);
                    self.last_mpris_sync = Instant::now() - Duration::from_secs(10);
                }
            }
        }

        if self.current_path.is_some() {
            let playing = self.audio.is_playing();
            let changed = self.last_mpris_playing != Some(playing);
            if changed || (playing && self.last_mpris_sync.elapsed() >= Duration::from_secs(1)) {
                self.media.set_playback(playing, self.audio.position_secs());
                self.last_mpris_playing = Some(playing);
                self.last_mpris_sync = Instant::now();
            }
        }
    }

    fn spawn_missing_thumbs(&mut self) {
        let mut to_load: Vec<(PathBuf, String)> = Vec::new();
        for t in &self.tracks {
            if !self.thumbs_requested.contains(&t.path) {
                self.thumbs_requested.insert(t.path.clone());
                let cache_key = format!("{}::{}", t.artist.to_lowercase(), t.album.to_lowercase());
                to_load.push((t.path.clone(), cache_key));
            }
        }
        if to_load.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.thumb_rx = Some(rx);
        let thumb_cache_dir = self.store.thumb_cache_dir();
        std::thread::spawn(move || {
            let mut album_cache: HashMap<String, Option<(usize, usize, Vec<u8>)>> = HashMap::new();
            for (path, key) in to_load {
                let img = if let Some(cached) = album_cache.get(&key) {
                    cached.clone()
                } else {
                    let decoded = extract_thumbnail_cached(&path, &key, &thumb_cache_dir);
                    album_cache.insert(key, decoded.clone());
                    decoded
                };
                if let Some(rgba) = img {
                    if tx.send((path, rgba)).is_err() {
                        break;
                    }
                }
            }
        });
    }

    fn poll_thumbs(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.thumb_rx {
            for _ in 0..6 {
                match rx.try_recv() {
                    Ok((path, (w, h, bytes))) => {
                        let img = ColorImage::from_rgba_unmultiplied([w, h], &bytes);
                        let tex = ctx.load_texture(
                            format!("thumb:{}", path.display()),
                            img,
                            TextureOptions::LINEAR,
                        );
                        self.thumbs.insert(path, tex);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.thumb_rx = None;
                        break;
                    }
                }
            }
        }
    }

    fn play_track_by_index(&mut self, idx: usize) {
        let Some(track) = self.tracks.get(idx).cloned() else {
            return;
        };
        self.sync_audio_queue();
        self.audio.set_modes(self.shuffle, self.repeat);
        self.audio.play_file(&track.path);
        self.current_path = Some(track.path.clone());
        self.media.set_metadata(
            &track.title,
            &track.artist,
            &track.album,
            track.duration_secs,
            None,
        );
        self.media.set_playback(true, 0.0);
        self.last_mpris_playing = Some(true);
        self.last_mpris_sync = Instant::now();
        self.request_track_visuals(&track);
    }

    fn play_next(&mut self, manual: bool) {
        self.sync_audio_queue();
        self.audio.set_modes(self.shuffle, self.repeat);
        self.audio.next_track(manual);
    }

    fn play_prev(&mut self) {
        self.sync_audio_queue();
        self.audio.set_modes(self.shuffle, self.repeat);
        self.audio.prev_track();
    }

    fn trigger_background_scan(&mut self) {
        if self.scan_rx.is_some() {
            return;
        }
        let folders = self.store.music_folders.clone();
        let cache_file = self.store.library_cache_file();
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        self.last_scan = Instant::now();
        std::thread::spawn(move || {
            let res = scan_libraries_cached(&folders, &cache_file);
            let _ = tx.send(res);
        });
    }

    fn poll_background_scan(&mut self) {
        if let Some(rx) = &self.scan_rx {
            if let Ok((new_tracks, new_playlists)) = rx.try_recv() {
                let old_count = self.tracks.len();
                let new_count = new_tracks.len();
                self.tracks = new_tracks;
                self.folder_playlists = new_playlists;
                self.scan_rx = None;

                self.sync_audio_queue();
                self.spawn_missing_thumbs();

                if old_count > 0 && new_count > old_count {
                    let diff = new_count - old_count;
                    self.toast(format!(
                        "+{diff} new track{} synced",
                        if diff == 1 { "" } else { "s" }
                    ));
                }
                if self.current_path.is_none() && self.cover_tex.is_none() && self.art_rx.is_none()
                {
                    if let Some(first) = self.tracks.first().cloned() {
                        self.request_track_visuals(&first);
                    }
                }
            }
        } else if self.last_scan.elapsed() >= Duration::from_secs(45) {
            self.trigger_background_scan();
        }
    }

    #[cfg(not(target_os = "android"))]
    fn spawn_native_folder_picker(&mut self) {
        if self.folder_picker_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.folder_picker_rx = Some(rx);
        std::thread::spawn(move || {
            let chosen = rfd::FileDialog::new()
                .set_title("Select Music Folder")
                .pick_folder()
                .map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(chosen);
        });
    }

    #[cfg(target_os = "android")]
    fn spawn_native_folder_picker(&mut self) {
        self.toast("Enter a folder path like /storage/emulated/0/Music");
    }

    fn poll_folder_picker(&mut self) {
        if let Some(rx) = &self.folder_picker_rx {
            if let Ok(chosen) = rx.try_recv() {
                self.folder_picker_rx = None;
                if let Some(path_str) = chosen {
                    match self.store.add_folder(&path_str) {
                        Ok(p) => {
                            let name = p
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("folder")
                                .to_string();
                            self.toast(format!("Added folder: {name}"));
                            self.trigger_background_scan();
                        }
                        Err(err) => self.toast(err),
                    }
                }
            }
        }
    }

    fn sync_eq_and_save(&mut self) {
        self.audio.set_eq(self.store.eq.clone());
        self.store.save();
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Escape) {
                self.show_eq = false;
                self.show_folders = false;
                self.creating_playlist = false;
                self.track_menu_path = None;
            }
            if i.key_pressed(egui::Key::Space) {
                if self.current_path.is_none() {
                    if let Some(first) = self.filtered_indices().first().copied() {
                        self.play_track_by_index(first);
                    }
                } else {
                    self.audio.toggle_pause();
                }
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                if i.modifiers.shift {
                    self.play_next(true);
                } else {
                    self.audio.seek(self.audio.position_secs() + 5.0);
                }
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                if i.modifiers.shift {
                    self.play_prev();
                } else {
                    self.audio.seek((self.audio.position_secs() - 5.0).max(0.0));
                }
            }
            if i.key_pressed(egui::Key::N) {
                self.play_next(true);
            }
            if i.key_pressed(egui::Key::P) {
                self.play_prev();
            }
            if i.key_pressed(egui::Key::ArrowUp) {
                self.muted = false;
                self.audio.set_volume(self.audio.volume() + 0.05);
            }
            if i.key_pressed(egui::Key::ArrowDown) {
                self.audio.set_volume(self.audio.volume() - 0.05);
            }
            if i.key_pressed(egui::Key::L) {
                self.focus_mode = !self.focus_mode;
            }
            if i.key_pressed(egui::Key::E) {
                self.show_eq = !self.show_eq;
                if self.show_eq {
                    self.show_folders = false;
                }
            }
            if i.key_pressed(egui::Key::F) {
                if let Some(p) = self.current_path.clone() {
                    let liked = self.store.toggle_favorite(&p);
                    self.toast(if liked {
                        "Added to Favorites"
                    } else {
                        "Removed from Favorites"
                    });
                }
            }
            if i.key_pressed(egui::Key::S) {
                self.shuffle = !self.shuffle;
                self.audio.set_modes(self.shuffle, self.repeat);
            }
            if i.key_pressed(egui::Key::R) {
                self.repeat = self.repeat.cycle();
                self.audio.set_modes(self.shuffle, self.repeat);
            }
            if i.key_pressed(egui::Key::T) {
                self.toggle_theme(ctx);
            }
        });
    }

    fn paint_ambient_backdrop(&self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::background());
        let energy = self.audio.energy();

        painter.rect_filled(screen, 0.0, self.theme.backdrop_base());

        if let Some(tex) = &self.backdrop_tex {
            let side = screen.width().max(screen.height()) * 1.25;
            let cover_rect = Rect::from_center_size(screen.center(), Vec2::splat(side));
            let base_alpha = if self.theme.is_light { 72.0 } else { 135.0 };
            let wash_alpha = (base_alpha + energy * 28.0).min(175.0) as u8;
            painter.image(
                tex.id(),
                cover_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::from_rgba_unmultiplied(255, 255, 255, wash_alpha),
            );
        }

        painter.rect_filled(screen, 0.0, self.theme.backdrop_scrim());
    }

    fn ui_sidebar(&mut self, ui: &mut egui::Ui, mobile: bool) {
        let prev_filter = self.filter.clone();
        let accent = self.theme.dynamic_accent;
        let filtered = self.filtered_indices();
        let time = ui.input(|i| i.time);
        let energy = self.audio.energy();
        let is_playing = self.audio.is_playing();
        let mut want_toggle_theme = false;

        egui::Frame::NONE
            .fill(self.theme.panel_fill(mobile))
            .stroke(Stroke::new(1.0, self.theme.card_stroke()))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_height(ui.available_height());

                // Header: Dystopia LOSSLESS   [Theme] [Folder+] [↻ N]
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 28.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(
                            RichText::new("Dystopia")
                                .font(bold_font(19.0))
                                .color(self.theme.ink()),
                        );

                        let lg = ui.painter().layout_no_wrap(
                            "LOSSLESS".to_string(),
                            bold_font(8.5),
                            accent,
                        );
                        let (lrect, _) = ui.allocate_exact_size(
                            Vec2::new(lg.size().x + 10.0, 17.0),
                            Sense::hover(),
                        );
                        ui.painter().rect_filled(
                            lrect,
                            CornerRadius::same(5),
                            Theme::with_alpha(accent, if self.theme.is_light { 36 } else { 30 }),
                        );
                        ui.painter().galley(
                            Pos2::new(
                                lrect.center().x - lg.size().x * 0.5,
                                lrect.center().y - lg.size().y * 0.5,
                            ),
                            lg,
                            accent,
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let count_str = format!("{}", self.tracks.len());
                            let cg = ui.painter().layout_no_wrap(
                                count_str,
                                FontId::monospace(11.0),
                                self.theme.text_muted,
                            );
                            let pill_w = (cg.size().x + 28.0).max(46.0);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(pill_w, 26.0), Sense::click());
                            ui.painter().rect(
                                rect,
                                CornerRadius::same(13),
                                self.theme.pill_fill(resp.hovered()),
                                Stroke::new(1.0, self.theme.card_stroke()),
                                egui::StrokeKind::Inside,
                            );
                            icons::draw_refresh(
                                ui.painter(),
                                Pos2::new(rect.left() + 12.0, rect.center().y),
                                12.0,
                                self.theme.text_muted,
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    rect.right() - cg.size().x - 8.0,
                                    rect.center().y - cg.size().y * 0.5,
                                ),
                                cg,
                                self.theme.text_muted,
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.on_hover_text("Rescan music folders").clicked() {
                                self.trigger_background_scan();
                            }

                            let (frect, fresp) =
                                ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
                            let fbg = if self.show_folders {
                                Theme::with_alpha(accent, 45)
                            } else {
                                self.theme.pill_fill(fresp.hovered())
                            };
                            ui.painter().rect(
                                frect,
                                CornerRadius::same(13),
                                fbg,
                                Stroke::new(
                                    1.0,
                                    if self.show_folders {
                                        Theme::with_alpha(accent, 130)
                                    } else {
                                        self.theme.card_stroke()
                                    },
                                ),
                                egui::StrokeKind::Inside,
                            );
                            icons::draw_folder_plus(
                                ui.painter(),
                                frect.center(),
                                13.0,
                                if self.show_folders {
                                    accent
                                } else {
                                    self.theme.text_muted
                                },
                            );
                            if fresp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if fresp.on_hover_text("Add / manage song folders").clicked() {
                                self.show_folders = !self.show_folders;
                                if self.show_folders {
                                    self.show_eq = false;
                                }
                            }

                            // Light / Dark theme toggle button
                            let (trect, tresp) =
                                ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
                            ui.painter().rect(
                                trect,
                                CornerRadius::same(13),
                                self.theme.pill_fill(tresp.hovered()),
                                Stroke::new(1.0, self.theme.card_stroke()),
                                egui::StrokeKind::Inside,
                            );
                            if self.theme.is_light {
                                icons::draw_moon(
                                    ui.painter(),
                                    trect.center(),
                                    13.0,
                                    self.theme.text_muted,
                                );
                            } else {
                                icons::draw_sun(
                                    ui.painter(),
                                    trect.center(),
                                    13.0,
                                    self.theme.text_muted,
                                );
                            }
                            if tresp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if tresp
                                .on_hover_text("Toggle Light / Dark theme (T)")
                                .clicked()
                            {
                                want_toggle_theme = true;
                            }
                        });
                    },
                );

                ui.add_space(10.0);

                // Search Pill
                egui::Frame::NONE
                    .fill(self.theme.subtle_fill())
                    .stroke(Stroke::new(1.0, self.theme.card_stroke()))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(11, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (icon_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            icons::draw_search(
                                ui.painter(),
                                icon_rect.center(),
                                14.0,
                                Theme::with_alpha(self.theme.text_dim, 150),
                            );
                            ui.add_space(5.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.search_query)
                                    .hint_text(
                                        RichText::new("Search songs, artists...")
                                            .size(12.5)
                                            .color(Theme::with_alpha(self.theme.text_dim, 118)),
                                    )
                                    .font(FontId::proportional(12.5))
                                    .frame(false)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    });

                ui.add_space(10.0);

                let fav_count = self
                    .tracks
                    .iter()
                    .filter(|t| self.store.is_favorite(&t.path))
                    .count();

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if pill_button(
                        ui,
                        "All",
                        self.filter == LibraryFilter::All,
                        accent,
                        &self.theme,
                    )
                    .clicked()
                    {
                        self.filter = LibraryFilter::All;
                    }

                    let fav_active = self.filter == LibraryFilter::Favorites;
                    if heart_pill_button(ui, fav_count, fav_active, &self.theme).clicked() {
                        self.filter = LibraryFilter::Favorites;
                    }

                    let fpls = self.folder_playlists.clone();
                    for pl in fpls {
                        let active = self.filter == LibraryFilter::Folder(pl.clone());
                        if pill_button(ui, &pl, active, accent, &self.theme).clicked() {
                            self.filter = LibraryFilter::Folder(pl);
                        }
                    }

                    let cpls: Vec<String> =
                        self.store.playlists.iter().map(|p| p.name.clone()).collect();
                    for name in cpls {
                        let active = self.filter == LibraryFilter::Custom(name.clone());
                        if custom_playlist_pill(ui, &name, active, accent, &self.theme).clicked() {
                            self.filter = LibraryFilter::Custom(name);
                        }
                    }

                    if pill_button(ui, "+ Playlist", self.creating_playlist, accent, &self.theme)
                        .clicked()
                    {
                        self.creating_playlist = !self.creating_playlist;
                        self.new_playlist_name.clear();
                    }
                });

                if self.creating_playlist {
                    ui.add_space(8.0);
                    egui::Frame::NONE
                        .fill(self.theme.subtle_fill())
                        .stroke(Stroke::new(1.0, Theme::with_alpha(accent, 120)))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let te = ui.add(
                                    egui::TextEdit::singleline(&mut self.new_playlist_name)
                                        .hint_text("Playlist name...")
                                        .font(FontId::proportional(12.5))
                                        .frame(false)
                                        .desired_width(ui.available_width() - 56.0),
                                );
                                let enter = te.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let clicked =
                                    pill_button(ui, "Add", true, accent, &self.theme).clicked();
                                if (enter || clicked) && !self.new_playlist_name.trim().is_empty() {
                                    let name = self.new_playlist_name.trim().to_string();
                                    self.store.create_playlist(&name);
                                    self.filter = LibraryFilter::Custom(name.clone());
                                    self.creating_playlist = false;
                                    self.new_playlist_name.clear();
                                    self.toast(format!("Created playlist \"{name}\""));
                                }
                            });
                        });
                }

                if let LibraryFilter::Custom(pl_name) = self.filter.clone() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} · {} tracks", pl_name, filtered.len()))
                                .font(semibold_font(11.5))
                                .color(accent),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let del_fg = if self.theme.is_light {
                                Color32::from_rgb(190, 35, 62)
                            } else {
                                Color32::from_rgb(255, 145, 155)
                            };
                            let del = ui.add(
                                egui::Button::new(
                                    RichText::new("Delete")
                                        .font(semibold_font(11.0))
                                        .color(del_fg),
                                )
                                .fill(Color32::from_rgba_unmultiplied(255, 100, 120, 26))
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if del.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if del.clicked() {
                                self.store.delete_playlist(&pl_name);
                                self.filter = LibraryFilter::All;
                                self.toast(format!("Deleted playlist \"{pl_name}\""));
                            }
                        });
                    });
                }

                ui.add_space(8.0);

                let mut clicked_idx = None;
                let mut fav_toggle_path: Option<PathBuf> = None;
                let mut open_menu: Option<(PathBuf, Pos2)> = None;

                let row_height = if mobile { 64.0 } else { 58.0 };

                if filtered.is_empty() {
                    ui.add_space(32.0);
                    ui.vertical_centered(|ui| {
                        let empty_msg = match &self.filter {
                            LibraryFilter::Favorites => {
                                "Tap the heart on any song to favorite it"
                            }
                            LibraryFilter::Custom(_) => {
                                "Right-click or tap ••• on any song to add it here"
                            }
                            _ if self.scan_rx.is_some() => "Scanning music folders...",
                            _ => "No tracks found — tap Folder+ to add music",
                        };
                        ui.label(
                            RichText::new(empty_msg)
                                .color(Theme::with_alpha(self.theme.text_dim, 150))
                                .size(12.5),
                        );
                    });
                } else {
                    let list_viewport = ui.available_rect_before_wrap();
                    let spacing_y = 4.0;
                    let total_content_h = filtered.len() as f32 * (row_height + spacing_y);
                    let max_scroll = (total_content_h - list_viewport.height()).max(0.0);
                    self.lib_scroll.update(ui, list_viewport, max_scroll);
                    let suppress_tap = self.lib_scroll.was_drag();

                    ui.spacing_mut().item_spacing.y = spacing_y;
                    egui::ScrollArea::vertical()
                        .id_salt("track_list_scroll")
                        .drag_to_scroll(false)
                        .vertical_scroll_offset(self.lib_scroll.offset)
                        .auto_shrink([false, false])
                        .show_rows(ui, row_height, filtered.len(), |ui, row_range| {
                            for &idx in &filtered[row_range] {
                                let track = &self.tracks[idx];
                                let is_current = self.current_path.as_ref() == Some(&track.path);
                                let is_fav = self.store.is_favorite(&track.path);

                            let (rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), row_height),
                                Sense::click(),
                            );

                            let pointer_in_row = ui.rect_contains_pointer(rect);
                            if row_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }

                            let bg = if is_current {
                                Theme::with_alpha(accent, if self.theme.is_light { 36 } else { 34 })
                            } else if pointer_in_row {
                                self.theme.pill_fill(false)
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(rect, CornerRadius::same(12), bg);

                            let thumb_sz = if mobile { 46.0 } else { 42.0 };
                            let thumb_rect = Rect::from_min_size(
                                Pos2::new(rect.left() + 8.0, rect.center().y - thumb_sz * 0.5),
                                Vec2::splat(thumb_sz),
                            );
                            if let Some(tex) = self.thumbs.get(&track.path) {
                                ui.painter().image(
                                    tex.id(),
                                    thumb_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                ui.painter().rect_filled(
                                    thumb_rect,
                                    CornerRadius::same(8),
                                    self.theme.pill_fill(false),
                                );
                                icons::draw_music_note(
                                    ui.painter(),
                                    thumb_rect.center(),
                                    22.0,
                                    Theme::with_alpha(accent, 180),
                                );
                            }

                            if is_current {
                                ui.painter().rect_filled(
                                    thumb_rect,
                                    CornerRadius::same(8),
                                    Color32::from_rgba_unmultiplied(0, 0, 0, 130),
                                );
                                icons::draw_equalizer(
                                    ui.painter(),
                                    thumb_rect.center(),
                                    18.0,
                                    time,
                                    energy,
                                    is_playing,
                                    accent,
                                );
                            } else if pointer_in_row && !mobile {
                                ui.painter().rect_filled(
                                    thumb_rect,
                                    CornerRadius::same(8),
                                    Color32::from_rgba_unmultiplied(0, 0, 0, 135),
                                );
                                icons::draw_play(
                                    ui.painter(),
                                    thumb_rect.center(),
                                    16.0,
                                    Color32::WHITE,
                                );
                            }

                            // On mobile, always show heart + dots since there is no hover!
                            let show_dots = mobile || pointer_in_row;
                            let show_heart = mobile || pointer_in_row || is_fav;

                            let heart_rect = Rect::from_center_size(
                                Pos2::new(
                                    rect.right() - if show_dots { 46.0 } else { 52.0 },
                                    rect.center().y,
                                ),
                                Vec2::splat(26.0),
                            );
                            let dots_rect = Rect::from_center_size(
                                Pos2::new(rect.right() - 18.0, rect.center().y),
                                Vec2::splat(26.0),
                            );

                            let mut action_consumed = false;

                            if show_heart {
                                let h_resp = ui.interact(
                                    heart_rect,
                                    ui.id().with(("heart", idx)),
                                    Sense::click(),
                                );
                                if h_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let h_col = if is_fav {
                                    HEART_COLOR
                                } else if h_resp.hovered() {
                                    self.theme.ink()
                                } else {
                                    Theme::with_alpha(self.theme.text_dim, 165)
                                };
                                icons::draw_heart(
                                    ui.painter(),
                                    heart_rect.center(),
                                    14.0,
                                    is_fav,
                                    h_col,
                                );
                                if h_resp.clicked() {
                                    fav_toggle_path = Some(track.path.clone());
                                    action_consumed = true;
                                }
                            }

                            if show_dots {
                                let d_resp = ui.interact(
                                    dots_rect,
                                    ui.id().with(("dots", idx)),
                                    Sense::click(),
                                );
                                if d_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    ui.painter().circle_filled(
                                        dots_rect.center(),
                                        11.0,
                                        self.theme.pill_fill(true),
                                    );
                                }
                                icons::draw_dots(
                                    ui.painter(),
                                    dots_rect.center(),
                                    14.0,
                                    if mobile {
                                        Theme::with_alpha(self.theme.text_muted, 185)
                                    } else {
                                        self.theme.ink()
                                    },
                                );
                                if d_resp.clicked() {
                                    open_menu = Some((
                                        track.path.clone(),
                                        Pos2::new(dots_rect.right() - 200.0, dots_rect.bottom() + 4.0),
                                    ));
                                    action_consumed = true;
                                }
                            } else {
                                ui.painter().text(
                                    Pos2::new(rect.right() - 10.0, rect.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    format_time(track.duration_secs),
                                    FontId::monospace(11.0),
                                    Theme::with_alpha(self.theme.text_dim, 140),
                                );
                            }

                            let text_left = thumb_rect.right() + 11.0;
                            let right_reserve = if show_heart { 68.0 } else { 46.0 };
                            let max_text_w = (rect.right() - text_left - right_reserve).max(56.0);

                            let title_color = if is_current {
                                accent
                            } else {
                                self.theme.ink_soft()
                            };
                            let title_galley = single_line_galley(
                                ui.painter(),
                                &track.title,
                                semibold_font(13.5),
                                title_color,
                                max_text_w,
                            );
                            ui.painter().galley(
                                Pos2::new(text_left, rect.top() + if mobile { 14.0 } else { 11.0 }),
                                title_galley,
                                title_color,
                            );

                            let sub_text = if track.has_lyrics {
                                format!("{} · LRC", track.artist)
                            } else {
                                track.artist.clone()
                            };
                            let sub_color = Theme::with_alpha(self.theme.text_dim, 155);
                            let sub_galley = single_line_galley(
                                ui.painter(),
                                &sub_text,
                                FontId::proportional(11.5),
                                sub_color,
                                max_text_w,
                            );
                            ui.painter().galley(
                                Pos2::new(text_left, rect.top() + if mobile { 34.0 } else { 31.0 }),
                                sub_galley,
                                sub_color,
                            );

                            if row_resp.secondary_clicked() {
                                if let Some(pos) = row_resp.interact_pointer_pos() {
                                    open_menu = Some((track.path.clone(), pos));
                                }
                            } else if row_resp.clicked() && !action_consumed && !suppress_tap {
                                clicked_idx = Some(idx);
                            }
                        }
                    });
                }

                if let Some(p) = fav_toggle_path {
                    self.store.toggle_favorite(&p);
                    self.sync_audio_queue();
                }
                if let Some(menu) = open_menu {
                    self.track_menu_path = Some(menu);
                }
                if let Some(idx) = clicked_idx {
                    self.track_menu_path = None;
                    self.play_track_by_index(idx);
                    if mobile {
                        self.mobile_tab = MobileTab::NowPlaying;
                    }
                }
            });
        if prev_filter != self.filter {
            self.sync_audio_queue();
        }
        if want_toggle_theme {
            self.toggle_theme(ui.ctx());
        }
    }

    fn ui_stage(&mut self, ui: &mut egui::Ui, mobile: bool) {
        let accent = self.theme.dynamic_accent;
        let current = self.current_track().cloned();
        let pos = self.audio.position_secs();

        if mobile {
            // Dedicated Now Playing page header with clean Back button to Library
            ui.horizontal(|ui| {
                let (brect, bresp) =
                    ui.allocate_exact_size(Vec2::new(92.0, 30.0), Sense::click());
                ui.painter().rect(
                    brect,
                    CornerRadius::same(15),
                    self.theme.pill_fill(bresp.hovered()),
                    Stroke::new(1.0, self.theme.card_stroke()),
                    egui::StrokeKind::Inside,
                );
                icons::draw_chevron_left(
                    ui.painter(),
                    Pos2::new(brect.left() + 15.0, brect.center().y),
                    13.0,
                    self.theme.ink(),
                );
                ui.painter().text(
                    Pos2::new(brect.left() + 26.0, brect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Library",
                    semibold_font(12.5),
                    self.theme.ink(),
                );
                if bresp.clicked() {
                    self.mobile_tab = MobileTab::Library;
                }
            });
            ui.add_space(6.0);
        }

        if self.focus_mode && !mobile {
            ui.columns(2, |cols| {
                cols[0].vertical_centered(|ui| {
                    let avail_h = ui.available_height();
                    ui.add_space((avail_h * 0.12).max(20.0));
                    let art_size = (ui.available_width() * 0.72).clamp(240.0, 360.0);
                    self.paint_cover_art(ui, art_size, 26.0, true);
                    ui.add_space(24.0);

                    if let Some(t) = &current {
                        ui.label(
                            RichText::new(&t.title)
                                .font(bold_font(28.0))
                                .color(self.theme.ink()),
                        );
                        ui.add_space(5.0);
                        ui.label(
                            RichText::new(format!("{}  —  {}", t.artist, t.album))
                                .font(semibold_font(15.0))
                                .color(Theme::with_alpha(self.theme.text_muted, 210)),
                        );
                        ui.add_space(12.0);
                        quality_pill(ui, &t.quality_badge(), accent, &self.theme);
                    }
                });

                self.ui_lyrics_pane(&mut cols[1], pos, true);
            });
        } else if mobile && self.current_lyrics.lines.is_empty() && !self.fetching_online_lyrics {
            // Centered Apple Music Now Playing when track has no lyrics on mobile
            ui.vertical_centered(|ui| {
                let avail_h = ui.available_height();
                ui.add_space((avail_h * 0.08).max(16.0));
                let art_size = (ui.available_width() * 0.72).clamp(210.0, 290.0);
                self.paint_cover_art(ui, art_size, 24.0, true);
                ui.add_space(22.0);

                if let Some(t) = &current {
                    ui.label(
                        RichText::new(&t.title)
                            .font(bold_font(23.0))
                            .color(self.theme.ink()),
                    );
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new(format!("{}  ·  {}", t.artist, t.album))
                            .font(semibold_font(14.0))
                            .color(Theme::with_alpha(self.theme.text_muted, 210)),
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        let pad = (ui.available_width() - 230.0).max(0.0) * 0.5;
                        ui.add_space(pad);
                        quality_pill(ui, &t.quality_badge(), accent, &self.theme);
                        ui.add_space(6.0);
                        let is_fav = self.store.is_favorite(&t.path);
                        let hresp = vector_icon_btn(
                            ui,
                            28.0,
                            false,
                            HEART_COLOR,
                            &self.theme,
                            |p, c, col| {
                                icons::draw_heart(
                                    p,
                                    c,
                                    16.0,
                                    is_fav,
                                    if is_fav { HEART_COLOR } else { col },
                                )
                            },
                        );
                        if hresp.clicked() {
                            self.store.toggle_favorite(&t.path);
                        }
                    });
                } else {
                    ui.label(
                        RichText::new("Pick a track to play")
                            .font(bold_font(20.0))
                            .color(self.theme.ink()),
                    );
                }
            });
        } else {
            ui.add_space(4.0);
            let art_sz = if mobile { 72.0 } else { 98.0 };
            ui.horizontal(|ui| {
                ui.add_space(if mobile { 4.0 } else { 12.0 });
                self.paint_cover_art(ui, art_sz, if mobile { 12.0 } else { 14.0 }, true);
                ui.add_space(if mobile { 14.0 } else { 20.0 });
                ui.vertical(|ui| {
                    if let Some(t) = &current {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&t.title)
                                    .font(bold_font(if mobile { 20.0 } else { 25.0 }))
                                    .color(self.theme.ink()),
                            );
                            ui.add_space(4.0);
                            let is_fav = self.store.is_favorite(&t.path);
                            let hresp = vector_icon_btn(
                                ui,
                                28.0,
                                false,
                                HEART_COLOR,
                                &self.theme,
                                |p, c, col| {
                                    icons::draw_heart(
                                        p,
                                        c,
                                        16.0,
                                        is_fav,
                                        if is_fav { HEART_COLOR } else { col },
                                    )
                                },
                            );
                            if hresp.on_hover_text("Favorite (F)").clicked() {
                                let liked = self.store.toggle_favorite(&t.path);
                                self.toast(if liked {
                                    "Added to Favorites"
                                } else {
                                    "Removed from Favorites"
                                });
                            }
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!("{}  ·  {}", t.artist, t.album))
                                .font(semibold_font(if mobile { 12.5 } else { 14.5 }))
                                .color(Theme::with_alpha(self.theme.text_muted, 210)),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let has_live_lrc = !self.current_lyrics.lines.is_empty();
                            if mobile {
                                let short_q = match (t.bit_depth, t.sample_rate) {
                                    (Some(b), Some(sr)) => {
                                        format!("{} · {}-bit/{:.1}k", t.codec, b, sr as f32 / 1000.0)
                                    }
                                    (None, Some(_)) if t.audio_bitrate.is_some() => {
                                        format!("{} · {}k", t.codec, t.audio_bitrate.unwrap())
                                    }
                                    _ => t.codec.clone(),
                                };
                                quality_pill(ui, &short_q, accent, &self.theme);
                                if t.has_lyrics || has_live_lrc {
                                    quality_pill(ui, "LRC", accent, &self.theme);
                                }
                                if self.store.eq.enabled {
                                    quality_pill(ui, "EQ", accent, &self.theme);
                                }
                            } else {
                                quality_pill(ui, &t.quality_badge(), accent, &self.theme);
                                if t.has_lyrics || has_live_lrc {
                                    quality_pill(ui, "SYNCED LYRICS", accent, &self.theme);
                                }
                                if self.store.eq.enabled {
                                    quality_pill(
                                        ui,
                                        &format!("EQ · {}", self.store.eq.preset.to_uppercase()),
                                        accent,
                                        &self.theme,
                                    );
                                }
                            }
                        });
                    } else {
                        ui.add_space(16.0);
                        ui.label(
                            RichText::new("Pick a track to play")
                                .font(bold_font(if mobile { 18.0 } else { 22.0 }))
                                .color(self.theme.ink()),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Tap any lyric line to jump straight to that moment")
                                .size(if mobile { 12.0 } else { 13.5 })
                                .color(Theme::with_alpha(self.theme.text_dim, 185)),
                        );
                    }
                });
            });

            ui.add_space(12.0);

            let div_rect = ui
                .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
                .0;
            ui.painter().line_segment(
                [
                    Pos2::new(div_rect.left() + 8.0, div_rect.center().y),
                    Pos2::new(div_rect.right() - 8.0, div_rect.center().y),
                ],
                Stroke::new(1.0, self.theme.card_stroke()),
            );

            ui.add_space(4.0);
            self.ui_lyrics_pane(ui, pos, false);
        }
    }

    fn ui_lyrics_pane(&mut self, ui: &mut egui::Ui, pos_secs: f32, large: bool) {
        let accent = self.theme.dynamic_accent;
        let (active_idx, active_frac) = self.current_lyrics.active_index(pos_secs);

        if active_idx != self.last_active_lyric {
            self.last_active_lyric = active_idx;
        }

        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 6,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());

                if self.current_lyrics.lines.is_empty() {
                    ui.centered_and_justified(|ui| {
                        let msg = if self.fetching_online_lyrics {
                            "Searching online lyrics..."
                        } else {
                            "No synced lyrics (.lrc) for this track"
                        };
                        ui.label(
                            RichText::new(msg)
                                .font(semibold_font(16.0))
                                .color(Theme::with_alpha(self.theme.text_dim, 130)),
                        );
                    });
                    return;
                }

                let lyrics_rect = ui.available_rect_before_wrap();
                if self.lyric_scroll.update(ui, lyrics_rect, self.lyric_max_offset)
                    || self.lyric_scroll.is_moving()
                {
                    self.user_scroll_until = Instant::now() + Duration::from_secs(4);
                }
                let suppress_lyric_tap = self.lyric_scroll.was_drag();

                let viewport_h = ui.available_height();
                let top_pad = viewport_h * 0.22;
                let bottom_pad = viewport_h * 0.45;
                let mut target_scroll_y: Option<f32> = None;
                let mut seek_to: Option<f32> = None;
                let has_ts = self.current_lyrics.has_timestamps;
                let auto_scrolling = Instant::now() >= self.user_scroll_until;

                let scroll_out = egui::ScrollArea::vertical()
                    .id_salt("synced_lyrics_scroll")
                    .drag_to_scroll(false)
                    .vertical_scroll_offset(self.lyric_scroll.offset)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(top_pad);
                        let content_top = ui.cursor().top() - top_pad;
                        let avail_w = ui.available_width();

                        for (i, line) in self.current_lyrics.lines.iter().enumerate() {
                            let is_active = active_idx == Some(i);
                            let dist = active_idx
                                .map(|a| (i as isize - a as isize).unsigned_abs())
                                .unwrap_or(99);
                            let is_past = active_idx.is_some_and(|a| i < a);

                            let display_text = if line.is_instrumental {
                                if is_active {
                                    let pulse = ((active_frac * 6.0) as usize) % 3;
                                    match pulse {
                                        0 => "●  ○  ○",
                                        1 => "●  ●  ○",
                                        _ => "●  ●  ●",
                                    }
                                    .to_string()
                                } else {
                                    "•  •  •".to_string()
                                }
                            } else {
                                line.text.clone()
                            };

                            let base_size = if large { 24.0 } else { 20.0 };
                            let font = if is_active {
                                bold_font(base_size + 7.0)
                            } else if dist == 1 {
                                semibold_font(base_size + 1.0)
                            } else {
                                semibold_font(base_size - 1.0)
                            };

                            let wrap_w = (avail_w - 66.0).max(140.0);
                            let inactive_base = if self.theme.is_light {
                                Color32::from_rgb(32, 28, 48)
                            } else {
                                Color32::from_rgb(235, 232, 248)
                            };
                            let base_color = if is_active {
                                self.theme.ink()
                            } else if is_past {
                                Theme::with_alpha(inactive_base, 80)
                            } else if dist == 1 {
                                Theme::with_alpha(inactive_base, 155)
                            } else if dist == 2 {
                                Theme::with_alpha(inactive_base, 110)
                            } else {
                                Theme::with_alpha(inactive_base, 72)
                            };

                            let galley = ui.painter().layout(
                                display_text.clone(),
                                font.clone(),
                                base_color,
                                wrap_w,
                            );
                            let text_h = galley.size().y;
                            let row_h = text_h + 16.0;
                            let line_y_start = ui.cursor().top() - content_top;

                            let (row_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(avail_w, row_h), Sense::click());

                            let hovered = resp.hovered() && has_ts;
                            if hovered {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                ui.painter().rect_filled(
                                    row_rect,
                                    CornerRadius::same(12),
                                    self.theme.pill_fill(false),
                                );
                                ui.painter().text(
                                    Pos2::new(row_rect.right() - 10.0, row_rect.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    format_time(line.time_secs),
                                    FontId::monospace(11.5),
                                    accent,
                                );
                            }

                            let text_pos = Pos2::new(row_rect.left() + 10.0, row_rect.top() + 8.0);
                            if is_active {
                                let shadow_galley = ui.painter().layout(
                                    display_text.clone(),
                                    font.clone(),
                                    Theme::with_alpha(accent, 55),
                                    wrap_w,
                                );
                                ui.painter().galley(
                                    text_pos + Vec2::new(0.0, 2.0),
                                    shadow_galley,
                                    Theme::with_alpha(accent, 55),
                                );
                                ui.painter().galley(text_pos, galley, self.theme.ink());
                                target_scroll_y =
                                    Some((line_y_start - viewport_h * 0.30).max(0.0));
                            } else if hovered {
                                let hover_col = self.theme.ink_soft();
                                let hover_galley = ui.painter().layout(
                                    display_text,
                                    font,
                                    hover_col,
                                    wrap_w,
                                );
                                ui.painter().galley(text_pos, hover_galley, hover_col);
                            } else {
                                ui.painter().galley(text_pos, galley, base_color);
                            }

                            if resp.clicked() && has_ts && !suppress_lyric_tap {
                                seek_to = Some(line.time_secs);
                            }

                            ui.add_space(if is_active { 10.0 } else { 6.0 });
                        }

                        ui.add_space(bottom_pad);
                    });

                self.lyric_max_offset =
                    (scroll_out.content_size.y - scroll_out.inner_rect.height()).max(0.0);

                if auto_scrolling {
                    if let Some(target) = target_scroll_y {
                        let dt = ui.input(|i| i.unstable_dt).clamp(0.001, 0.05);
                        let alpha = 1.0 - (-8.5 * dt).exp();
                        self.lyric_scroll.offset += (target - self.lyric_scroll.offset) * alpha;
                    }
                }

                if let Some(ts) = seek_to {
                    self.audio.seek(ts);
                    self.lyric_scroll.vel = 0.0;
                    self.user_scroll_until = Instant::now() - Duration::from_secs(1);
                }
            });
    }

    fn paint_cover_art(&self, ui: &mut egui::Ui, size: f32, rounding: f32, with_glow: bool) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let accent = self.theme.dynamic_accent;
        let energy = self.audio.energy();

        if with_glow {
            let center = rect.center() + Vec2::new(0.0, 4.0);
            for step in 0..6 {
                let frac = step as f32 / 5.0;
                let r = size * (0.48 + frac * 0.24 + energy * 0.04);
                let a = ((1.0 - frac).powi(2) * (16.0 + energy * 12.0)) as u8;
                if a > 0 {
                    ui.painter()
                        .circle_filled(center, r, Theme::with_alpha(accent, a));
                }
            }
        }

        ui.painter().rect_filled(
            rect.translate(Vec2::new(0.0, 5.0)),
            CornerRadius::same(rounding as u8),
            Color32::from_rgba_unmultiplied(0, 0, 0, if self.theme.is_light { 36 } else { 95 }),
        );

        if let Some(tex) = &self.cover_tex {
            ui.painter().image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(rounding as u8),
                if self.theme.is_light {
                    Color32::from_rgba_unmultiplied(232, 229, 242, 235)
                } else {
                    Color32::from_rgba_unmultiplied(30, 28, 38, 210)
                },
            );
            icons::draw_music_note(ui.painter(), rect.center(), size * 0.42, accent);
        }
    }

    /// Compact, touch-friendly mobile dock for Android / portrait viewports.
    fn ui_mobile_dock(&mut self, ui: &mut egui::Ui) {
        let accent = self.theme.dynamic_accent;
        let current = self.current_track().cloned();
        let pos = self.audio.position_secs();
        let dur = current
            .as_ref()
            .map(|t| t.duration_secs)
            .unwrap_or(0.0)
            .max(0.01);

        egui::Frame::NONE
            .fill(self.theme.dock_fill())
            .stroke(Stroke::new(1.0, self.theme.card_stroke()))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                let total_w = ui.available_width();
                ui.set_width(total_w);

                // Scrubber row
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format_time(pos))
                            .font(FontId::monospace(10.5))
                            .color(Theme::with_alpha(self.theme.text_dim, 180)),
                    );
                    let bar_w = (total_w - 78.0).max(100.0);
                    let frac = (pos / dur).clamp(0.0, 1.0);
                    if let Some(nf) = scrubber_bar(ui, bar_w, frac, Some(dur), accent, &self.theme) {
                        self.audio.seek(nf * dur);
                    }
                    ui.label(
                        RichText::new(format_time(dur))
                            .font(FontId::monospace(10.5))
                            .color(Theme::with_alpha(self.theme.text_dim, 180)),
                    );
                });

                ui.add_space(6.0);

                // Transport buttons centered + EQ on right
                let (row_rect, _) =
                    ui.allocate_exact_size(Vec2::new(total_w, 40.0), Sense::hover());

                let cluster_w = 34.0 * 4.0 + 40.0 + 10.0 * 4.0;
                let btn_rect = Rect::from_center_size(row_rect.center(), Vec2::new(cluster_w, 40.0));
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(btn_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if vector_icon_btn(ui, 34.0, self.shuffle, accent, &self.theme, |p, c, col| {
                            icons::draw_shuffle(p, c, 17.0, col)
                        })
                        .clicked()
                        {
                            self.shuffle = !self.shuffle;
                            self.audio.set_modes(self.shuffle, self.repeat);
                        }
                        if vector_icon_btn(ui, 34.0, false, accent, &self.theme, |p, c, col| {
                            icons::draw_prev(p, c, 17.0, col)
                        })
                        .clicked()
                        {
                            self.play_prev();
                        }

                        let (play_rect, play_resp) =
                            ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
                        let fill = if self.theme.is_light {
                            Theme::blend(accent, self.theme.play_btn_bg(), 0.55)
                        } else {
                            Theme::blend(accent, Color32::WHITE, 0.35)
                        };
                        ui.painter().circle_filled(play_rect.center(), 20.0, fill);
                        let icon_col = self.theme.play_btn_fg();
                        if self.audio.is_playing() {
                            icons::draw_pause(ui.painter(), play_rect.center(), 16.0, icon_col);
                        } else {
                            icons::draw_play(ui.painter(), play_rect.center(), 16.0, icon_col);
                        }
                        if play_resp.clicked() {
                            if self.current_path.is_none() {
                                if let Some(first) = self.filtered_indices().first().copied() {
                                    self.play_track_by_index(first);
                                }
                            } else {
                                self.audio.toggle_pause();
                            }
                        }

                        if vector_icon_btn(ui, 34.0, false, accent, &self.theme, |p, c, col| {
                            icons::draw_next(p, c, 17.0, col)
                        })
                        .clicked()
                        {
                            self.play_next(true);
                        }
                        let rep_on = self.repeat != RepeatMode::Off;
                        let rep_one = self.repeat == RepeatMode::One;
                        if vector_icon_btn(ui, 34.0, rep_on, accent, &self.theme, |p, c, col| {
                            icons::draw_repeat(p, c, 17.0, col, rep_one)
                        })
                        .clicked()
                        {
                            self.repeat = self.repeat.cycle();
                            self.audio.set_modes(self.shuffle, self.repeat);
                        }
                    },
                );

                // EQ button on far right
                let eq_rect = Rect::from_center_size(
                    Pos2::new(row_rect.right() - 18.0, row_rect.center().y),
                    Vec2::splat(32.0),
                );
                ui.allocate_new_ui(UiBuilder::new().max_rect(eq_rect), |ui| {
                    let eq_active = self.show_eq || self.store.eq.enabled;
                    if vector_icon_btn(ui, 32.0, eq_active, accent, &self.theme, |p, c, col| {
                        icons::draw_eq_sliders(p, c, 16.0, col)
                    })
                    .clicked()
                    {
                        self.show_eq = !self.show_eq;
                        if self.show_eq {
                            self.show_folders = false;
                        }
                    }
                });
            });
    }

    /// Sleek Spotify-style mini-player bar on the Library page; tap to open Now Playing page.
    fn ui_mobile_mini_player(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.current_track().cloned() else {
            return;
        };
        let accent = self.theme.dynamic_accent;
        let pos = self.audio.position_secs();
        let dur = current.duration_secs.max(0.01);
        let frac = (pos / dur).clamp(0.0, 1.0);

        let mut open_player = false;
        let mut toggle_play = false;
        let mut go_next = false;

        egui::Frame::NONE
            .fill(self.theme.dock_fill())
            .stroke(Stroke::new(1.0, self.theme.card_stroke()))
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let (bar_rect, bar_resp) =
                    ui.allocate_exact_size(Vec2::new(total_w, 46.0), Sense::click());

                // Cover art thumbnail on left
                let art_rect = Rect::from_min_size(
                    Pos2::new(bar_rect.left(), bar_rect.center().y - 21.0),
                    Vec2::splat(42.0),
                );
                if let Some(tex) = self.thumbs.get(&current.path).or(self.cover_tex.as_ref()) {
                    ui.painter().image(
                        tex.id(),
                        art_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    ui.painter().rect_filled(
                        art_rect,
                        CornerRadius::same(9),
                        self.theme.pill_fill(false),
                    );
                    icons::draw_music_note(ui.painter(), art_rect.center(), 20.0, accent);
                }

                // Right-side quick controls: Play/Pause + Next
                let next_rect = Rect::from_center_size(
                    Pos2::new(bar_rect.right() - 18.0, bar_rect.center().y),
                    Vec2::splat(34.0),
                );
                let play_rect = Rect::from_center_size(
                    Pos2::new(bar_rect.right() - 56.0, bar_rect.center().y),
                    Vec2::splat(36.0),
                );

                let play_resp =
                    ui.interact(play_rect, ui.id().with("mini_play"), Sense::click());
                let next_resp =
                    ui.interact(next_rect, ui.id().with("mini_next"), Sense::click());

                let fill = if self.theme.is_light {
                    Theme::blend(accent, self.theme.play_btn_bg(), 0.55)
                } else {
                    Theme::blend(accent, Color32::WHITE, 0.35)
                };
                ui.painter().circle_filled(play_rect.center(), 17.0, fill);
                let icon_col = self.theme.play_btn_fg();
                if self.audio.is_playing() {
                    icons::draw_pause(ui.painter(), play_rect.center(), 14.0, icon_col);
                } else {
                    icons::draw_play(ui.painter(), play_rect.center(), 14.0, icon_col);
                }
                icons::draw_next(ui.painter(), next_rect.center(), 16.0, self.theme.ink());

                if play_resp.clicked() {
                    toggle_play = true;
                } else if next_resp.clicked() {
                    go_next = true;
                } else if bar_resp.clicked() {
                    open_player = true;
                }

                // Song title + artist
                let text_left = art_rect.right() + 10.0;
                let max_text_w = (play_rect.left() - text_left - 8.0).max(40.0);
                let tg = single_line_galley(
                    ui.painter(),
                    &current.title,
                    semibold_font(13.5),
                    self.theme.ink(),
                    max_text_w,
                );
                ui.painter().galley(
                    Pos2::new(text_left, bar_rect.top() + 6.0),
                    tg,
                    self.theme.ink(),
                );
                let ag = single_line_galley(
                    ui.painter(),
                    &current.artist,
                    FontId::proportional(11.5),
                    Theme::with_alpha(self.theme.text_dim, 175),
                    max_text_w,
                );
                ui.painter().galley(
                    Pos2::new(text_left, bar_rect.top() + 24.0),
                    ag,
                    Theme::with_alpha(self.theme.text_dim, 175),
                );

                // Subtle bottom progress hairline inside mini-player
                let prog_y = bar_rect.bottom() + 2.0;
                let prog_bg = Rect::from_min_max(
                    Pos2::new(bar_rect.left() + 4.0, prog_y),
                    Pos2::new(bar_rect.right() - 4.0, prog_y + 2.0),
                );
                ui.painter()
                    .rect_filled(prog_bg, CornerRadius::same(1), self.theme.scrubber_track());
                let prog_fg = Rect::from_min_size(
                    prog_bg.min,
                    Vec2::new(prog_bg.width() * frac, 2.0),
                );
                ui.painter()
                    .rect_filled(prog_fg, CornerRadius::same(1), accent);
            });

        if toggle_play {
            self.audio.toggle_pause();
        } else if go_next {
            self.play_next(true);
        } else if open_player {
            self.mobile_tab = MobileTab::NowPlaying;
        }
    }

    /// Mathematically dead-center 3-zone desktop transport dock.
    fn ui_transport_dock(&mut self, ui: &mut egui::Ui) {
        let accent = self.theme.dynamic_accent;
        let current = self.current_track().cloned();
        let pos = self.audio.position_secs();
        let dur = current
            .as_ref()
            .map(|t| t.duration_secs)
            .unwrap_or(0.0)
            .max(0.01);

        egui::Frame::NONE
            .fill(self.theme.dock_fill())
            .stroke(Stroke::new(1.0, self.theme.card_stroke()))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(egui::Margin::symmetric(18, 12))
            .show(ui, |ui| {
                let total_w = ui.available_width();
                let dock_h = 56.0;
                let (dock_rect, _) =
                    ui.allocate_exact_size(Vec2::new(total_w, dock_h), Sense::hover());

                let side_w = (total_w * 0.27).clamp(185.0, 265.0);
                let center_w = (total_w - side_w * 2.0 - 24.0).clamp(240.0, 560.0);

                let left_rect = Rect::from_min_size(dock_rect.min, Vec2::new(side_w, dock_h));
                let center_rect = Rect::from_center_size(
                    Pos2::new(dock_rect.center().x, dock_rect.center().y),
                    Vec2::new(center_w, dock_h),
                );
                let right_rect = Rect::from_min_size(
                    Pos2::new(dock_rect.right() - side_w, dock_rect.top()),
                    Vec2::new(side_w, dock_h),
                );

                // LEFT ZONE
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        self.paint_cover_art(ui, 46.0, 9.0, false);
                        ui.add_space(10.0);

                        let text_w = (side_w - 94.0).max(60.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_w, 44.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.add_space(4.0);
                                if let Some(t) = &current {
                                    let tg = single_line_galley(
                                        ui.painter(),
                                        &t.title,
                                        semibold_font(13.5),
                                        self.theme.ink(),
                                        text_w,
                                    );
                                    let (tr, _) = ui.allocate_exact_size(
                                        Vec2::new(text_w, 18.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().galley(tr.min, tg, self.theme.ink());

                                    let ag = single_line_galley(
                                        ui.painter(),
                                        &t.artist,
                                        FontId::proportional(11.5),
                                        Theme::with_alpha(self.theme.text_dim, 165),
                                        text_w,
                                    );
                                    let (ar, _) = ui.allocate_exact_size(
                                        Vec2::new(text_w, 16.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().galley(
                                        ar.min,
                                        ag,
                                        Theme::with_alpha(self.theme.text_dim, 165),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("Not Playing")
                                            .font(semibold_font(13.0))
                                            .color(Theme::with_alpha(self.theme.text_dim, 145)),
                                    );
                                }
                            },
                        );

                        if let Some(t) = &current {
                            let is_fav = self.store.is_favorite(&t.path);
                            let hresp = vector_icon_btn(
                                ui,
                                28.0,
                                false,
                                HEART_COLOR,
                                &self.theme,
                                |p, c, col| {
                                    icons::draw_heart(
                                        p,
                                        c,
                                        15.0,
                                        is_fav,
                                        if is_fav { HEART_COLOR } else { col },
                                    )
                                },
                            );
                            if hresp.on_hover_text("Favorite (F)").clicked() {
                                self.store.toggle_favorite(&t.path);
                            }
                        }
                    },
                );

                // CENTER ZONE
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(center_rect)
                        .layout(Layout::top_down(Align::Center)),
                    |ui| {
                        let cluster_w = 30.0 * 4.0 + 36.0 + 12.0 * 4.0;
                        let btn_rect = Rect::from_center_size(
                            Pos2::new(center_rect.center().x, center_rect.top() + 18.0),
                            Vec2::new(cluster_w, 36.0),
                        );
                        ui.allocate_new_ui(
                            UiBuilder::new()
                                .max_rect(btn_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;

                                let shuf_resp = vector_icon_btn(
                                    ui,
                                    30.0,
                                    self.shuffle,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_shuffle(p, c, 16.0, col),
                                );
                                if shuf_resp.on_hover_text("Shuffle (S)").clicked() {
                                    self.shuffle = !self.shuffle;
                                    self.audio.set_modes(self.shuffle, self.repeat);
                                }

                                let prev_resp = vector_icon_btn(
                                    ui,
                                    30.0,
                                    false,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_prev(p, c, 16.0, col),
                                );
                                if prev_resp.on_hover_text("Previous (P)").clicked() {
                                    self.play_prev();
                                }

                                let (play_rect, play_resp) =
                                    ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
                                if play_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let fill = if play_resp.hovered() {
                                    self.theme.play_btn_bg()
                                } else if self.theme.is_light {
                                    Theme::blend(accent, self.theme.play_btn_bg(), 0.55)
                                } else {
                                    Theme::blend(accent, Color32::WHITE, 0.35)
                                };
                                ui.painter().circle_filled(play_rect.center(), 18.0, fill);
                                let icon_col = self.theme.play_btn_fg();
                                if self.audio.is_playing() {
                                    icons::draw_pause(
                                        ui.painter(),
                                        play_rect.center(),
                                        15.0,
                                        icon_col,
                                    );
                                } else {
                                    icons::draw_play(
                                        ui.painter(),
                                        play_rect.center(),
                                        15.0,
                                        icon_col,
                                    );
                                }
                                if play_resp.on_hover_text("Play / Pause (Space)").clicked() {
                                    if self.current_path.is_none() {
                                        if let Some(first) = self.filtered_indices().first().copied()
                                        {
                                            self.play_track_by_index(first);
                                        }
                                    } else {
                                        self.audio.toggle_pause();
                                    }
                                }

                                let next_resp = vector_icon_btn(
                                    ui,
                                    30.0,
                                    false,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_next(p, c, 16.0, col),
                                );
                                if next_resp.on_hover_text("Next (N)").clicked() {
                                    self.play_next(true);
                                }

                                let rep_on = self.repeat != RepeatMode::Off;
                                let rep_one = self.repeat == RepeatMode::One;
                                let rep_resp = vector_icon_btn(
                                    ui,
                                    30.0,
                                    rep_on,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_repeat(p, c, 16.0, col, rep_one),
                                );
                                if rep_resp.on_hover_text("Repeat (R)").clicked() {
                                    self.repeat = self.repeat.cycle();
                                    self.audio.set_modes(self.shuffle, self.repeat);
                                }
                            },
                        );

                        let scrub_row_rect = Rect::from_min_size(
                            Pos2::new(center_rect.left(), center_rect.bottom() - 18.0),
                            Vec2::new(center_w, 18.0),
                        );
                        ui.allocate_new_ui(
                            UiBuilder::new()
                                .max_rect(scrub_row_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(
                                    RichText::new(format_time(pos))
                                        .font(FontId::monospace(11.0))
                                        .color(Theme::with_alpha(self.theme.text_dim, 180)),
                                );
                                let bar_w = (center_w - 86.0).max(120.0);
                                let frac = (pos / dur).clamp(0.0, 1.0);
                                if let Some(new_frac) =
                                    scrubber_bar(ui, bar_w, frac, Some(dur), accent, &self.theme)
                                {
                                    self.audio.seek(new_frac * dur);
                                }
                                ui.label(
                                    RichText::new(format_time(dur))
                                        .font(FontId::monospace(11.0))
                                        .color(Theme::with_alpha(self.theme.text_dim, 180)),
                                );
                            },
                        );
                    },
                );

                // RIGHT ZONE
                ui.allocate_new_ui(
                    UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let mut vol = if self.muted { 0.0 } else { self.audio.volume() };
                        if let Some(new_vol) =
                            scrubber_bar(ui, 82.0, vol, None, accent, &self.theme)
                        {
                            self.muted = false;
                            vol = new_vol;
                            self.audio.set_volume(vol);
                        }

                        let muted = self.muted;
                        let vol_resp = vector_icon_btn(
                            ui,
                            28.0,
                            false,
                            accent,
                            &self.theme,
                            |p, c, col| icons::draw_volume(p, c, 16.0, vol, muted, col),
                        );
                        if vol_resp.on_hover_text("Mute / Unmute").clicked() {
                            if self.muted {
                                self.muted = false;
                                self.audio.set_volume(self.pre_mute_volume);
                            } else {
                                self.pre_mute_volume = self.audio.volume();
                                self.muted = true;
                                self.audio.set_volume(0.0);
                            }
                        }

                        let focused = self.focus_mode;
                        let focus_resp = vector_icon_btn(
                            ui,
                            28.0,
                            focused,
                            accent,
                            &self.theme,
                            |p, c, col| icons::draw_focus_toggle(p, c, 15.0, focused, col),
                        );
                        if focus_resp.on_hover_text("Focus Lyrics Mode (L)").clicked() {
                            self.focus_mode = !self.focus_mode;
                        }

                        let eq_active = self.show_eq || self.store.eq.enabled;
                        let eq_resp = vector_icon_btn(
                            ui,
                            28.0,
                            eq_active,
                            accent,
                            &self.theme,
                            |p, c, col| icons::draw_eq_sliders(p, c, 15.0, col),
                        );
                        if eq_resp.on_hover_text("10-Band Equalizer (E)").clicked() {
                            self.show_eq = !self.show_eq;
                            if self.show_eq {
                                self.show_folders = false;
                            }
                        }
                    },
                );
            });
    }

    fn ui_eq_modal(&mut self, ctx: &egui::Context) {
        if !self.show_eq {
            return;
        }
        let accent = self.theme.dynamic_accent;
        let screen = ctx.screen_rect();

        egui::Area::new(egui::Id::new("eq_scrim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(6, 5, 10, 145));
                if resp.clicked() {
                    self.show_eq = false;
                }
            });

        let modal_w = 620.0f32.min(screen.width() - 28.0);
        let modal_h = 370.0;
        let pos = Pos2::new(
            screen.center().x - modal_w * 0.5,
            (screen.center().y - modal_h * 0.5 - 12.0).max(24.0),
        );

        let mut changed = false;
        egui::Area::new(egui::Id::new("eq_modal"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(self.theme.modal_fill())
                    .stroke(Stroke::new(1.0, self.theme.strong_stroke()))
                    .corner_radius(CornerRadius::same(22))
                    .inner_margin(egui::Margin::same(20))
                    .show(ui, |ui| {
                        let inner_w = modal_w - 40.0;
                        ui.set_width(inner_w);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Equalizer")
                                    .font(bold_font(20.0))
                                    .color(self.theme.ink()),
                            );
                            ui.add_space(10.0);
                            let on_lbl = if self.store.eq.enabled { "ON" } else { "OFF" };
                            if pill_button(ui, on_lbl, self.store.eq.enabled, accent, &self.theme)
                                .clicked()
                            {
                                self.store.eq.enabled = !self.store.eq.enabled;
                                changed = true;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let close = vector_icon_btn(
                                    ui,
                                    28.0,
                                    false,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_close(p, c, 15.0, col),
                                );
                                if close.clicked() {
                                    self.show_eq = false;
                                }
                            });
                        });

                        ui.add_space(12.0);

                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for preset in EQ_PRESETS {
                                let active = self.store.eq.preset == preset.name;
                                if pill_button(ui, preset.name, active, accent, &self.theme)
                                    .clicked()
                                {
                                    self.store.eq.enabled = preset.name != "Flat";
                                    self.store.eq.preamp_db = preset.preamp_db;
                                    self.store.eq.gains_db = preset.gains_db;
                                    self.store.eq.preset = preset.name.to_string();
                                    changed = true;
                                }
                            }
                        });

                        ui.add_space(16.0);

                        let fader_h = 156.0;
                        let col_w = inner_w / EQ_BANDS as f32;
                        let (grid_rect, _) = ui.allocate_exact_size(
                            Vec2::new(inner_w, fader_h + 46.0),
                            Sense::hover(),
                        );

                        let track_top = grid_rect.top() + 22.0;
                        let track_bot = track_top + fader_h;
                        let track_mid = (track_top + track_bot) * 0.5;
                        ui.painter().line_segment(
                            [
                                Pos2::new(grid_rect.left() + 6.0, track_mid),
                                Pos2::new(grid_rect.right() - 6.0, track_mid),
                            ],
                            Stroke::new(1.0, self.theme.card_stroke()),
                        );

                        for band in 0..EQ_BANDS {
                            let cx = grid_rect.left() + col_w * (band as f32 + 0.5);
                            let gain = self.store.eq.gains_db[band];
                            let norm = ((gain + 12.0) / 24.0).clamp(0.0, 1.0);
                            let knob_y = track_bot - norm * fader_h;

                            let db_str = if gain.abs() < 0.05 {
                                "0".to_string()
                            } else if gain > 0.0 {
                                format!("+{:.1}", gain)
                            } else {
                                format!("{:.1}", gain)
                            };
                            ui.painter().text(
                                Pos2::new(cx, grid_rect.top() + 8.0),
                                egui::Align2::CENTER_CENTER,
                                db_str,
                                FontId::monospace(9.5),
                                if self.store.eq.enabled && gain.abs() >= 0.1 {
                                    accent
                                } else {
                                    Theme::with_alpha(self.theme.text_dim, 145)
                                },
                            );

                            let hit = Rect::from_min_max(
                                Pos2::new(cx - (col_w * 0.45).max(14.0), track_top - 6.0),
                                Pos2::new(cx + (col_w * 0.45).max(14.0), track_bot + 6.0),
                            );
                            let resp = ui.interact(
                                hit,
                                ui.id().with(("eq_band", band)),
                                Sense::click_and_drag(),
                            );
                            if resp.hovered() || resp.dragged() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.double_clicked() {
                                self.store.eq.gains_db[band] = 0.0;
                                self.store.eq.preset = "Custom".to_string();
                                changed = true;
                            } else if (resp.clicked() || resp.dragged())
                                && resp.interact_pointer_pos().is_some()
                            {
                                let py = resp.interact_pointer_pos().unwrap().y;
                                let new_norm = ((track_bot - py) / fader_h).clamp(0.0, 1.0);
                                let new_db = (new_norm * 24.0 - 12.0) * 2.0;
                                self.store.eq.gains_db[band] = new_db.round() * 0.5;
                                self.store.eq.enabled = true;
                                self.store.eq.preset = "Custom".to_string();
                                changed = true;
                            }

                            let groove = Rect::from_min_max(
                                Pos2::new(cx - 2.5, track_top),
                                Pos2::new(cx + 2.5, track_bot),
                            );
                            ui.painter().rect_filled(
                                groove,
                                CornerRadius::same(3),
                                self.theme.scrubber_track(),
                            );

                            let fill_top = knob_y.min(track_mid);
                            let fill_bot = knob_y.max(track_mid);
                            let fill_rect = Rect::from_min_max(
                                Pos2::new(cx - 3.0, fill_top),
                                Pos2::new(cx + 3.0, fill_bot),
                            );
                            let fill_col = if self.store.eq.enabled {
                                accent
                            } else {
                                Theme::with_alpha(self.theme.text_dim, 90)
                            };
                            ui.painter()
                                .rect_filled(fill_rect, CornerRadius::same(3), fill_col);

                            ui.painter().circle_filled(
                                Pos2::new(cx, knob_y),
                                if resp.hovered() || resp.dragged() {
                                    7.5
                                } else {
                                    6.0
                                },
                                if self.store.eq.enabled {
                                    self.theme.ink()
                                } else {
                                    Theme::with_alpha(self.theme.text_dim, 160)
                                },
                            );

                            ui.painter().text(
                                Pos2::new(cx, track_bot + 16.0),
                                egui::Align2::CENTER_CENTER,
                                EQ_LABELS[band],
                                FontId::monospace(10.0),
                                Theme::with_alpha(self.theme.text_muted, 185),
                            );
                        }

                        ui.add_space(12.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Preamp {:+.1} dB", self.store.eq.preamp_db))
                                    .font(FontId::monospace(11.0))
                                    .color(self.theme.text_muted),
                            );
                            ui.add_space(6.0);
                            let pre_w = (inner_w - 220.0).clamp(80.0, 170.0);
                            let pre_frac = ((self.store.eq.preamp_db + 6.0) / 12.0).clamp(0.0, 1.0);
                            if let Some(nf) =
                                scrubber_bar(ui, pre_w, pre_frac, None, accent, &self.theme)
                            {
                                self.store.eq.preamp_db = ((nf * 12.0 - 6.0) * 2.0).round() * 0.5;
                                self.store.eq.preset = "Custom".to_string();
                                changed = true;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if pill_button(ui, "Reset Flat", false, accent, &self.theme)
                                    .clicked()
                                {
                                    self.store.eq.preamp_db = 0.0;
                                    self.store.eq.gains_db = [0.0; EQ_BANDS];
                                    self.store.eq.preset = "Flat".to_string();
                                    changed = true;
                                }
                            });
                        });
                    });
            });

        if changed {
            self.sync_eq_and_save();
        }
    }

    fn ui_folders_modal(&mut self, ctx: &egui::Context) {
        if !self.show_folders {
            return;
        }
        let accent = self.theme.dynamic_accent;
        let screen = ctx.screen_rect();

        egui::Area::new(egui::Id::new("folders_scrim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(6, 5, 10, 145));
                if resp.clicked() {
                    self.show_folders = false;
                }
            });

        let modal_w = 540.0f32.min(screen.width() - 28.0);
        let pos = Pos2::new(
            screen.center().x - modal_w * 0.5,
            (screen.center().y - 180.0).max(28.0),
        );

        let mut remove_idx: Option<usize> = None;
        let mut add_manual = false;

        egui::Area::new(egui::Id::new("folders_modal"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(self.theme.modal_fill())
                    .stroke(Stroke::new(1.0, self.theme.strong_stroke()))
                    .corner_radius(CornerRadius::same(22))
                    .inner_margin(egui::Margin::same(20))
                    .show(ui, |ui| {
                        ui.set_width(modal_w - 40.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Music Folders")
                                    .font(bold_font(20.0))
                                    .color(self.theme.ink()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let close = vector_icon_btn(
                                    ui,
                                    28.0,
                                    false,
                                    accent,
                                    &self.theme,
                                    |p, c, col| icons::draw_close(p, c, 15.0, col),
                                );
                                if close.clicked() {
                                    self.show_folders = false;
                                }
                            });
                        });

                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Watched folders are scanned automatically for FLAC/MP3/OGG/M4A + .lrc lyrics.",
                            )
                            .size(12.0)
                            .color(Theme::with_alpha(self.theme.text_dim, 165)),
                        );

                        ui.add_space(14.0);

                        let folders = self.store.music_folders.clone();
                        for (i, folder) in folders.iter().enumerate() {
                            egui::Frame::NONE
                                .fill(self.theme.subtle_fill())
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(egui::Margin::symmetric(12, 9))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let count = self
                                            .tracks
                                            .iter()
                                            .filter(|t| t.path.starts_with(folder))
                                            .count();
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(folder.display().to_string())
                                                    .font(semibold_font(12.5))
                                                    .color(self.theme.ink()),
                                            );
                                            ui.label(
                                                RichText::new(format!("{count} tracks"))
                                                    .size(11.0)
                                                    .color(Theme::with_alpha(
                                                        self.theme.text_dim,
                                                        150,
                                                    )),
                                            );
                                        });
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let rem = vector_icon_btn(
                                                ui,
                                                26.0,
                                                false,
                                                Color32::from_rgb(255, 130, 145),
                                                &self.theme,
                                                |p, c, col| icons::draw_close(p, c, 13.0, col),
                                            );
                                            if rem.on_hover_text("Remove folder").clicked() {
                                                remove_idx = Some(i);
                                            }
                                        });
                                    });
                                });
                            ui.add_space(6.0);
                        }

                        ui.add_space(10.0);

                        egui::Frame::NONE
                            .fill(self.theme.subtle_fill())
                            .stroke(Stroke::new(1.0, self.theme.card_stroke()))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    #[cfg(target_os = "windows")]
                                    let hint = r"C:\Users\You\Music";
                                    #[cfg(target_os = "android")]
                                    let hint = "/storage/emulated/0/Music";
                                    #[cfg(not(any(target_os = "windows", target_os = "android")))]
                                    let hint = "/path/to/music or ~/Music";

                                    let te = ui.add(
                                        egui::TextEdit::singleline(&mut self.manual_folder_input)
                                            .hint_text(hint)
                                            .font(FontId::monospace(12.0))
                                            .frame(false)
                                            .desired_width(ui.available_width() - 62.0),
                                    );
                                    let enter = te.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    if enter
                                        || pill_button(ui, "Add", true, accent, &self.theme)
                                            .clicked()
                                    {
                                        add_manual = true;
                                    }
                                });
                            });

                        ui.add_space(12.0);

                        ui.horizontal(|ui| {
                            #[cfg(not(target_os = "android"))]
                            {
                                let browse_lbl = if self.folder_picker_rx.is_some() {
                                    "Opening picker..."
                                } else {
                                    "Browse Folder..."
                                };
                                if pill_button(ui, browse_lbl, true, accent, &self.theme).clicked()
                                {
                                    self.spawn_native_folder_picker();
                                }
                            }
                            #[cfg(target_os = "android")]
                            {
                                if pill_button(ui, "+ /Music", false, accent, &self.theme).clicked()
                                {
                                    self.manual_folder_input =
                                        "/storage/emulated/0/Music".to_string();
                                    add_manual = true;
                                }
                                if pill_button(ui, "+ /Download", false, accent, &self.theme)
                                    .clicked()
                                {
                                    self.manual_folder_input =
                                        "/storage/emulated/0/Download".to_string();
                                    add_manual = true;
                                }
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if pill_button(ui, "Rescan Now", false, accent, &self.theme)
                                    .clicked()
                                {
                                    self.trigger_background_scan();
                                    self.toast("Rescanning folders...");
                                }
                            });
                        });
                    });
            });

        if let Some(idx) = remove_idx {
            self.store.remove_folder(idx);
            self.toast("Removed folder");
            self.trigger_background_scan();
        }
        if add_manual && !self.manual_folder_input.trim().is_empty() {
            let input = self.manual_folder_input.clone();
            match self.store.add_folder(&input) {
                Ok(_) => {
                    self.manual_folder_input.clear();
                    self.toast("Added folder");
                    self.trigger_background_scan();
                }
                Err(err) => self.toast(err),
            }
        }
    }

    fn ui_track_context_menu(&mut self, ctx: &egui::Context) {
        let Some((track_path, raw_pos)) = self.track_menu_path.clone() else {
            return;
        };
        let accent = self.theme.dynamic_accent;
        let screen = ctx.screen_rect();
        let menu_w = 220.0;
        let x = raw_pos.x.min(screen.right() - menu_w - 16.0).max(12.0);
        let y = raw_pos.y.min(screen.bottom() - 220.0).max(12.0);

        let mut close_menu = false;

        egui::Area::new(egui::Id::new("track_menu_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
                if r.clicked() || r.secondary_clicked() {
                    close_menu = true;
                }
            });

        egui::Area::new(egui::Id::new("track_context_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(x, y))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(self.theme.modal_fill())
                    .stroke(Stroke::new(1.0, self.theme.strong_stroke()))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(menu_w);
                        ui.spacing_mut().item_spacing.y = 3.0;

                        let is_fav = self.store.is_favorite(&track_path);
                        let fav_label = if is_fav {
                            "Remove from Favorites"
                        } else {
                            "Add to Favorites"
                        };
                        if menu_row(ui, fav_label, is_fav, HEART_COLOR, &self.theme).clicked() {
                            self.store.toggle_favorite(&track_path);
                            self.sync_audio_queue();
                            close_menu = true;
                        }

                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("PLAYLISTS")
                                .font(bold_font(10.0))
                                .color(Theme::with_alpha(self.theme.text_dim, 150)),
                        );

                        let pls: Vec<String> =
                            self.store.playlists.iter().map(|p| p.name.clone()).collect();
                        if pls.is_empty() {
                            ui.label(
                                RichText::new("No custom playlists yet")
                                    .size(11.5)
                                    .color(Theme::with_alpha(self.theme.text_dim, 140)),
                            );
                        } else {
                            for name in pls {
                                let in_pl = self.store.playlist_contains(&name, &track_path);
                                let lbl = if in_pl {
                                    format!("✓  {name}")
                                } else {
                                    format!("+  {name}")
                                };
                                if menu_row(ui, &lbl, in_pl, accent, &self.theme).clicked() {
                                    let added =
                                        self.store.toggle_track_in_playlist(&name, &track_path);
                                    self.sync_audio_queue();
                                    self.toast(if added {
                                        format!("Added to \"{name}\"")
                                    } else {
                                        format!("Removed from \"{name}\"")
                                    });
                                    close_menu = true;
                                }
                            }
                        }

                        ui.add_space(4.0);
                        if menu_row(ui, "+ New Playlist...", false, accent, &self.theme).clicked() {
                            self.creating_playlist = true;
                            self.new_playlist_name.clear();
                            close_menu = true;
                        }
                    });
            });

        if close_menu {
            self.track_menu_path = None;
        }
    }
}

impl eframe::App for DystopiaApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background_scan();
        self.poll_track_visuals(ctx);
        self.poll_thumbs(ctx);
        self.poll_folder_picker();
        self.poll_system_media();
        self.handle_shortcuts(ctx);

        #[cfg(target_os = "android")]
        {
            if media_controls::take_android_back_pressed() {
                if self.track_menu_path.is_some() {
                    self.track_menu_path = None;
                } else if self.show_eq {
                    self.show_eq = false;
                } else if self.show_folders {
                    self.show_folders = false;
                } else if self.creating_playlist {
                    self.creating_playlist = false;
                } else if self.mobile_tab == MobileTab::NowPlaying {
                    self.mobile_tab = MobileTab::Library;
                } else if !self.search_query.is_empty() {
                    self.search_query.clear();
                } else if self.filter != LibraryFilter::All {
                    self.filter = LibraryFilter::All;
                    self.sync_audio_queue();
                }
            }
            let can_back = self.track_menu_path.is_some()
                || self.show_eq
                || self.show_folders
                || self.creating_playlist
                || self.mobile_tab == MobileTab::NowPlaying
                || !self.search_query.is_empty()
                || self.filter != LibraryFilter::All;
            media_controls::set_android_can_go_back(can_back);
        }

        if let Some(err) = self.audio.take_error() {
            self.toast(err);
        }

        if let Some((shuf, rep)) = self.audio.poll_background_mode_change() {
            self.shuffle = shuf;
            self.repeat = rep;
        }

        if let Some(new_path) = self.audio.poll_background_track_change() {
            if self.current_path.as_ref() != Some(&new_path) {
                self.current_path = Some(new_path.clone());
                if let Some(track) = self.tracks.iter().find(|t| t.path == new_path).cloned() {
                    self.media.set_metadata(
                        &track.title,
                        &track.artist,
                        &track.album,
                        track.duration_secs,
                        None,
                    );
                    self.media.set_playback(true, 0.0);
                    self.last_mpris_playing = Some(true);
                    self.last_mpris_sync = Instant::now();
                    self.request_track_visuals(&track);
                }
            }
        }

        self.theme.dynamic_accent =
            Theme::blend(self.theme.dynamic_accent, self.target_accent, 0.08);

        self.paint_ambient_backdrop(ctx);

        let mobile = ctx.screen_rect().width() < 700.0;
        #[cfg(target_os = "android")]
        let (safe_top, safe_bot) = (52i8, 32i8);
        #[cfg(not(target_os = "android"))]
        let (safe_top, safe_bot) = (14i8, 14i8);

        if mobile {
            match self.mobile_tab {
                MobileTab::Library => {
                    if self.current_path.is_some() {
                        egui::TopBottomPanel::bottom("mobile_mini_player")
                            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                                left: 12,
                                right: 12,
                                top: 4,
                                bottom: safe_bot,
                            }))
                            .show_separator_line(false)
                            .show(ctx, |ui| {
                                self.ui_mobile_mini_player(ui);
                            });
                    }
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: 12,
                            right: 12,
                            top: safe_top,
                            bottom: if self.current_path.is_some() {
                                6
                            } else {
                                safe_bot
                            },
                        }))
                        .show(ctx, |ui| {
                            self.ui_sidebar(ui, true);
                        });
                }
                MobileTab::NowPlaying => {
                    egui::TopBottomPanel::bottom("mobile_dock")
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: 12,
                            right: 12,
                            top: 4,
                            bottom: safe_bot,
                        }))
                        .show_separator_line(false)
                        .show(ctx, |ui| {
                            self.ui_mobile_dock(ui);
                        });

                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: 12,
                            right: 12,
                            top: safe_top,
                            bottom: 6,
                        }))
                        .show(ctx, |ui| {
                            self.ui_stage(ui, true);
                        });
                }
            }
        } else {
            egui::TopBottomPanel::bottom("transport_dock")
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: 16,
                    right: 16,
                    top: 4,
                    bottom: safe_bot,
                }))
                .show_separator_line(false)
                .show(ctx, |ui| {
                    self.ui_transport_dock(ui);
                });

            if !self.focus_mode {
                egui::SidePanel::left("library_sidebar")
                    .default_width(332.0)
                    .min_width(280.0)
                    .max_width(430.0)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                        left: 16,
                        right: 6,
                        top: safe_top,
                        bottom: 8,
                    }))
                    .show_separator_line(false)
                    .show(ctx, |ui| {
                        self.ui_sidebar(ui, false);
                    });
            }

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                    left: if self.focus_mode { 20 } else { 10 },
                    right: 18,
                    top: safe_top,
                    bottom: 8,
                }))
                .show(ctx, |ui| {
                    self.ui_stage(ui, false);
                });
        }

        self.ui_track_context_menu(ctx);
        self.ui_eq_modal(ctx);
        self.ui_folders_modal(ctx);

        if let Some((msg, until)) = &self.status_toast {
            if Instant::now() < *until {
                let screen = ctx.screen_rect();
                egui::Area::new(egui::Id::new("toast_overlay"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(Pos2::new(screen.center().x - 115.0, safe_top as f32 + 8.0))
                    .show(ctx, |ui| {
                        egui::Frame::NONE
                            .fill(self.theme.modal_fill())
                            .stroke(Stroke::new(
                                1.0,
                                Theme::with_alpha(self.theme.dynamic_accent, 145),
                            ))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(egui::Margin::symmetric(14, 7))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .font(semibold_font(12.5))
                                        .color(self.theme.ink()),
                                );
                            });
                    });
            } else {
                self.status_toast = None;
            }
        }

        if self.lib_scroll.is_moving() || self.lyric_scroll.is_moving() {
            ctx.request_repaint();
        } else if self.audio.is_playing()
            || self.thumb_rx.is_some()
            || self.art_rx.is_some()
            || self.online_lyrics_rx.is_some()
            || self.folder_picker_rx.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}

#[allow(dead_code)]
fn tab_button(
    ui: &mut egui::Ui,
    label: &str,
    width: f32,
    active: bool,
    accent: Color32,
    theme: &Theme,
) -> egui::Response {
    let text_color = if active {
        if theme.is_light {
            accent
        } else {
            Color32::WHITE
        }
    } else {
        Theme::with_alpha(theme.text_muted, 200)
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let fill = if active {
        Theme::with_alpha(accent, if theme.is_light { 34 } else { 45 })
    } else {
        theme.subtle_fill()
    };
    let stroke = if active {
        Stroke::new(1.0, Theme::with_alpha(accent, 130))
    } else {
        Stroke::NONE
    };
    ui.painter()
        .rect(rect, CornerRadius::same(11), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        semibold_font(12.0),
        text_color,
    );
    resp
}

fn menu_row(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    accent: Color32,
    theme: &Theme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(8), theme.pill_fill(true));
    }
    let col = if active { accent } else { theme.ink() };
    ui.painter().text(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        semibold_font(12.0),
        col,
    );
    resp
}

fn vector_icon_btn(
    ui: &mut egui::Ui,
    box_size: f32,
    active: bool,
    accent: Color32,
    theme: &Theme,
    draw: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(box_size), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter()
            .circle_filled(rect.center(), box_size * 0.5, theme.pill_fill(true));
    }
    let color = if active {
        accent
    } else if resp.hovered() {
        theme.ink()
    } else {
        Theme::with_alpha(theme.text_muted, 200)
    };
    draw(ui.painter(), rect.center(), color);
    if active {
        ui.painter().circle_filled(
            Pos2::new(rect.center().x, rect.bottom() - 2.0),
            2.0,
            accent,
        );
    }
    resp
}

fn heart_pill_button(
    ui: &mut egui::Ui,
    count: usize,
    active: bool,
    theme: &Theme,
) -> egui::Response {
    let label = if count > 0 {
        format!("Favorites · {count}")
    } else {
        "Favorites".to_string()
    };
    let text_color = if active {
        if theme.is_light {
            Color32::from_rgb(175, 34, 72)
        } else {
            Color32::WHITE
        }
    } else {
        Theme::with_alpha(theme.text_muted, 210)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label, semibold_font(11.5), text_color);
    let w = galley.size().x + 36.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if active {
        Theme::with_alpha(HEART_COLOR, if theme.is_light { 38 } else { 48 })
    } else {
        theme.pill_fill(resp.hovered())
    };
    let stroke = if active {
        Stroke::new(1.0, Theme::with_alpha(HEART_COLOR, 145))
    } else {
        Stroke::new(1.0, theme.card_stroke())
    };
    ui.painter()
        .rect(rect, CornerRadius::same(13), fill, stroke, egui::StrokeKind::Inside);
    icons::draw_heart(
        ui.painter(),
        Pos2::new(rect.left() + 14.0, rect.center().y),
        11.0,
        active || count > 0,
        if active || count > 0 {
            HEART_COLOR
        } else {
            theme.text_muted
        },
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 24.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    resp
}

fn custom_playlist_pill(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    accent: Color32,
    theme: &Theme,
) -> egui::Response {
    let text_color = if active {
        if theme.is_light {
            accent
        } else {
            Color32::WHITE
        }
    } else {
        Theme::blend(accent, theme.text, 0.5)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), semibold_font(11.5), text_color);
    let w = (galley.size().x + 22.0).max(38.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if active {
        Theme::with_alpha(accent, if theme.is_light { 36 } else { 52 })
    } else if resp.hovered() {
        Theme::with_alpha(accent, 28)
    } else {
        Theme::with_alpha(accent, 18)
    };
    let stroke = Stroke::new(
        1.0,
        Theme::with_alpha(accent, if active { 160 } else { 58 }),
    );
    ui.painter()
        .rect(rect, CornerRadius::same(13), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    resp
}

fn pill_button(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    accent: Color32,
    theme: &Theme,
) -> egui::Response {
    let text_color = if active {
        if theme.is_light {
            accent
        } else {
            Color32::WHITE
        }
    } else {
        Theme::with_alpha(theme.text_muted, 210)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), semibold_font(11.5), text_color);
    let w = (galley.size().x + 22.0).max(36.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fill = if active {
        Theme::with_alpha(accent, if theme.is_light { 36 } else { 48 })
    } else {
        theme.pill_fill(resp.hovered())
    };
    let stroke = if active {
        Stroke::new(1.0, Theme::with_alpha(accent, 140))
    } else {
        Stroke::new(1.0, theme.card_stroke())
    };
    ui.painter()
        .rect(rect, CornerRadius::same(13), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    resp
}

fn quality_pill(ui: &mut egui::Ui, text: &str, accent: Color32, theme: &Theme) {
    let col = if theme.is_light {
        Theme::blend(accent, theme.text, 0.25)
    } else {
        Theme::blend(accent, theme.text, 0.35)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), bold_font(10.5), col);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(galley.size().x + 16.0, 22.0),
        Sense::hover(),
    );
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        Theme::with_alpha(accent, if theme.is_light { 28 } else { 30 }),
        Stroke::new(1.0, Theme::with_alpha(accent, 75)),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        col,
    );
}

fn scrubber_bar(
    ui: &mut egui::Ui,
    width: f32,
    fraction: f32,
    duration_for_tooltip: Option<f32>,
    accent: Color32,
    theme: &Theme,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 16.0), Sense::click_and_drag());
    let hovered = resp.hovered() || resp.dragged();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let track_h = if hovered { 6.0 } else { 4.0 };
    let track_rect = Rect::from_center_size(rect.center(), Vec2::new(width, track_h));

    ui.painter().rect_filled(
        track_rect,
        CornerRadius::same(3),
        theme.scrubber_track(),
    );

    let fill_w = (width * fraction.clamp(0.0, 1.0)).max(0.0);
    let fill_rect = Rect::from_min_size(track_rect.min, Vec2::new(fill_w, track_h));
    ui.painter().rect_filled(
        fill_rect,
        CornerRadius::same(3),
        if hovered {
            accent
        } else {
            theme.scrubber_fill()
        },
    );

    if hovered {
        let thumb_x = track_rect.left() + fill_w;
        ui.painter().circle_filled(
            Pos2::new(thumb_x, track_rect.center().y),
            6.5,
            theme.ink(),
        );

        if let (Some(dur), Some(ptr)) = (duration_for_tooltip, resp.hover_pos()) {
            let hover_frac = ((ptr.x - track_rect.left()) / width).clamp(0.0, 1.0);
            let hover_time = format_time(hover_frac * dur);
            let tip_pos = Pos2::new(ptr.x, track_rect.top() - 14.0);
            let tip_rect = Rect::from_center_size(tip_pos, Vec2::new(40.0, 18.0));
            ui.painter().rect_filled(
                tip_rect,
                CornerRadius::same(6),
                theme.modal_fill(),
            );
            ui.painter().text(
                tip_pos,
                egui::Align2::CENTER_CENTER,
                hover_time,
                FontId::monospace(10.5),
                theme.ink(),
            );
        }
    }

    if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
        let x = resp.interact_pointer_pos().unwrap().x;
        let new_frac = ((x - track_rect.left()) / width).clamp(0.0, 1.0);
        Some(new_frac)
    } else {
        None
    }
}

fn single_line_galley(
    painter: &egui::Painter,
    text: &str,
    font_id: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font_id, color);
    job.wrap = egui::text::TextWrapping {
        max_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

fn format_time(secs: f32) -> String {
    let total = secs.max(0.0) as u32;
    format!("{}:{:02}", total / 60, total % 60)
}

fn install_custom_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // Bundled static Noto Sans TTFs — identical crisp rendering on Linux, Windows & Android
    // (avoids Android 12+ variable-font RobotoFlex distortion in ab_glyph).
    fonts.font_data.insert(
        "ui_regular".to_owned(),
        FontData::from_static(include_bytes!("../assets/fonts/NotoSans-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "ui_semibold".to_owned(),
        FontData::from_static(include_bytes!("../assets/fonts/NotoSans-SemiBold.ttf")).into(),
    );
    fonts.font_data.insert(
        "ui_bold".to_owned(),
        FontData::from_static(include_bytes!("../assets/fonts/NotoSans-Bold.ttf")).into(),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "ui_regular".to_owned());

    let mut semibold_chain = vec!["ui_semibold".to_owned()];
    semibold_chain.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts
        .families
        .insert(FontFamily::Name("semibold".into()), semibold_chain);

    let mut bold_chain = vec!["ui_bold".to_owned()];
    bold_chain.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_chain);

    #[cfg(not(target_os = "android"))]
    {
        for path in [
            "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
            r"C:\Windows\Fonts\consola.ttf",
        ] {
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert("ui_mono".to_owned(), FontData::from_owned(bytes).into());
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .insert(0, "ui_mono".to_owned());
                break;
            }
        }
    }

    ctx.set_fonts(fonts);
}

fn configure_egui_style(ctx: &egui::Context, theme: &Theme) {
    let mut visuals = if theme.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.window_fill = Color32::TRANSPARENT;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(theme.text);
    visuals.selection.bg_fill = Theme::with_alpha(theme.accent, 80);
    ctx.set_visuals(visuals);
}

#[cfg(not(target_os = "android"))]
fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

#[cfg(not(target_os = "android"))]
pub fn run_desktop() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Dystopia")
        .with_app_id("dystopia")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([780.0, 520.0])
        .with_transparent(true);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        vsync: false,
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Dystopia",
        options,
        Box::new(|cc| Ok(Box::new(DystopiaApp::new(cc, None)))),
    )
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: android_activity::AndroidApp) {
    media_controls::init_android(&app);
    let data_dir = app.internal_data_path();
    let mut options = eframe::NativeOptions::default();
    options.android_app = Some(app);
    let _ = eframe::run_native(
        "Dystopia",
        options,
        Box::new(move |cc| Ok(Box::new(DystopiaApp::new(cc, data_dir)))),
    );
}
