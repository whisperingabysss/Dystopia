use crate::eq::{EqProcessor, EqSettings};
use rand::Rng;
use rodio::{OutputStream, Sink, Source};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RepeatMode {
    Off = 0,
    All = 1,
    One = 2,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct QueueTrack {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f32,
}

struct PlaybackQueue {
    tracks: Vec<QueueTrack>,
    current_path: Option<PathBuf>,
    shuffle: bool,
    repeat: RepeatMode,
}

#[allow(dead_code)]
enum AudioCmd {
    Play(PathBuf),
    TogglePause,
    SetPlaying(bool),
    Seek(f32),
    SetVolume(f32),
    Next(bool),
    Previous,
    ToggleShuffle,
    CycleRepeat,
}

struct SharedAudioState {
    pos_ms: AtomicU64,
    is_playing: AtomicBool,
    volume_bits: AtomicU32,
    energy_bits: AtomicU32,
    last_error: Mutex<Option<String>>,
    eq_gen: AtomicU64,
    eq_settings: Mutex<EqSettings>,
    queue: Mutex<PlaybackQueue>,
    track_change_gen: AtomicU64,
    mode_change_gen: AtomicU64,
}

static GLOBAL_CMD_TX: OnceLock<Mutex<Option<Sender<AudioCmd>>>> = OnceLock::new();

#[allow(dead_code)]
pub fn dispatch_external_cmd(cmd_code: i32, arg: i64) {
    let Some(lock) = GLOBAL_CMD_TX.get() else {
        return;
    };
    let Ok(guard) = lock.lock() else {
        return;
    };
    let Some(tx) = guard.as_ref() else {
        return;
    };
    let cmd = match cmd_code {
        1 => AudioCmd::SetPlaying(true),
        2 => AudioCmd::SetPlaying(false),
        3 => AudioCmd::TogglePause,
        4 => AudioCmd::Next(true),
        5 => AudioCmd::Previous,
        6 => AudioCmd::Seek((arg.max(0) as f32) / 1000.0),
        7 => AudioCmd::ToggleShuffle,
        8 => AudioCmd::CycleRepeat,
        _ => return,
    };
    let _ = tx.send(cmd);
}

struct SymphoniaSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    channels: u16,
    sample_rate: u32,
    buf: Vec<f32>,
    buf_idx: usize,
    frames_played: u64,
    state: Arc<SharedAudioState>,
    rms_accum: f32,
    rms_count: u32,
    seek_req: Arc<AtomicU64>,
    eq: EqProcessor,
    eq_local_gen: u64,
    samples_since_eq_check: u32,
}

impl SymphoniaSource {
    fn open(
        path: &Path,
        state: Arc<SharedAudioState>,
        seek_req: Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Failed to open file: {e}"))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("Unsupported audio format: {e}"))?;

        let format = probed.format;
        let track = format
            .default_track()
            .or_else(|| format.tracks().first())
            .ok_or_else(|| "No audio track found".to_string())?;

        let track_id = track.id;
        let params = track.codec_params.clone();
        let sample_rate = params.sample_rate.unwrap_or(44100);
        let channels = params.channels.map(|c| c.count() as u16).unwrap_or(2);

        let decoder = symphonia::default::get_codecs()
            .make(&params, &DecoderOptions::default())
            .map_err(|e| format!("Failed to initialize decoder: {e}"))?;

        let mut eq = EqProcessor::new(sample_rate);
        let eq_gen = state.eq_gen.load(Ordering::Acquire);
        if let Ok(s) = state.eq_settings.lock() {
            eq.update(&s);
        }

        let mut src = Self {
            format,
            decoder,
            track_id,
            channels,
            sample_rate,
            buf: Vec::new(),
            buf_idx: 0,
            frames_played: 0,
            state,
            rms_accum: 0.0,
            rms_count: 0,
            seek_req,
            eq,
            eq_local_gen: eq_gen,
            samples_since_eq_check: 0,
        };
        let _ = src.decode_next_packet();
        Ok(src)
    }

    fn sync_eq_if_changed(&mut self) {
        let g = self.state.eq_gen.load(Ordering::Acquire);
        if g != self.eq_local_gen {
            if let Ok(s) = self.state.eq_settings.lock() {
                self.eq.set_sample_rate(self.sample_rate, &s);
                self.eq.update(&s);
            }
            self.eq_local_gen = g;
        }
    }

    fn perform_seek(&mut self, target_ms: u64) {
        let secs = target_ms as f64 / 1000.0;
        let time = Time::new(secs.trunc() as u64, secs.fract());
        let seek_res = self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        );
        self.decoder.reset();
        self.eq.reset_states();
        self.buf.clear();
        self.buf_idx = 0;

        match seek_res {
            Ok(seeked) => {
                self.frames_played = seeked.actual_ts;
                let actual_ms = if self.sample_rate > 0 {
                    (seeked.actual_ts * 1000) / self.sample_rate as u64
                } else {
                    target_ms
                };
                self.state.pos_ms.store(actual_ms, Ordering::Relaxed);
            }
            Err(_) => {
                if let Ok(seeked) = self.format.seek(
                    SeekMode::Accurate,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                ) {
                    self.frames_played = seeked.actual_ts;
                    let actual_ms = if self.sample_rate > 0 {
                        (seeked.actual_ts * 1000) / self.sample_rate as u64
                    } else {
                        target_ms
                    };
                    self.state.pos_ms.store(actual_ms, Ordering::Relaxed);
                }
            }
        }
    }

    fn decode_next_packet(&mut self) -> bool {
        self.buf.clear();
        self.buf_idx = 0;

        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    return false;
                }
                Err(_) => return false,
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            let ts = packet.ts();
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    self.channels = spec.channels.count() as u16;
                    if spec.rate != self.sample_rate {
                        self.sample_rate = spec.rate;
                        if let Ok(s) = self.state.eq_settings.lock() {
                            self.eq.set_sample_rate(self.sample_rate, &s);
                        }
                    }

                    let mut sample_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(decoded);
                    self.buf.extend_from_slice(sample_buf.samples());
                    if !self.buf.is_empty() {
                        if ts > 0 {
                            self.frames_played = ts;
                        }
                        return true;
                    }
                }
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(_) => return false,
            }
        }
    }
}

impl Iterator for SymphoniaSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let req = self.seek_req.swap(u64::MAX, Ordering::AcqRel);
        if req != u64::MAX {
            self.perform_seek(req);
        }

        self.samples_since_eq_check += 1;
        if self.samples_since_eq_check >= 256 {
            self.samples_since_eq_check = 0;
            self.sync_eq_if_changed();
        }

        if self.buf_idx >= self.buf.len() && !self.decode_next_packet() {
            return None;
        }

        let ch = if self.channels > 0 {
            self.buf_idx % (self.channels as usize)
        } else {
            0
        };
        let raw_sample = self.buf[self.buf_idx];
        self.buf_idx += 1;

        let sample = self.eq.process_sample(ch, raw_sample);

        if self.channels > 0 && self.buf_idx % (self.channels as usize) == 0 {
            self.frames_played += 1;
            if self.frames_played % 512 == 0 && self.sample_rate > 0 {
                let ms = (self.frames_played * 1000) / self.sample_rate as u64;
                self.state.pos_ms.store(ms, Ordering::Relaxed);
            }
        }

        self.rms_accum += sample * sample;
        self.rms_count += 1;
        if self.rms_count >= 1024 {
            let rms = (self.rms_accum / self.rms_count as f32).sqrt().min(1.0);
            let prev = f32::from_bits(self.state.energy_bits.load(Ordering::Relaxed));
            let smoothed = prev * 0.72 + (rms * 2.2).min(1.0) * 0.28;
            self.state
                .energy_bits
                .store(smoothed.to_bits(), Ordering::Relaxed);
            self.rms_accum = 0.0;
            self.rms_count = 0;
        }

        Some(sample)
    }
}

impl Source for SymphoniaSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn pick_next_track(q: &PlaybackQueue, manual: bool) -> Option<QueueTrack> {
    if q.tracks.is_empty() {
        return None;
    }

    if !manual && q.repeat == RepeatMode::One {
        if let Some(cur_path) = &q.current_path {
            if let Some(t) = q.tracks.iter().find(|t| &t.path == cur_path) {
                return Some(t.clone());
            }
        }
    }

    let cur_pos = q
        .current_path
        .as_ref()
        .and_then(|p| q.tracks.iter().position(|t| &t.path == p));

    if q.shuffle && q.tracks.len() > 1 {
        let mut rng = rand::rng();
        let mut next_pos = rng.random_range(0..q.tracks.len());
        if Some(next_pos) == cur_pos {
            next_pos = (next_pos + 1) % q.tracks.len();
        }
        return Some(q.tracks[next_pos].clone());
    }

    match cur_pos {
        Some(pos) if pos + 1 < q.tracks.len() => Some(q.tracks[pos + 1].clone()),
        Some(_) if manual || q.repeat == RepeatMode::All => Some(q.tracks[0].clone()),
        None => Some(q.tracks[0].clone()),
        _ => None,
    }
}

fn pick_prev_track(q: &PlaybackQueue) -> Option<QueueTrack> {
    if q.tracks.is_empty() {
        return None;
    }
    let cur_pos = q
        .current_path
        .as_ref()
        .and_then(|p| q.tracks.iter().position(|t| &t.path == p));
    let idx = match cur_pos {
        Some(0) => q.tracks.len() - 1,
        Some(pos) => pos - 1,
        None => 0,
    };
    Some(q.tracks[idx].clone())
}

fn push_android_state(st: &SharedAudioState, include_metadata: bool) {
    #[cfg(target_os = "android")]
    {
        let (track, shuffle, repeat) = match st.queue.lock() {
            Ok(q) => {
                let t = q
                    .current_path
                    .as_ref()
                    .and_then(|p| q.tracks.iter().find(|tr| &tr.path == p).cloned());
                (t, q.shuffle, q.repeat as u8)
            }
            Err(_) => return,
        };
        let playing = st.is_playing.load(Ordering::Relaxed);
        let pos_ms = st.pos_ms.load(Ordering::Relaxed);

        if let Some(t) = track {
            if include_metadata {
                crate::media_controls::android_push_track(
                    &t.path,
                    &t.title,
                    &t.artist,
                    &t.album,
                    (t.duration_secs.max(0.0) * 1000.0) as i64,
                    playing,
                    pos_ms as i64,
                    shuffle,
                    repeat,
                );
            } else {
                crate::media_controls::android_push_playback(
                    playing,
                    pos_ms as i64,
                    shuffle,
                    repeat,
                );
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (st, include_metadata);
    }
}

pub struct AudioEngine {
    cmd_tx: Sender<AudioCmd>,
    state: Arc<SharedAudioState>,
    seek_req: Arc<AtomicU64>,
    seen_track_gen: u64,
    seen_mode_gen: u64,
}

impl AudioEngine {
    pub fn new(initial_eq: EqSettings) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AudioCmd>();
        let global_slot = GLOBAL_CMD_TX.get_or_init(|| Mutex::new(None));
        if let Ok(mut g) = global_slot.lock() {
            *g = Some(cmd_tx.clone());
        }

        let state = Arc::new(SharedAudioState {
            pos_ms: AtomicU64::new(0),
            is_playing: AtomicBool::new(false),
            volume_bits: AtomicU32::new(0.85f32.to_bits()),
            energy_bits: AtomicU32::new(0.0f32.to_bits()),
            last_error: Mutex::new(None),
            eq_gen: AtomicU64::new(1),
            eq_settings: Mutex::new(initial_eq),
            queue: Mutex::new(PlaybackQueue {
                tracks: Vec::new(),
                current_path: None,
                shuffle: false,
                repeat: RepeatMode::All,
            }),
            track_change_gen: AtomicU64::new(0),
            mode_change_gen: AtomicU64::new(0),
        });
        let seek_req = Arc::new(AtomicU64::new(u64::MAX));

        let st = Arc::clone(&state);
        let sr = Arc::clone(&seek_req);
        std::thread::spawn(move || {
            let stream_pair = OutputStream::try_default();
            let (_stream, handle) = match stream_pair {
                Ok((s, h)) => (Some(s), Some(h)),
                Err(e) => {
                    if let Ok(mut err) = st.last_error.lock() {
                        *err = Some(format!("Audio device error: {e}"));
                    }
                    (None, None)
                }
            };

            let mut sink: Option<Sink> = None;
            let mut is_playing = false;
            let mut volume = 0.85f32;
            let mut last_android_tick = Instant::now();

            let start_path = |path: &Path,
                              sink: &mut Option<Sink>,
                              is_playing: &mut bool,
                              volume: f32| {
                sr.store(u64::MAX, Ordering::Release);
                let Some(h) = handle.as_ref() else {
                    if let Ok(mut err) = st.last_error.lock() {
                        *err = Some("No audio output device".to_string());
                    }
                    return false;
                };
                if let Some(old) = sink.take() {
                    old.stop();
                }
                match SymphoniaSource::open(path, Arc::clone(&st), Arc::clone(&sr)).and_then(
                    |src| {
                        let s =
                            Sink::try_new(h).map_err(|e| format!("Audio sink error: {e}"))?;
                        s.set_volume(volume);
                        s.append(src);
                        s.play();
                        Ok(s)
                    },
                ) {
                    Ok(new_sink) => {
                        *sink = Some(new_sink);
                        *is_playing = true;
                        st.pos_ms.store(0, Ordering::Relaxed);
                        st.is_playing.store(true, Ordering::Relaxed);
                        if let Ok(mut err) = st.last_error.lock() {
                            *err = None;
                        }
                        if let Ok(mut q) = st.queue.lock() {
                            q.current_path = Some(path.to_path_buf());
                        }
                        true
                    }
                    Err(msg) => {
                        *is_playing = false;
                        st.is_playing.store(false, Ordering::Relaxed);
                        if let Ok(mut err) = st.last_error.lock() {
                            *err = Some(msg);
                        }
                        false
                    }
                }
            };

            loop {
                match cmd_rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(cmd) => {
                        let mut pending = vec![cmd];
                        while let Ok(next) = cmd_rx.try_recv() {
                            pending.push(next);
                        }
                        for c in pending {
                            match c {
                                AudioCmd::Play(path) => {
                                    if start_path(&path, &mut sink, &mut is_playing, volume) {
                                        push_android_state(&st, true);
                                        last_android_tick = Instant::now();
                                    }
                                }
                                AudioCmd::TogglePause => {
                                    if let Some(s) = &sink {
                                        if is_playing {
                                            s.pause();
                                            is_playing = false;
                                            st.is_playing.store(false, Ordering::Relaxed);
                                            st.energy_bits
                                                .store(0.0f32.to_bits(), Ordering::Relaxed);
                                        } else {
                                            s.play();
                                            is_playing = true;
                                            st.is_playing.store(true, Ordering::Relaxed);
                                        }
                                        push_android_state(&st, false);
                                    } else {
                                        let first = st
                                            .queue
                                            .lock()
                                            .ok()
                                            .and_then(|q| q.tracks.first().cloned());
                                        if let Some(t) = first {
                                            if start_path(
                                                &t.path,
                                                &mut sink,
                                                &mut is_playing,
                                                volume,
                                            ) {
                                                st.track_change_gen
                                                    .fetch_add(1, Ordering::Release);
                                                push_android_state(&st, true);
                                            }
                                        }
                                    }
                                }
                                AudioCmd::SetPlaying(want_play) => {
                                    if let Some(s) = &sink {
                                        if want_play && !is_playing {
                                            s.play();
                                            is_playing = true;
                                            st.is_playing.store(true, Ordering::Relaxed);
                                            push_android_state(&st, false);
                                        } else if !want_play && is_playing {
                                            s.pause();
                                            is_playing = false;
                                            st.is_playing.store(false, Ordering::Relaxed);
                                            st.energy_bits
                                                .store(0.0f32.to_bits(), Ordering::Relaxed);
                                            push_android_state(&st, false);
                                        }
                                    } else if want_play {
                                        let first = st
                                            .queue
                                            .lock()
                                            .ok()
                                            .and_then(|q| q.tracks.first().cloned());
                                        if let Some(t) = first {
                                            if start_path(
                                                &t.path,
                                                &mut sink,
                                                &mut is_playing,
                                                volume,
                                            ) {
                                                st.track_change_gen
                                                    .fetch_add(1, Ordering::Release);
                                                push_android_state(&st, true);
                                            }
                                        }
                                    }
                                }
                                AudioCmd::Seek(target_secs) => {
                                    let ms = (target_secs.max(0.0) * 1000.0) as u64;
                                    st.pos_ms.store(ms, Ordering::Relaxed);
                                    sr.store(ms, Ordering::Release);
                                    if let Some(s) = &sink {
                                        if !is_playing {
                                            s.play();
                                            is_playing = true;
                                            st.is_playing.store(true, Ordering::Relaxed);
                                        }
                                    }
                                    push_android_state(&st, false);
                                }
                                AudioCmd::SetVolume(vol) => {
                                    volume = vol.clamp(0.0, 1.0);
                                    st.volume_bits.store(volume.to_bits(), Ordering::Relaxed);
                                    if let Some(s) = &sink {
                                        s.set_volume(volume);
                                    }
                                }
                                AudioCmd::Next(manual) => {
                                    let next = st
                                        .queue
                                        .lock()
                                        .ok()
                                        .and_then(|q| pick_next_track(&q, manual));
                                    if let Some(t) = next {
                                        if start_path(&t.path, &mut sink, &mut is_playing, volume) {
                                            st.track_change_gen.fetch_add(1, Ordering::Release);
                                            push_android_state(&st, true);
                                            last_android_tick = Instant::now();
                                        }
                                    }
                                }
                                AudioCmd::Previous => {
                                    let pos_ms = st.pos_ms.load(Ordering::Relaxed);
                                    if pos_ms > 3500 {
                                        st.pos_ms.store(0, Ordering::Relaxed);
                                        sr.store(0, Ordering::Release);
                                        push_android_state(&st, false);
                                    } else {
                                        let prev = st
                                            .queue
                                            .lock()
                                            .ok()
                                            .and_then(|q| pick_prev_track(&q));
                                        if let Some(t) = prev {
                                            if start_path(
                                                &t.path,
                                                &mut sink,
                                                &mut is_playing,
                                                volume,
                                            ) {
                                                st.track_change_gen
                                                    .fetch_add(1, Ordering::Release);
                                                push_android_state(&st, true);
                                                last_android_tick = Instant::now();
                                            }
                                        }
                                    }
                                }
                                AudioCmd::ToggleShuffle => {
                                    if let Ok(mut q) = st.queue.lock() {
                                        q.shuffle = !q.shuffle;
                                    }
                                    st.mode_change_gen.fetch_add(1, Ordering::Release);
                                    push_android_state(&st, false);
                                }
                                AudioCmd::CycleRepeat => {
                                    if let Ok(mut q) = st.queue.lock() {
                                        q.repeat = q.repeat.cycle();
                                    }
                                    st.mode_change_gen.fetch_add(1, Ordering::Release);
                                    push_android_state(&st, false);
                                }
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }

                // Auto-advance directly on the background audio thread when the current song ends!
                // Works seamlessly even when the Android UI / NativeActivity is paused in background.
                if let Some(s) = &sink {
                    if is_playing && s.empty() {
                        let next = st
                            .queue
                            .lock()
                            .ok()
                            .and_then(|q| pick_next_track(&q, false));
                        if let Some(t) = next {
                            if start_path(&t.path, &mut sink, &mut is_playing, volume) {
                                st.track_change_gen.fetch_add(1, Ordering::Release);
                                push_android_state(&st, true);
                                last_android_tick = Instant::now();
                            }
                        } else {
                            is_playing = false;
                            st.is_playing.store(false, Ordering::Relaxed);
                            st.energy_bits.store(0.0f32.to_bits(), Ordering::Relaxed);
                            push_android_state(&st, false);
                        }
                    }
                }

                // Keep Android MediaSession position fresh periodically while playing in background
                if is_playing && last_android_tick.elapsed() >= Duration::from_secs(3) {
                    push_android_state(&st, false);
                    last_android_tick = Instant::now();
                }
            }
        });

        Self {
            cmd_tx,
            state,
            seek_req,
            seen_track_gen: 0,
            seen_mode_gen: 0,
        }
    }

    pub fn sync_queue(&self, tracks: Vec<QueueTrack>) {
        if let Ok(mut q) = self.state.queue.lock() {
            q.tracks = tracks;
        }
    }

    pub fn set_modes(&self, shuffle: bool, repeat: RepeatMode) {
        let mut changed = false;
        if let Ok(mut q) = self.state.queue.lock() {
            if q.shuffle != shuffle || q.repeat != repeat {
                q.shuffle = shuffle;
                q.repeat = repeat;
                changed = true;
            }
        }
        if changed {
            push_android_state(&self.state, false);
        }
    }

    pub fn poll_background_track_change(&mut self) -> Option<PathBuf> {
        let g = self.state.track_change_gen.load(Ordering::Acquire);
        if g != self.seen_track_gen {
            self.seen_track_gen = g;
            return self
                .state
                .queue
                .lock()
                .ok()
                .and_then(|q| q.current_path.clone());
        }
        None
    }

    pub fn poll_background_mode_change(&mut self) -> Option<(bool, RepeatMode)> {
        let g = self.state.mode_change_gen.load(Ordering::Acquire);
        if g != self.seen_mode_gen {
            self.seen_mode_gen = g;
            return self
                .state
                .queue
                .lock()
                .ok()
                .map(|q| (q.shuffle, q.repeat));
        }
        None
    }

    pub fn set_eq(&self, settings: EqSettings) {
        if let Ok(mut guard) = self.state.eq_settings.lock() {
            *guard = settings;
        }
        self.state.eq_gen.fetch_add(1, Ordering::Release);
    }

    pub fn play_file(&self, path: &Path) {
        if let Ok(mut q) = self.state.queue.lock() {
            q.current_path = Some(path.to_path_buf());
        }
        self.seek_req.store(u64::MAX, Ordering::Release);
        let _ = self.cmd_tx.send(AudioCmd::Play(path.to_path_buf()));
    }

    pub fn next_track(&self, manual: bool) {
        let _ = self.cmd_tx.send(AudioCmd::Next(manual));
    }

    pub fn prev_track(&self) {
        let _ = self.cmd_tx.send(AudioCmd::Previous);
    }

    pub fn toggle_pause(&self) {
        let _ = self.cmd_tx.send(AudioCmd::TogglePause);
    }

    pub fn set_playing(&self, playing: bool) {
        let _ = self.cmd_tx.send(AudioCmd::SetPlaying(playing));
    }

    pub fn seek(&self, target_secs: f32) {
        let ms = (target_secs.max(0.0) * 1000.0) as u64;
        self.state.pos_ms.store(ms, Ordering::Relaxed);
        let _ = self.cmd_tx.send(AudioCmd::Seek(target_secs));
    }

    pub fn position_secs(&self) -> f32 {
        self.state.pos_ms.load(Ordering::Relaxed) as f32 / 1000.0
    }

    pub fn energy(&self) -> f32 {
        f32::from_bits(self.state.energy_bits.load(Ordering::Relaxed))
    }

    pub fn is_playing(&self) -> bool {
        self.state.is_playing.load(Ordering::Relaxed)
    }

    pub fn take_error(&self) -> Option<String> {
        self.state.last_error.lock().ok().and_then(|mut g| g.take())
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.state.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.0);
        self.state
            .volume_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
        let _ = self.cmd_tx.send(AudioCmd::SetVolume(clamped));
    }
}
