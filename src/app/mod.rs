use crate::config::{ColorScheme, Config, DecodeMode, FontChoice, Normalize, StretchMode, Theme};
use crate::cut::{self, CutPoint};
use crate::export;
use crate::playback::{self, Filter, Which};
use crate::ffmpeg::{self, AudioStream, Tools};
use crate::icons;
use crate::render::{self, Renderer, View};
use crate::search;
use crate::source::{self, OnDemandSource, PcmSource, Progress, SampleSource};
use crate::spectrum::ColumnCache;
use crate::update;
use crate::fps;
use crossbeam_channel::Receiver;
use eframe::egui::{self, Key, Rect, TextureHandle, TextureOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod canvas;
mod changelog;
mod colors;
mod input;
mod menus;
mod windows;

use canvas::{freq_window, step_seconds};
use changelog::{fetch_changelog, newer_version};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const MEDIA_EXTENSIONS: &[&str] = &[
    "ac3", "eac3", "ec3", "dts", "dtshd", "thd", "mlp", "truehd", "wav", "w64", "flac", "mka", "mkv", "mp4", "m4a",
    "mov", "ts", "m2ts", "mts", "vob", "mpg", "mpeg", "avi", "aac", "mp3", "mp2", "opus", "ogg", "wv", "aiff", "aif",
];

struct Track {
    path: PathBuf,
    name: String,
    stream: AudioStream,
    source: Arc<dyn SampleSource>,
    progress: Option<Arc<Progress>>,
    on_demand: Option<Arc<OnDemandSource>>,
}

impl Track {
    fn duration(&self) -> Option<f64> {
        match self.source.len() {
            Some(len) if len > 0 => Some(len as f64 / self.source.rate() as f64),
            _ => self.stream.duration,
        }
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        if let Some(p) = &self.progress {
            p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

struct StreamPicker {
    slot: usize,
    path: PathBuf,
    streams: Vec<AudioStream>,
    choice: usize,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SearchStep {
    View,
    Millisecond,
    Sample,
}

#[derive(PartialEq)]
struct RenderKey {
    cols: usize,
    spec_rows: usize,
    env_rows: usize,
    view: View,
    ids: [Option<u64>; 2],
}

#[cfg(debug_assertions)]
struct DebugState {
    started: Instant,
    shot_path: Option<PathBuf>,
    requested: bool,
}

pub struct PitchApp {
    /// Physical keys that type `[` (true) or `]` (false) together with
    /// AltGr/Option on the user's layout (e.g. F and G on Hungarian). Learned
    /// from key events; Shift+AltGr+key does not type a bracket, so it is
    /// matched by the physical key.
    bracket_keys: Vec<(Key, bool)>,
    #[cfg(debug_assertions)]
    debug: DebugState,
    ctx: egui::Context,
    cfg: Config,
    saved_cfg: Config,
    last_save: Instant,
    tools: Option<Tools>,
    tracks: [Option<Track>; 2],
    pos: f64,
    toolbar_widths: [f32; 2],
    controls_widths: [f32; 2],
    offset: f64,
    ratio: f64,
    cache: Arc<ColumnCache>,
    renderer: Renderer,
    texture: Option<TextureHandle>,
    generation: u64,
    shown_generation: u64,
    last_key: Option<RenderKey>,
    last_versions: [u64; 2],
    last_complete: bool,
    incomplete_since: Option<Instant>,
    last_submit: Instant,
    searching: Option<Receiver<Result<search::SearchResult, String>>>,
    message: Option<(String, bool, Instant)>,
    picker: Option<StreamPicker>,
    show_shortcuts: bool,
    show_about: bool,
    /// Custom colours window; only shown while the Custom scheme is selected.
    show_custom_colors: bool,
    /// Hue, saturation and value (0..1) of the three custom colours, kept so hue survives value 0 or saturation 0.
    custom_hsv: [[f32; 3]; 3],
    show_changelog: bool,
    changelog: ChangelogState,
    show_update: bool,
    update: UpdateState,
    logo: Option<TextureHandle>,
    applied_theme: Option<Theme>,
    applied_scale: u32,
    applied_font: FontChoice,
    zoom_accum: f32,
    last_area: Option<(Rect, usize)>,
    /// Cut points set with C, sorted by position.
    cuts: Vec<CutPoint>,
    /// Where Backspace jumps: the last cut point set, then back to where it was pressed.
    jump_back: Option<f64>,
    exporting: Option<export::Running>,
    /// Audio output, opened the first time something is played.
    player: Option<playback::Player>,
    /// Playback being prepared: the frames and the position they start at.
    play_rx: Option<Receiver<(Vec<[f32; 2]>, f64)>>,
    /// Position on the original where the current playback started.
    play_start: f64,
    /// Files from the command line still to open: (slot, path).
    pending_open: Vec<(usize, PathBuf)>,
}

enum ChangelogState {
    Idle,
    Loading(Receiver<Result<String, String>>),
    Loaded(String),
    Failed(String),
}

enum UpdateState {
    Idle,
    Running {
        progress: update::Progress,
        version: String,
        rx: Receiver<Result<PathBuf, String>>,
    },
    Failed(String),
}




impl PitchApp {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> Self {
        crate::console::set_context(&cc.egui_ctx);
        let cfg = Config::load();
        let font_problem = icons::install_fonts(&cc.egui_ctx, cfg.font);
        cc.egui_ctx.set_zoom_factor(cfg.ui_scale as f32 / 100.0);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let tools = ffmpeg::locate(&cfg.ffmpeg_path);
        let cache = Arc::new(ColumnCache::default());
        let logo = image::load_from_memory(include_bytes!("../../assets/icon-256.png")).ok().map(|img| {
            let img = img.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
                TextureOptions::LINEAR,
            )
        });
        let (cfg_scale, cfg_font) = (cfg.ui_scale, cfg.font);
        let mut app = Self {
            bracket_keys: vec![(Key::F, true), (Key::G, false)],
            #[cfg(debug_assertions)]
            debug: DebugState {
                started: Instant::now(),
                shot_path: std::env::var_os("PITCHCOMPARE_DEBUG_SCREENSHOT").map(PathBuf::from),
                requested: false,
            },
            ctx: cc.egui_ctx.clone(),
            saved_cfg: cfg.clone(),
            ratio: 1.0,
            cfg,
            last_save: Instant::now(),
            tools,
            tracks: [None, None],
            pos: 0.0,
            toolbar_widths: [0.0, 0.0],
            controls_widths: [0.0, 0.0],
            offset: 0.0,
            renderer: Renderer::new(&cc.egui_ctx, cache.clone()),
            cache,
            texture: None,
            generation: 0,
            shown_generation: 0,
            last_key: None,
            last_versions: [0, 0],
            last_complete: true,
            incomplete_since: None,
            last_submit: Instant::now(),
            searching: None,
            message: None,
            picker: None,
            show_shortcuts: false,
            show_about: false,
            show_custom_colors: false,
            custom_hsv: [[0.0; 3]; 3],
            cuts: Vec::new(),
            jump_back: None,
            exporting: None,
            player: None,
            play_rx: None,
            play_start: 0.0,
            pending_open: files.into_iter().enumerate().take(2).collect(),
            show_changelog: false,
            changelog: ChangelogState::Idle,
            show_update: false,
            update: UpdateState::Idle,
            logo,
            applied_theme: None,
            applied_scale: cfg_scale,
            applied_font: cfg_font,
            zoom_accum: 0.0,
            last_area: None,
        };
        if let Some(problem) = font_problem {
            app.error(problem);
        }
        app.update_ratio();
        update::cleanup_leftovers();
        app.start_changelog_fetch();
        #[cfg(debug_assertions)]
        {
            if let Ok(files) = std::env::var("PITCHCOMPARE_DEBUG_FILES") {
                for (slot, path) in files.split(';').filter(|p| !p.is_empty()).take(2).enumerate() {
                    app.open_path(slot, PathBuf::from(path));
                }
            }
            if let Some(pos) = std::env::var("PITCHCOMPARE_DEBUG_POS").ok().and_then(|v| v.parse::<f64>().ok()) {
                app.pos = pos;
            }
        }
        if app.tools.is_none() {
            app.error("ffmpeg and ffprobe were not found. Put them next to pitchcompare or in your PATH, or choose their folder in Decoding > ffmpeg folder…");
        }
        app
    }

    /// Debug builds only: save a screenshot once everything is drawn, then quit.
    #[cfg(debug_assertions)]
    fn debug_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.debug.shot_path.clone() else { return };
        if self.debug.requested {
            return;
        }
        let loaded = self.tracks.iter().flatten().all(|t| t.progress.as_ref().is_none_or(|p| p.is_finished()));
        let any = self.tracks.iter().any(Option::is_some);
        let drawn = !any || (self.shown_generation == self.generation && self.generation > 0 && self.last_complete);
        if self.debug.started.elapsed() < Duration::from_millis(1500) || !loaded || !drawn {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.debug.requested = true;
        let repaint = ctx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let rgba = img.as_raw().to_vec();
            if let Some(out) = image::RgbaImage::from_raw(img.resolution()[0] as u32, img.resolution()[1] as u32, rgba) {
                if let Err(e) = out.save(&path) {
                    eprintln!("screenshot failed: {e}");
                }
            }
            repaint.send_viewport_cmd(egui::ViewportCommand::Close);
            repaint.request_repaint();
        })));
        ctx.request_repaint();
    }

    fn info(&mut self, text: impl Into<String>) {
        let text = text.into();
        crate::console::log(&text);
        self.message = Some((text, false, Instant::now()));
    }

    fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        crate::console::log(format!("error: {text}"));
        self.message = Some((text, true, Instant::now()));
    }

    fn update_ratio(&mut self) {
        if let (Some(i), Some(o)) = (fps::parse(&self.cfg.input_fps), fps::parse(&self.cfg.output_fps)) {
            self.ratio = o / i;
        }
    }

    fn step(&self) -> f64 {
        step_seconds(self.cfg.zoom)
    }

    fn timeline_len(&self) -> Option<f64> {
        self.tracks[0].as_ref().or(self.tracks[1].as_ref()).and_then(Track::duration)
    }

    /// The custom scheme's colours: original, overlap, second track.
    fn custom_colors(&self) -> [egui::Color32; 3] {
        [self.cfg.custom_original, self.cfg.custom_overlap, self.cfg.custom_second].map(|c| egui::Color32::from_rgb(c.0[0], c.0[1], c.0[2]))
    }

    /// [original, overlap, second] colours of `scheme` for labels and menu samples.
    fn sample_colors(&self, scheme: ColorScheme, light: bool) -> [egui::Color32; 3] {
        scheme.sample_colors(light, self.custom_colors())
    }

    fn view(&self) -> View {
        let (u_lo, u_hi) = freq_window(self.cfg.freq_zoom, self.cfg.freq_scroll);
        let upfront = self.cfg.decode_mode == DecodeMode::Upfront;
        let gain_db = [0, 1].map(|i| {
            let Some(t) = self.tracks[i].as_ref().filter(|_| upfront) else { return 0.0 };
            match self.cfg.normalize {
                Normalize::Off => 0.0,
                Normalize::Peak => match t.source.peak().filter(|p| *p > 0.0) {
                    Some(p) => self.cfg.normalize_peak_db - 20.0 * p.log10(),
                    None => 0.0,
                },
                Normalize::Lufs => t.source.lufs().map_or(0.0, |l| self.cfg.normalize_lufs - l),
            }
        });
        View {
            pos: self.pos,
            offset: self.offset,
            step: self.step(),
            mode: self.cfg.stretch_mode,
            ratio: self.ratio,
            fmax: self.cfg.max_frequency as f64,
            log_freq: self.cfg.log_frequency,
            window_ms: self.cfg.fft_window_ms,
            brightness: self.cfg.brightness,
            envelope: self.cfg.envelope,
            gain_db,
            scheme: self.cfg.color_scheme,
            custom: self.custom_colors(),
            light: !self.ctx.global_style().visuals.dark_mode,
            low_at_top: self.cfg.low_frequencies_at_top,
            meter_down: self.cfg.meter_grows_down,
            meter_on_top: self.cfg.meter_on_top,
            u_lo,
            u_hi,
        }
    }

    fn sources(&self) -> render::Tracks {
        [
            self.tracks[0].as_ref().map(|t| t.source.clone()),
            self.tracks[1].as_ref().map(|t| t.source.clone()),
        ]
    }

    fn clamp_pos(&mut self) {
        let max = self.timeline_len().unwrap_or(f64::MAX);
        self.pos = self.pos.clamp(0.0, max.max(0.0));
    }

    // ---------------------------------------------------------------- files

    fn open_dialog(&mut self, slot: usize) {
        let title = if slot == 0 { "Open original track" } else { "Open second track" };
        let mut dialog = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("Audio and video", MEDIA_EXTENSIONS)
            .add_filter("All files", &["*"]);
        if !self.cfg.last_dir.is_empty() && Path::new(&self.cfg.last_dir).is_dir() {
            dialog = dialog.set_directory(&self.cfg.last_dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open_path(slot, path);
        }
    }

    fn open_path(&mut self, slot: usize, path: PathBuf) {
        if let Some(dir) = path.parent() {
            self.cfg.last_dir = dir.to_string_lossy().into_owned();
        }
        let Some(tools) = self.tools.clone() else {
            self.error("ffmpeg was not found, so files cannot be opened.");
            return;
        };
        match ffmpeg::probe(&tools, &path) {
            Ok(streams) if streams.len() == 1 => {
                let stream = streams.into_iter().next().unwrap();
                self.load_track(slot, path, stream);
            }
            Ok(streams) => self.picker = Some(StreamPicker { slot, path, streams, choice: 0 }),
            Err(e) => self.error(format!("{}: {e}", path.display())),
        }
    }

    fn make_source(&self, path: &Path, stream: &AudioStream, ctx: &egui::Context) -> Option<Track> {
        let tools = self.tools.as_ref()?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Some(match self.cfg.decode_mode {
            DecodeMode::Upfront => {
                let src: Arc<PcmSource> = source::start_upfront(tools, path, stream, self.cfg.upfront_rate, ctx);
                Track {
                    path: path.to_path_buf(),
                    name,
                    stream: stream.clone(),
                    progress: Some(src.progress.clone()),
                    source: src,
                    on_demand: None,
                }
            }
            DecodeMode::OnDemand => {
                let src = OnDemandSource::new(tools, path, stream, ctx);
                Track {
                    path: path.to_path_buf(),
                    name,
                    stream: stream.clone(),
                    progress: None,
                    source: src.clone(),
                    on_demand: Some(src),
                }
            }
        })
    }

    fn load_track(&mut self, slot: usize, path: PathBuf, stream: AudioStream) {
        let ctx = self.ctx_handle();
        let Some(track) = self.make_source(&path, &stream, &ctx) else { return };
        if let Some(old) = self.tracks[slot].take() {
            self.cache.forget_source(old.source.id());
        }
        if slot == 1 {
            self.offset = 0.0;
            self.clear_cuts();
        }
        if self.tracks.iter().all(Option::is_none) {
            self.pos = 0.0;
        }
        self.info(format!("Opened {} ({})", track.name, track.stream.describe()));
        self.tracks[slot] = Some(track);
    }

    fn ctx_handle(&self) -> egui::Context {
        self.ctx.clone()
    }

    fn set_decode(&mut self, mode: DecodeMode, rate: u32) {
        let reopen = self.cfg.decode_mode != mode || (mode == DecodeMode::Upfront && self.cfg.upfront_rate != rate);
        let rate_changed = self.cfg.upfront_rate != rate;
        self.cfg.decode_mode = mode;
        self.cfg.upfront_rate = rate;
        if mode == DecodeMode::Upfront && (reopen || rate_changed) {
            self.cfg.max_frequency = rate / 2;
        }
        if !reopen {
            return;
        }
        let ctx = self.ctx_handle();
        for slot in 0..2 {
            if let Some(old) = self.tracks[slot].take() {
                self.cache.forget_source(old.source.id());
                self.tracks[slot] = self.make_source(&old.path, &old.stream, &ctx);
            }
        }
        self.last_key = None;
    }

    /// Restores every setting except the ffmpeg path, last folder and window size.
    fn reset_to_defaults(&mut self) {
        let d = Config::default();
        self.set_decode(d.decode_mode, d.upfront_rate);
        let keep = (
            std::mem::take(&mut self.cfg.ffmpeg_path),
            std::mem::take(&mut self.cfg.last_dir),
            self.cfg.window_width,
            self.cfg.window_height,
        );
        self.cfg = Config {
            ffmpeg_path: keep.0,
            last_dir: keep.1,
            window_width: keep.2,
            window_height: keep.3,
            ..d
        };
        self.update_ratio();
        self.info("Settings reset to defaults");
    }

    fn close_all(&mut self) {
        for t in self.tracks.iter_mut() {
            if let Some(old) = t.take() {
                self.cache.forget_source(old.source.id());
            }
        }
        self.texture = None;
        self.last_key = None;
        self.pos = 0.0;
        self.offset = 0.0;
        self.clear_cuts();
    }

    fn clear_cache(&mut self) {
        let dir = source::cache_dir();
        let mut removed = 0u64;
        let mut freed = 0u64;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                let in_use = self.tracks.iter().flatten().any(|t| {
                    t.progress.as_ref().is_some_and(|p| !p.is_finished()) && p.extension().is_some_and(|x| x == "partial")
                });
                if in_use {
                    continue;
                }
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                if std::fs::remove_file(&p).is_ok() {
                    removed += 1;
                    freed += size;
                }
            }
        }
        self.info(format!("Removed {removed} cached files ({:.1} MB)", freed as f64 / 1e6));
    }

    // ---------------------------------------------------------------- cutting

    fn clear_cuts(&mut self) {
        self.cuts.clear();
        self.jump_back = None;
    }

    /// The delay change at the position line compared with the cut point in effect there (seconds, as `offset`).
    fn pending_cut(&self) -> f64 {
        self.offset - cut::offset_at(&self.cuts, self.pos)
    }

    /// C: sets a cut point at the position line with the current delay (replaces one within half a column).
    fn add_cut(&mut self) {
        if self.tracks[1].is_none() {
            self.error("Open the second track to set cut points.");
            return;
        }
        let change = self.pending_cut();
        let point = CutPoint { pos: self.pos, offset: self.offset };
        let tolerance = self.step() / 2.0;
        let i = cut::insert(&mut self.cuts, point, tolerance);
        self.jump_back = Some(self.pos);
        let what = if change.abs() < 1e-9 {
            "no change".to_owned()
        } else if change > 0.0 {
            format!("cuts {:.3} ms", change * 1000.0)
        } else {
            format!("repeats {:.3} ms", -change * 1000.0)
        };
        self.info(format!(
            "Cut point {} at {}: delay {:+.3} ms ({what})",
            i + 1,
            canvas::format_time(self.pos, true),
            -self.offset * 1000.0
        ));
    }

    /// Shift+C: back to the delay of the cut point in effect at the position line.
    fn restore_cut_delay(&mut self) {
        self.offset = cut::offset_at(&self.cuts, self.pos);
    }

    /// Backspace: jumps to the last cut point set, and back again.
    fn jump_to_cut(&mut self) {
        if let Some(p) = self.jump_back {
            self.jump_back = Some(self.pos);
            self.pos = p;
        }
    }

    /// Delete: removes the cut point nearest to the position line, if it is within 5 columns.
    fn delete_cut(&mut self) {
        let near = self
            .cuts
            .iter()
            .enumerate()
            .map(|(i, c)| (i, (c.pos - self.pos).abs()))
            .filter(|(_, d)| *d <= 5.0 * self.step())
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match near {
            Some((i, _)) => {
                let c = self.cuts.remove(i);
                self.info(format!("Removed the cut point at {}", canvas::format_time(c.pos, true)));
            }
            None => self.error("No cut point at the position line."),
        }
    }

    // ---------------------------------------------------------------- playback

    /// P / O / L: plays from the position line, as compare2 did.
    fn play(&mut self, which: Which, filter: Filter) {
        if self.play_rx.is_some() {
            return;
        }
        let tracks = self.sources();
        let needed = match which {
            Which::Original => tracks[0].is_some(),
            Which::Second => tracks[1].is_some(),
            Which::Both => tracks.iter().any(Option::is_some),
        };
        if !needed {
            self.error("Open the track to play it.");
            return;
        }
        if filter != Filter::None && tracks.iter().any(Option::is_none) {
            self.error("O and L compare the tracks: open both.");
            return;
        }
        if self.player.is_none() {
            match playback::Player::open() {
                Ok(p) => self.player = Some(p),
                Err(e) => {
                    self.error(e);
                    return;
                }
            }
        }
        let out_rate = self.player.as_ref().map_or(48_000, |p| p.rate());
        let view = self.view();
        let volume = self.cfg.play_volume_db;
        let gains = [0, 1].map(|i| 10f32.powf((view.gain_db[i] + volume) / 20.0));
        let req = playback::Request {
            tracks,
            start: self.pos,
            seconds: self.cfg.play_seconds,
            out_rate,
            which,
            filter,
            offset: self.offset,
            ratio: self.ratio,
            mode: self.cfg.stretch_mode,
            gains,
            split: self.cfg.play_split,
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = self.ctx_handle();
        std::thread::spawn(move || {
            let frames = playback::render(&req);
            let _ = tx.send((frames, req.start));
            ctx.request_repaint();
        });
        self.play_rx = Some(rx);
    }

    fn poll_play(&mut self) {
        let Some(rx) = &self.play_rx else { return };
        match rx.try_recv() {
            Ok((frames, start)) => {
                self.play_rx = None;
                if let Some(p) = &self.player {
                    p.play(frames);
                    self.play_start = start;
                }
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
            Err(crossbeam_channel::TryRecvError::Disconnected) => self.play_rx = None,
        }
    }

    /// Seconds played, while something plays.
    fn play_position(&self) -> Option<f64> {
        self.player.as_ref().and_then(playback::Player::position)
    }

    fn stop_play(&mut self) {
        if let Some(p) = &self.player {
            p.stop();
        }
    }

    // ---------------------------------------------------------------- export

    fn export_dialog(&mut self) {
        if self.exporting.is_some() {
            return;
        }
        let Some(track) = self.tracks[1].as_ref() else {
            self.error("Open the second track to export it.");
            return;
        };
        let Some(tools) = self.tools.clone() else {
            self.error("ffmpeg was not found.");
            return;
        };
        if self.cfg.stretch_mode != StretchMode::Untouched && tools.sox.is_none() {
            self.error("sox was not found: put it next to ffmpeg or pitchcompare, or add it to PATH.");
            return;
        }
        let stem = track.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export the cut second track")
            .add_filter("WAV", &["wav"])
            .set_file_name(format!("{stem}_cut.wav"));
        if let Some(dir) = track.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(output) = dialog.save_file() else { return };
        let job = export::Job {
            input: track.path.clone(),
            stream: track.stream.clone(),
            mode: self.cfg.stretch_mode,
            factor: self.ratio,
            cuts: self.cuts.clone(),
            output: output.clone(),
            duration: track.duration(),
        };
        let list = export::cutlist_path(&output, &track.path);
        if let Err(e) = std::fs::write(&list, export::cutlist_text(&job)) {
            self.error(format!("Cannot write {}: {e}", list.display()));
            return;
        }
        match export::start(&tools, job, self.ctx_handle()) {
            Ok(running) => {
                self.info(format!("Exporting to {}", output.display()));
                self.exporting = Some(running);
            }
            Err(e) => self.error(e),
        }
    }

    fn poll_export(&mut self) {
        let Some(job) = &self.exporting else { return };
        let result = match job.rx.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => {
                self.ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            Err(crossbeam_channel::TryRecvError::Disconnected) => Err("export thread ended unexpectedly".to_owned()),
        };
        let output = job.output.clone();
        self.exporting = None;
        match result {
            Ok(seconds) => self.info(format!("Exported {} ({})", output.display(), canvas::format_time(seconds, true))),
            Err(e) if e == "cancelled" => self.info("Export cancelled"),
            Err(e) => self.error(format!("Export failed: {e}")),
        }
    }

    fn cancel_export(&mut self) {
        if let Some(job) = &self.exporting {
            job.progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    // ---------------------------------------------------------------- search

    fn start_search(&mut self, kind: SearchStep) {
        if self.searching.is_some() {
            return;
        }
        if self.tracks.iter().any(Option::is_none) {
            self.error("Open two tracks to search for the delay.");
            return;
        }
        let step = match kind {
            SearchStep::View => self.step(),
            SearchStep::Millisecond => 0.001,
            SearchStep::Sample => 1.0 / self.tracks[0].as_ref().map_or(48000, |t| t.source.rate()) as f64,
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let cache = self.cache.clone();
        let tracks = self.sources();
        let view = self.view();
        let ctx = self.ctx_handle();
        std::thread::spawn(move || {
            let _ = tx.send(search::run(&cache, &tracks, &view, step));
            ctx.request_repaint();
        });
        self.searching = Some(rx);
    }

    fn poll_search(&mut self) {
        let Some(rx) = &self.searching else { return };
        if let Ok(result) = rx.try_recv() {
            self.searching = None;
            match result {
                Ok(found) => {
                    let delta = found.delta;
                    self.offset += delta;
                    self.info(format!("Search moved the second track by {:+.3} ms", -delta * 1000.0));
                }
                Err(e) => self.error(e),
            }
        }
    }

    fn poll_changelog(&mut self) {
        if let ChangelogState::Loading(rx) = &self.changelog {
            match rx.try_recv() {
                Ok(Ok(text)) => self.changelog = ChangelogState::Loaded(text),
                Ok(Err(e)) => self.changelog = ChangelogState::Failed(e),
                Err(crossbeam_channel::TryRecvError::Empty) => {}
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    self.changelog = ChangelogState::Failed("fetch thread ended unexpectedly".to_owned());
                }
            }
        }
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        let UpdateState::Running { rx, progress, .. } = &self.update else { return };
        let cancelled = progress.cancel.load(Ordering::Relaxed);
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(crossbeam_channel::TryRecvError::Disconnected) => Err("update thread ended unexpectedly".to_owned()),
        };
        match result {
            Ok(path) => {
                // Save first so the new process reads the current settings.
                self.save_config(ctx, true);
                update::relaunch(&path);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                self.update = UpdateState::Idle;
            }
            Err(_) if cancelled => self.update = UpdateState::Idle,
            Err(e) => self.update = UpdateState::Failed(e),
        }
    }

    fn start_update(&mut self, target: update::Target) {
        let Some(version) = (match &self.changelog {
            ChangelogState::Loaded(t) => newer_version(t),
            _ => None,
        }) else {
            return;
        };
        let progress = update::Progress::new();
        let rx = update::start(target, version.clone(), progress.clone(), self.ctx_handle());
        self.update = UpdateState::Running { progress, version, rx };
    }

    fn start_changelog_fetch(&mut self) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = self.ctx_handle();
        std::thread::spawn(move || {
            let _ = tx.send(fetch_changelog());
            ctx.request_repaint();
        });
        self.changelog = ChangelogState::Loading(rx);
    }

    /// Applies a changed UI scale or font choice (also after "Reset to defaults").
    fn apply_view(&mut self, ctx: &egui::Context) {
        if self.applied_scale != self.cfg.ui_scale {
            ctx.set_zoom_factor(self.cfg.ui_scale as f32 / 100.0);
            self.applied_scale = self.cfg.ui_scale;
        }
        if self.applied_font != self.cfg.font {
            self.applied_font = self.cfg.font;
            if let Some(problem) = icons::install_fonts(ctx, self.cfg.font) {
                self.error(problem);
            }
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.applied_theme != Some(self.cfg.theme) {
            ctx.set_theme(match self.cfg.theme {
                Theme::System => egui::ThemePreference::System,
                Theme::Dark => egui::ThemePreference::Dark,
                Theme::Light => egui::ThemePreference::Light,
            });
            self.applied_theme = Some(self.cfg.theme);
        }
    }

    /// Uses the ffmpeg in `dir` if it and ffprobe really are there; otherwise changes nothing.
    fn choose_ffmpeg_dir(&mut self, ctx: &egui::Context, dir: PathBuf) {
        let found = ffmpeg::locate(&dir.to_string_lossy()).filter(|t| t.ffmpeg.parent() == Some(dir.as_path()));
        match found {
            Some(tools) => {
                self.cfg.ffmpeg_path = dir.to_string_lossy().into_owned();
                self.tools = Some(tools);
                self.save_config(ctx, true);
                self.info(format!("Using ffmpeg from {}", dir.display()));
            }
            None => self.error(format!("No working ffmpeg and ffprobe in {}", dir.display())),
        }
    }

    fn save_config(&mut self, ctx: &egui::Context, force: bool) {
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect) {
            // Points shrink with the zoom factor; store the size at 100% so it is the same physical size after a restart.
            let zoom = ctx.zoom_factor();
            self.cfg.window_width = (rect.width() * zoom).round();
            self.cfg.window_height = (rect.height() * zoom).round();
        }
        if self.cfg != self.saved_cfg && (force || self.last_save.elapsed() > Duration::from_secs(1)) {
            if let Err(e) = self.cfg.save() {
                if force {
                    eprintln!("cannot save config: {e}");
                } else {
                    self.error(format!("Cannot save config.toml: {e}"));
                }
            }
            self.saved_cfg = self.cfg.clone();
            self.last_save = Instant::now();
        }
    }
}


impl eframe::App for PitchApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        icons::set_icon_colors(self.cfg.icon_colors);
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.apply_view(&ctx);
        self.poll_search();
        self.poll_export();
        self.poll_play();
        self.poll_changelog();
        self.poll_update(&ctx);
        if crate::console::quit_requested() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Command line files, one at a time (a file with several audio streams asks first).
        while self.picker.is_none() && !self.pending_open.is_empty() {
            let (slot, path) = self.pending_open.remove(0);
            self.open_path(slot, path);
        }
        self.handle_dropped_files(&ctx);
        self.handle_keys(&ctx);

        egui::Panel::top("menu").show(ui, |ui| {
            self.menu_bar(ui);
        });
        let toolbar_frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 4));
        egui::Panel::top("toolbar").frame(toolbar_frame).resizable(false).show(ui, |ui| {
            self.toolbar(ui);
        });
        egui::Panel::bottom("message").exact_size(26.0).show(ui, |ui| self.message_bar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| {
            self.canvas(ui);
        });
        self.windows(&ctx);
        self.save_config(&ctx, false);
        #[cfg(debug_assertions)]
        self.debug_screenshot(&ctx);
    }

    fn on_exit(&mut self) {
        let ctx = self.ctx.clone();
        self.save_config(&ctx, true);
        // A running export finishes after the window has closed (main waits for it).
        if let Some(job) = self.exporting.take() {
            export::detach(job);
        }
    }
}
