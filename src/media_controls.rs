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
    use jni::objects::{GlobalRef, JClass, JObject, JValue};
    use jni::sys::{jboolean, jint, jlong};
    use jni::{JNIEnv, JavaVM};
    use lofty::prelude::TaggedFileExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    static CAN_GO_BACK: AtomicBool = AtomicBool::new(false);
    static BACK_PRESSED: AtomicBool = AtomicBool::new(false);

    pub fn set_android_can_go_back(can: bool) {
        CAN_GO_BACK.store(can, Ordering::Relaxed);
    }

    pub fn take_android_back_pressed() -> bool {
        BACK_PRESSED.swap(false, Ordering::AcqRel)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_whisperingabysss_dystopia_MainActivity_nativeOnBackPressed(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
    ) -> jboolean {
        if CAN_GO_BACK.load(Ordering::Relaxed) {
            BACK_PRESSED.store(true, Ordering::Release);
            1
        } else {
            0
        }
    }

    struct AndroidJniBridge {
        vm: JavaVM,
        service_class: GlobalRef,
        activity_class: GlobalRef,
    }

    static JNI_BRIDGE: OnceLock<AndroidJniBridge> = OnceLock::new();

    pub fn init_android(app: &android_activity::AndroidApp) {
        let vm_ptr = app.vm_as_ptr() as *mut jni::sys::JavaVM;
        let act_ptr = app.activity_as_ptr() as jni::sys::jobject;
        if vm_ptr.is_null() || act_ptr.is_null() {
            return;
        }
        // SAFETY: `vm_ptr` is the valid JavaVM pointer provided by `android-activity` for the
        // lifetime of the Android process.
        let Ok(vm) = (unsafe { JavaVM::from_raw(vm_ptr) }) else {
            return;
        };
        let (service_class, activity_class) = {
            let Ok(mut env) = vm.attach_current_thread() else {
                return;
            };
            // SAFETY: `act_ptr` is a valid JNI global ref to the running NativeActivity instance.
            let activity = unsafe { JObject::from_raw(act_ptr) };
            let Ok(act_cls) = env.get_object_class(&activity) else {
                let _ = activity.into_raw();
                return;
            };
            let Ok(loader_val) =
                env.call_method(&act_cls, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            else {
                let _ = activity.into_raw();
                return;
            };
            let Ok(loader_obj) = loader_val.l() else {
                let _ = activity.into_raw();
                return;
            };

            let load_class = |env: &mut JNIEnv<'_>, name: &str| -> Option<GlobalRef> {
                let jname = env.new_string(name).ok()?;
                let cls_obj = env
                    .call_method(
                        &loader_obj,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&jname)],
                    )
                    .ok()?
                    .l()
                    .ok()?;
                env.new_global_ref(cls_obj).ok()
            };

            let sc = load_class(&mut env, "dev.whisperingabysss.dystopia.MediaPlaybackService");
            let ac = load_class(&mut env, "dev.whisperingabysss.dystopia.MainActivity");

            // Do not delete the activity global ref owned by android-activity.
            let _ = activity.into_raw();
            (sc, ac)
        };

        if let (Some(service_class), Some(activity_class)) = (service_class, activity_class) {
            let _ = JNI_BRIDGE.set(AndroidJniBridge {
                vm,
                service_class,
                activity_class,
            });
        }
    }

    fn extract_raw_cover(path: &Path) -> Option<Vec<u8>> {
        let tagged = lofty::read_from_path(path).ok()?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
        let pic = tag.pictures().first()?;
        Some(pic.data().to_vec())
    }

    pub fn android_push_track(
        path: &Path,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: i64,
        playing: bool,
        position_ms: i64,
        shuffle: bool,
        repeat_mode: u8,
    ) {
        let Some(bridge) = JNI_BRIDGE.get() else {
            return;
        };
        let Ok(mut env) = bridge.vm.attach_current_thread() else {
            return;
        };
        let cover_bytes = extract_raw_cover(path);

        let Ok(j_title) = env.new_string(title) else { return };
        let Ok(j_artist) = env.new_string(artist) else { return };
        let Ok(j_album) = env.new_string(album) else { return };
        let j_cover: JObject<'_> = match cover_bytes.as_deref() {
            Some(bytes) => env
                .byte_array_from_slice(bytes)
                .map(JObject::from)
                .unwrap_or_else(|_| JObject::null()),
            None => JObject::null(),
        };

        let cls: &JClass<'_> = bridge.service_class.as_obj().into();
        let _ = env.call_static_method(
            cls,
            "updateTrackFromNative",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;J[BZJZI)V",
            &[
                JValue::Object(&j_title),
                JValue::Object(&j_artist),
                JValue::Object(&j_album),
                JValue::Long(duration_ms),
                JValue::Object(&j_cover),
                JValue::Bool(if playing { 1 } else { 0 }),
                JValue::Long(position_ms),
                JValue::Bool(if shuffle { 1 } else { 0 }),
                JValue::Int(repeat_mode as i32),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    pub fn android_push_playback(
        playing: bool,
        position_ms: i64,
        shuffle: bool,
        repeat_mode: u8,
    ) {
        let Some(bridge) = JNI_BRIDGE.get() else {
            return;
        };
        let Ok(mut env) = bridge.vm.attach_current_thread() else {
            return;
        };
        let cls: &JClass<'_> = bridge.service_class.as_obj().into();
        let _ = env.call_static_method(
            cls,
            "updatePlaybackFromNative",
            "(ZJZI)V",
            &[
                JValue::Bool(if playing { 1 } else { 0 }),
                JValue::Long(position_ms),
                JValue::Bool(if shuffle { 1 } else { 0 }),
                JValue::Int(repeat_mode as i32),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    pub fn android_set_system_bars_light(light: bool) {
        let Some(bridge) = JNI_BRIDGE.get() else {
            return;
        };
        let Ok(mut env) = bridge.vm.attach_current_thread() else {
            return;
        };
        let cls: &JClass<'_> = bridge.activity_class.as_obj().into();
        let _ = env.call_static_method(
            cls,
            "setSystemBarsLight",
            "(Z)V",
            &[JValue::Bool(if light { 1 } else { 0 })],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_whisperingabysss_dystopia_MediaPlaybackService_nativeOnMediaCommand(
        _env: JNIEnv<'_>,
        _class: JClass<'_>,
        cmd: jint,
        arg: jlong,
    ) {
        crate::audio::dispatch_external_cmd(cmd, arg);
    }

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
pub use mobile::{
    android_push_playback, android_push_track, android_set_system_bars_light, init_android,
    set_android_can_go_back, take_android_back_pressed, SystemMediaBridge,
};
