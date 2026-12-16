#[derive(Debug, Clone)]
pub enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekTo(f32),
    SeekBy(f32),
}

#[cfg(not(target_os = "android"))]
mod desktop {
    use super::MediaAction;
    #[cfg(target_os = "windows")]
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use souvlaki::{
        MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition,
        PlatformConfig, SeekDirection,
    };
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver};
    use std::time::Duration;

    pub struct SystemMediaBridge {
        controls: Option<MediaControls>,
        rx: Receiver<MediaAction>,
        cover_file: PathBuf,
    }

    impl SystemMediaBridge {
        pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
            let (tx, rx) = mpsc::channel();

            #[cfg(target_os = "windows")]
            let hwnd = cc.window_handle().ok().and_then(|wh| match wh.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
                _ => None,
            });
            #[cfg(not(target_os = "windows"))]
            let hwnd = {
                let _ = cc;
                None
            };

            let config = PlatformConfig {
                dbus_name: "dystopia",
                display_name: "Dystopia",
                hwnd,
            };

            let controls = match MediaControls::new(config) {
                Ok(mut ctrl) => {
                    let tx_ev = tx.clone();
                    let _ = ctrl.attach(move |event: MediaControlEvent| match event {
                        MediaControlEvent::Play => {
                            let _ = tx_ev.send(MediaAction::Play);
                        }
                        MediaControlEvent::Pause => {
                            let _ = tx_ev.send(MediaAction::Pause);
                        }
                        MediaControlEvent::Toggle => {
                            let _ = tx_ev.send(MediaAction::Toggle);
                        }
                        MediaControlEvent::Next => {
                            let _ = tx_ev.send(MediaAction::Next);
                        }
                        MediaControlEvent::Previous => {
                            let _ = tx_ev.send(MediaAction::Previous);
                        }
                        MediaControlEvent::Stop => {
                            let _ = tx_ev.send(MediaAction::Stop);
                        }
                        MediaControlEvent::SetPosition(MediaPosition(dur)) => {
                            let _ = tx_ev.send(MediaAction::SeekTo(dur.as_secs_f32()));
                        }
                        MediaControlEvent::SeekBy(dir, dur) => {
                            let delta = dur.as_secs_f32()
                                * match dir {
                                    SeekDirection::Forward => 1.0,
                                    SeekDirection::Backward => -1.0,
                                };
                            let _ = tx_ev.send(MediaAction::SeekBy(delta));
                        }
                        _ => {}
                    });
                    Some(ctrl)
                }
                Err(_) => None,
            };

            Self {
                controls,
                rx,
                cover_file: std::env::temp_dir().join("dystopia-mpris-cover.jpg"),
            }
        }

        pub fn poll_actions(&self) -> Vec<MediaAction> {
            let mut out = Vec::new();
            while let Ok(a) = self.rx.try_recv() {
                out.push(a);
            }
            out
        }

        pub fn set_metadata(
            &mut self,
            title: &str,
            artist: &str,
            album: &str,
            duration_secs: f32,
            cover_bytes: Option<&[u8]>,
        ) {
            let Some(ctrl) = &mut self.controls else {
                return;
            };

            let cover_url = cover_bytes.and_then(|bytes| {
                std::fs::write(&self.cover_file, bytes).ok()?;
                Some(format!("file://{}", self.cover_file.display()))
            });

            let duration = if duration_secs > 0.1 {
                Some(Duration::from_secs_f32(duration_secs))
            } else {
                None
            };

            let _ = ctrl.set_metadata(MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                duration,
                cover_url: cover_url.as_deref(),
            });
        }

        pub fn set_playback(&mut self, playing: bool, pos_secs: f32) {
            let Some(ctrl) = &mut self.controls else {
                return;
            };
            let progress = Some(MediaPosition(Duration::from_secs_f32(pos_secs.max(0.0))));
            let state = if playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            };
            let _ = ctrl.set_playback(state);
        }
    }
}

#[cfg(target_os = "android")]
mod mobile {
    use super::MediaAction;

    pub struct SystemMediaBridge;

    impl SystemMediaBridge {
        pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
            Self
        }

        pub fn poll_actions(&self) -> Vec<MediaAction> {
            Vec::new()
        }

        pub fn set_metadata(
            &mut self,
            _title: &str,
            _artist: &str,
            _album: &str,
            _duration_secs: f32,
            _cover_bytes: Option<&[u8]>,
        ) {
        }

        pub fn set_playback(&mut self, _playing: bool, _pos_secs: f32) {}
    }
}

#[cfg(not(target_os = "android"))]
pub use desktop::SystemMediaBridge;
#[cfg(target_os = "android")]
pub use mobile::SystemMediaBridge;
