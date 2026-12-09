//! Export: decodes the second track at full quality with ffmpeg, stretches it
//! with sox (`speed` for Resample, `tempo` for Time-stretch, nothing for
//! Untouched), applies the cut points and writes a pcm_s24le WAV with ffmpeg.

use crate::config::StretchMode;
use crate::cut::{self, CutPoint, Progress};
use crate::ffmpeg::{self, AudioStream, Tools};
use crossbeam_channel::Receiver;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Crossfade length at every join.
pub const CROSSFADE_SECONDS: f64 = 0.005;

pub struct Job {
    pub input: PathBuf,
    pub stream: AudioStream,
    pub mode: StretchMode,
    /// Output fps / input fps, as shown in the toolbar.
    pub factor: f64,
    pub cuts: Vec<CutPoint>,
    pub output: PathBuf,
    /// Length of the second track before stretching, if known (for the progress bar).
    pub duration: Option<f64>,
}

pub struct Running {
    pub output: PathBuf,
    pub progress: Arc<Progress>,
    /// Expected number of output frames (0 if unknown).
    pub estimate: u64,
    pub rx: Receiver<Result<f64, String>>,
}

impl Running {
    pub fn fraction(&self) -> Option<f32> {
        (self.estimate > 0).then(|| (self.progress.frames.load(Ordering::Relaxed) as f64 / self.estimate as f64).min(1.0) as f32)
    }
}

/// An export still running when the window was closed: the program waits for it before it ends.
static DETACHED: Mutex<Option<Running>> = Mutex::new(None);
/// Its progress while `wait_detached` waits, so Ctrl+C can cancel it.
static WAITING: Mutex<Option<Arc<Progress>>> = Mutex::new(None);

/// Keeps `job` running after the window closes.
pub fn detach(job: Running) {
    *DETACHED.lock().unwrap() = Some(job);
}

/// Waits for an export left running by a closed window, logging the start and the result.
pub fn wait_detached() {
    let Some(job) = DETACHED.lock().unwrap().take() else { return };
    *WAITING.lock().unwrap() = Some(job.progress.clone());
    let done = job.fraction().map_or(String::new(), |f| format!(" ({:.0}% done)", f * 100.0));
    crate::console::log(format!("Window closed, the export goes on{done}: {} (Ctrl+C cancels)", job.output.display()));
    let result = job.rx.recv().unwrap_or_else(|_| Err("export thread ended unexpectedly".into()));
    *WAITING.lock().unwrap() = None;
    match result {
        Ok(_) => crate::console::log(format!("Exported {}", job.output.display())),
        Err(e) if e == "cancelled" => crate::console::log("Export cancelled"),
        Err(e) => crate::console::log(format!("error: export failed: {e}")),
    }
}

/// Ctrl+C while `wait_detached` waits: cancels that export. False if nothing was waiting.
pub fn cancel_detached() -> bool {
    match WAITING.lock().unwrap().as_ref() {
        Some(p) => {
            p.cancel.store(true, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// The cut list file that goes next to the export: `<second track name>_cutlist.txt`.
pub fn cutlist_path(output: &Path, second: &Path) -> PathBuf {
    let stem = second.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "second".into());
    output.with_file_name(format!("{stem}_cutlist.txt"))
}

/// Text of the cut list: one `position_ms,delay_ms` line per cut point, with the delay as shown in the toolbar
/// (positive: the second track is delayed, negative: its start is cut).
pub fn cutlist_text(job: &Job) -> String {
    let mut s = String::new();
    s += "# pitchcompare cut list\n";
    s += &format!("# second track: {}\n", job.input.display());
    s += &format!("# stretch: {} x{:.9}\n", job.mode.label(), job.factor);
    s += "# position on the original (ms), delay of the second track after stretching (ms)\n";
    for c in &job.cuts {
        s += &format!("{:.3},{:+.3}\n", c.pos * 1000.0, -c.offset * 1000.0);
    }
    s
}

fn stderr_reader(stderr: Option<ChildStderr>) -> Option<JoinHandle<String>> {
    stderr.map(|mut e| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = e.read_to_string(&mut text);
            text
        })
    })
}

/// A child process with its stderr collected on a thread.
struct Proc {
    name: &'static str,
    child: Child,
    stderr: Option<JoinHandle<String>>,
}

impl Proc {
    fn new(name: &'static str, mut child: Child) -> Self {
        let stderr = stderr_reader(child.stderr.take());
        Self { name, child, stderr }
    }

    /// Waits; an error carries the last line ffmpeg or sox printed.
    fn finish(mut self) -> Result<(), String> {
        let status = self.child.wait().map_err(|e| format!("{}: {e}", self.name))?;
        let text = self.stderr.take().and_then(|h| h.join().ok()).unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_owned();
            Err(format!("{}: {last}", self.name))
        }
    }

    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(name: &'static str, cmd: &mut std::process::Command) -> Result<Proc, String> {
    cmd.spawn().map(|c| Proc::new(name, c)).map_err(|e| format!("cannot run {name}: {e}"))
}

/// Starts the export on a thread. The result is the length of the written file in seconds.
pub fn start(tools: &Tools, job: Job, ctx: eframe::egui::Context) -> Result<Running, String> {
    let rate = job.stream.sample_rate;
    let channels = job.stream.channels as usize;
    if channels == 0 || rate == 0 {
        return Err("the second track's channel count or sample rate is unknown".into());
    }
    let stretch = match job.mode {
        StretchMode::Resample => Some("speed"),
        StretchMode::TimeStretch => Some("tempo"),
        StretchMode::Untouched => None,
    };
    let sox = match (stretch, &tools.sox) {
        (Some(_), None) => return Err("sox was not found: put it next to ffmpeg or pitchcompare, or add it to PATH".into()),
        (_, sox) => sox.clone(),
    };
    if stretch.is_some() && !(job.factor.is_finite() && job.factor > 0.0) {
        return Err("the frame rates are not valid".into());
    }
    let segs = cut::plan(&job.cuts, rate);
    let speed = if stretch.is_some() { job.factor } else { 1.0 };
    let estimate = job
        .duration
        .map(|d| (d / speed * rate as f64 - segs.last().map_or(0, |s| s.delay) as f64).max(0.0) as u64)
        .unwrap_or(0);
    let progress = Arc::new(Progress::default());
    let (tx, rx) = crossbeam_channel::bounded(1);
    let tools = tools.clone();
    let output = job.output.clone();
    let prog = progress.clone();
    std::thread::spawn(move || {
        let result = run(&tools, sox.as_deref(), stretch, &job, &segs, channels, &prog);
        if result.is_err() {
            let _ = std::fs::remove_file(&job.output);
        }
        let _ = tx.send(result.map(|frames| frames as f64 / rate as f64));
        ctx.request_repaint();
    });
    Ok(Running { output, progress, estimate, rx })
}

fn run(tools: &Tools, sox: Option<&Path>, stretch: Option<&str>, job: &Job, segs: &[cut::Segment], channels: usize, progress: &Progress) -> Result<u64, String> {
    let rate = job.stream.sample_rate;
    // Decoder: the chosen stream at full rate, all channels, no dynamic range compression.
    let mut dec = ffmpeg::command(&tools.ffmpeg);
    dec.args(["-nostdin", "-hide_banner", "-v", "error"]);
    if matches!(job.stream.codec.as_str(), "ac3" | "eac3") {
        dec.args(["-drc_scale", "0"]);
    }
    dec.arg("-i").arg(&job.input);
    dec.args(["-map", &format!("0:a:{}", job.stream.audio_index), "-vn", "-sn", "-dn"]);
    if stretch.is_some() {
        dec.args(["-f", "sox", "-"]);
    } else {
        dec.args(["-c:a", "pcm_f32le", "-f", "f32le", "-"]);
    }
    dec.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut procs: Vec<Proc> = Vec::new();
    let mut decoder = spawn("ffmpeg (decoding)", &mut dec)?;
    let dec_out = decoder.child.stdout.take().unwrap();
    procs.push(decoder);

    // sox: the same as `sox -p ... speed|tempo factor`, but writing 32-bit float.
    let source: Box<dyn Read + Send> = match (stretch, sox) {
        (Some(effect), Some(sox)) => {
            let mut cmd = ffmpeg::command(sox);
            cmd.args(["-V1", "-t", "sox", "-"])
                .args(["-t", "raw", "-e", "floating-point", "-b", "32", "-L", "-r", &rate.to_string(), "-c", &channels.to_string(), "-"])
                .args([effect, &format!("{:.15}", job.factor)])
                .stdin(Stdio::from(dec_out))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut p = match spawn("sox", &mut cmd) {
                Ok(p) => p,
                Err(e) => {
                    procs.into_iter().for_each(Proc::kill);
                    return Err(e);
                }
            };
            let out = p.child.stdout.take().unwrap();
            procs.push(p);
            Box::new(out)
        }
        _ => Box::new(dec_out),
    };

    // Encoder: 24-bit WAV (RF64 when it gets over 4 GB), with the original channel layout.
    let mut enc = ffmpeg::command(&tools.ffmpeg);
    enc.args(["-hide_banner", "-v", "error", "-y", "-f", "f32le", "-ar", &rate.to_string(), "-ac", &channels.to_string()]);
    if !job.stream.layout.is_empty() {
        enc.args(["-ch_layout", &job.stream.layout]);
    }
    enc.args(["-i", "-", "-c:a", "pcm_s24le", "-rf64", "auto", "-f", "wav"]).arg(&job.output);
    enc.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut encoder = match spawn("ffmpeg (encoding)", &mut enc) {
        Ok(p) => p,
        Err(e) => {
            procs.into_iter().for_each(Proc::kill);
            return Err(e);
        }
    };
    let mut enc_in = encoder.child.stdin.take().unwrap();

    let xfade = (CROSSFADE_SECONDS * rate as f64).round() as i64;
    let result = cut::render(segs, channels, xfade, source, &mut enc_in, progress);
    drop(enc_in);
    match result {
        Ok(frames) => {
            // The decoders are done once their output has been read to the end.
            let mut first_err = None;
            for p in procs {
                if let Err(e) = p.finish() {
                    first_err.get_or_insert(e);
                }
            }
            if let Err(e) = encoder.finish() {
                first_err.get_or_insert(e);
            }
            match first_err {
                Some(e) => Err(e),
                None => Ok(frames),
            }
        }
        Err(e) => {
            procs.into_iter().for_each(Proc::kill);
            if progress.cancel.load(Ordering::Relaxed) {
                encoder.kill();
                return Err("cancelled".into());
            }
            // A broken pipe usually means the encoder failed: report its message.
            match encoder.finish() {
                Err(enc_err) => Err(enc_err),
                Ok(()) => Err(format!("export: {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A 10 s 5.1 test signal made with ffmpeg, or None when ffmpeg is missing.
    fn make_input(dir: &Path) -> Option<(Tools, PathBuf, AudioStream)> {
        let tools = ffmpeg::locate("")?;
        let input = dir.join("in.flac");
        let ok = ffmpeg::command(&tools.ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=10"])
            .args(["-af", "pan=5.1(side)|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0", "-c:a", "flac"])
            .arg(&input)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "cannot make the test input");
        let stream = ffmpeg::probe(&tools, &input).unwrap().remove(0);
        Some((tools, input, stream))
    }

    fn export(tools: &Tools, job: Job) -> f64 {
        let output = job.output.clone();
        let running = start(tools, job, eframe::egui::Context::default()).unwrap();
        let t = Instant::now();
        let seconds = loop {
            if let Ok(r) = running.rx.try_recv() {
                break r.unwrap();
            }
            assert!(t.elapsed() < Duration::from_secs(120), "export timeout");
            std::thread::sleep(Duration::from_millis(20));
        };
        let out = ffmpeg::probe(tools, &output).unwrap().remove(0);
        assert_eq!(out.codec, "pcm_s24le");
        assert_eq!(out.channels, 6);
        assert_eq!(out.sample_rate, 48000);
        seconds
    }

    #[test]
    fn untouched_export_is_sample_exact() {
        let dir = std::env::temp_dir().join(format!("pitchcompare-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let Some((tools, input, stream)) = make_input(&dir) else {
            println!("skipped: ffmpeg not found");
            return;
        };
        let cuts = vec![CutPoint { pos: 0.0, offset: -0.1 }, CutPoint { pos: 4.0, offset: 0.25 }];
        let job = Job { input: input.clone(), stream: stream.clone(), mode: StretchMode::Untouched, factor: 1.0, cuts, output: dir.join("untouched.wav"), duration: Some(10.0) };
        let seconds = export(&tools, job);
        assert_eq!((seconds * 48000.0).round() as i64, 480_000 - 12_000);

        if tools.sox.is_some() {
            let factor = (24000.0 / 1001.0) / 25.0;
            let cuts = vec![CutPoint { pos: 0.0, offset: 0.5 }, CutPoint { pos: 5.0, offset: 0.2 }];
            let job = Job { input, stream, mode: StretchMode::Resample, factor, cuts, output: dir.join("resample.wav"), duration: Some(10.0) };
            let seconds = export(&tools, job);
            assert!((seconds - (10.0 / factor - 0.2)).abs() < 0.002, "{seconds}");
        } else {
            println!("sox not found: stretching not tested");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
