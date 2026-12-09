//! Cut points and the cutting engine of the export.
//!
//! The model is the one of compare2 + hdcut from hdaudio-tools. A cut point
//! stores the position on the original (the position line when `C` was
//! pressed) and the second track's read offset there. From that position on,
//! output time `t` plays the stretched second track at `t + offset`; before
//! the first cut point the offset is 0.
//!
//! When the offset grows at a cut, the difference is skipped (cut out). When
//! it shrinks, the gap is filled by repeating the audio just left of the cut
//! point: the cut is moved left by the length of the gap, as hdcut's
//! "correcting inserts" does, so everything right of the position line stays
//! in sync. Where the source would be read before its start (a negative
//! offset at the beginning), silence is played. Every join gets a short
//! equal-power crossfade centred on it, so the timing stays sample-exact.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A cut point, in seconds on the original's timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutPoint {
    /// Position on the original (the position line).
    pub pos: f64,
    /// The second track (after stretching) is read at `pos + offset`.
    pub offset: f64,
}

/// The offset in effect at `pos`: that of the last cut point at or before it, 0 before the first.
pub fn offset_at(cuts: &[CutPoint], pos: f64) -> f64 {
    cuts.iter().filter(|c| c.pos <= pos).last().map_or(0.0, |c| c.offset)
}

/// Inserts `cut`, keeping the list sorted; a cut point closer than `tolerance` to it is replaced.
/// Returns the index of the new cut point.
pub fn insert(cuts: &mut Vec<CutPoint>, cut: CutPoint, tolerance: f64) -> usize {
    if let Some(i) = cuts.iter().position(|c| (c.pos - cut.pos).abs() <= tolerance) {
        cuts[i] = cut;
        return i;
    }
    let i = cuts.iter().position(|c| c.pos > cut.pos).unwrap_or(cuts.len());
    cuts.insert(i, cut);
    i
}

/// One piece of the output: from output frame `start` (until the next segment), source frame = output frame + `delay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start: i64,
    pub delay: i64,
}

/// Turns the cut points (sorted by position) into output segments at `rate` frames per second.
/// The first segment always starts at 0.
pub fn plan(cuts: &[CutPoint], rate: u32) -> Vec<Segment> {
    let rate = rate as f64;
    let mut segs = vec![Segment { start: 0, delay: 0 }];
    for c in cuts {
        let t = (c.pos * rate).round() as i64;
        let d = (c.offset * rate).round() as i64;
        let prev = *segs.last().unwrap();
        if d == prev.delay {
            continue;
        }
        // Filling a gap: repeat the audio just left of the cut point, so the cut moves left by the gap.
        let gap = (prev.delay - d).max(0);
        let start = (t - gap).max(prev.start);
        if start == prev.start {
            segs.last_mut().unwrap().delay = d;
        } else {
            segs.push(Segment { start, delay: d });
        }
    }
    segs
}

/// The decoded (stretched) second track, read forward from a pipe and kept from the oldest frame still needed.
struct Window<R: Read> {
    reader: R,
    channels: usize,
    /// Frame index of `data[base * channels]`.
    start: i64,
    /// Frames before this offset into `data` are no longer needed.
    base: usize,
    data: Vec<f32>,
    pending: Vec<u8>,
    eof: bool,
}

impl<R: Read> Window<R> {
    fn new(reader: R, channels: usize) -> Self {
        Self { reader, channels, start: 0, base: 0, data: Vec::new(), pending: Vec::new(), eof: false }
    }

    fn end(&self) -> i64 {
        self.start + (self.data.len() / self.channels - self.base) as i64
    }

    /// Reads until frame `upto` (exclusive) is available or the input ends.
    fn fill(&mut self, upto: i64) -> io::Result<()> {
        let mut buf = vec![0u8; 1 << 16];
        while !self.eof && self.end() < upto {
            let n = match self.reader.read(&mut buf) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            self.pending.extend_from_slice(&buf[..n]);
            let whole = self.pending.len() / (4 * self.channels) * (4 * self.channels);
            self.data.extend(self.pending[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            self.pending.drain(..whole);
        }
        Ok(())
    }

    /// Forgets the frames before `frame`.
    fn discard_before(&mut self, frame: i64) {
        let drop = (frame - self.start).clamp(0, (self.data.len() / self.channels - self.base) as i64) as usize;
        self.base += drop;
        self.start += drop as i64;
        if self.base > (1 << 20) && self.base * 2 > self.data.len() / self.channels {
            self.data.drain(..self.base * self.channels);
            self.base = 0;
        }
    }

    /// Adds `gain` times source frame `i` to `out`; nothing outside the decoded range (silence).
    fn add(&self, i: i64, gain: f32, out: &mut [f32]) {
        if i < self.start || i >= self.end() {
            return;
        }
        let at = (self.base + (i - self.start) as usize) * self.channels;
        for (o, s) in out.iter_mut().zip(&self.data[at..at + self.channels]) {
            *o += gain * s;
        }
    }

    /// Total number of source frames, once the input has ended.
    fn len(&self) -> Option<i64> {
        self.eof.then(|| self.end())
    }
}

/// Shared progress of a running cut, in output frames.
#[derive(Default)]
pub struct Progress {
    pub frames: AtomicU64,
    pub cancel: AtomicBool,
}

/// Reads interleaved little-endian f32 frames of the stretched second track from `input`,
/// applies `segs` with crossfades of `xfade` frames and writes interleaved f32 to `output`.
/// The output ends where the source ends in the last segment. Returns the number of frames written.
pub fn render<R: Read, W: Write>(segs: &[Segment], channels: usize, xfade: i64, input: R, output: &mut W, progress: &Progress) -> io::Result<u64> {
    assert!(!segs.is_empty() && segs[0].start == 0 && channels > 0);
    let half = (xfade / 2).max(0);
    // Half width of the crossfade at each join (index k: between segments k-1 and k).
    let halves: Vec<i64> = (0..segs.len())
        .map(|k| {
            if k == 0 {
                return 0;
            }
            let before = segs[k].start - segs[k - 1].start;
            let after = segs.get(k + 1).map_or(i64::MAX, |s| s.start - segs[k].start);
            half.min(before / 2).min(after / 2)
        })
        .collect();
    // Earliest source frame needed by segment k or a later one.
    let mut later_min = vec![i64::MAX; segs.len() + 1];
    for k in (0..segs.len()).rev() {
        later_min[k] = later_min[k + 1].min(segs[k].start - halves[k] + segs[k].delay.min(if k > 0 { segs[k - 1].delay } else { i64::MAX }));
    }
    let last = *segs.last().unwrap();
    let mut src = Window::new(input, channels);
    let block = 4096i64;
    let mut frame = vec![0f32; channels];
    let mut bytes: Vec<u8> = Vec::with_capacity(block as usize * channels * 4);
    let mut n = 0i64;
    let mut k = 0usize;
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let mut end = n + block;
        // Read ahead what this block can need from any segment it touches.
        let mut need = i64::MIN;
        for s in &segs[k.saturating_sub(1)..] {
            if s.start > end + half {
                break;
            }
            need = need.max(end + half + s.delay);
        }
        src.fill(need.max(0) + 1)?;
        if let Some(len) = src.len() {
            let total = last.start.max(len - last.delay);
            end = end.min(total);
            if n >= total {
                break;
            }
        }
        bytes.clear();
        while n < end {
            while k + 1 < segs.len() && n >= segs[k + 1].start - halves[k + 1] {
                k += 1;
            }
            frame.fill(0.0);
            let h = halves[k];
            let join = segs[k].start;
            if k > 0 && h > 0 && n >= join - h && n < join + h {
                let x = ((n - (join - h)) as f64 + 0.5) / (2 * h) as f64;
                let (g_new, g_old) = ((x * std::f64::consts::FRAC_PI_2).sin() as f32, (x * std::f64::consts::FRAC_PI_2).cos() as f32);
                src.add(n + segs[k - 1].delay, g_old, &mut frame);
                src.add(n + segs[k].delay, g_new, &mut frame);
            } else if n < join {
                // Before the join's crossfade: still the previous segment.
                src.add(n + segs[k - 1].delay, 1.0, &mut frame);
            } else {
                src.add(n + segs[k].delay, 1.0, &mut frame);
            }
            for s in &frame {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            n += 1;
        }
        output.write_all(&bytes)?;
        progress.frames.store(n as u64, Ordering::Relaxed);
        let keep = (n + segs[k].delay.min(if k > 0 { segs[k - 1].delay } else { i64::MAX }) - half).min(later_min[k + 1]);
        src.discard_before(keep - 1);
    }
    output.flush()?;
    Ok(n as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(pos: f64, offset: f64) -> CutPoint {
        CutPoint { pos, offset }
    }

    fn run(segs: &[Segment], src: &[f32], xfade: i64) -> Vec<f32> {
        let bytes: Vec<u8> = src.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        render(segs, 1, xfade, &bytes[..], &mut out, &Progress::default()).unwrap();
        out.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
    }

    /// Source sample i has the value i, so the output shows where each frame was read from.
    fn ramp(n: usize) -> Vec<f32> {
        (0..n).map(|i| i as f32).collect()
    }

    #[test]
    fn no_cuts_copies_everything() {
        let out = run(&plan(&[], 1000), &ramp(50), 0);
        assert_eq!(out, ramp(50));
    }

    #[test]
    fn positive_offset_at_start_cuts_the_beginning() {
        let segs = plan(&[cut(0.0, 0.010)], 1000);
        assert_eq!(segs, vec![Segment { start: 0, delay: 10 }]);
        let out = run(&segs, &ramp(50), 0);
        assert_eq!(out, (10..50).map(|i| i as f32).collect::<Vec<_>>());
    }

    #[test]
    fn negative_offset_at_start_adds_silence() {
        let segs = plan(&[cut(0.0, -0.005)], 1000);
        let out = run(&segs, &ramp(20), 0);
        assert_eq!(out.len(), 25);
        assert!(out[..5].iter().all(|s| *s == 0.0));
        assert_eq!(out[5..], ramp(20)[..]);
    }

    #[test]
    fn growing_offset_removes_audio_at_the_cut() {
        let segs = plan(&[cut(0.020, 0.005)], 1000);
        assert_eq!(segs, vec![Segment { start: 0, delay: 0 }, Segment { start: 20, delay: 5 }]);
        let out = run(&segs, &ramp(60), 0);
        assert_eq!(out[19], 19.0);
        assert_eq!(out[20], 25.0);
        assert_eq!(out.len(), 55);
    }

    #[test]
    fn shrinking_offset_repeats_the_audio_left_of_the_cut() {
        // At 30 ms the second track needs 6 ms more delay: the 6 ms before the cut point
        // (in the new alignment) play twice, and from 30 ms on the new alignment holds.
        let segs = plan(&[cut(0.030, -0.006)], 1000);
        assert_eq!(segs, vec![Segment { start: 0, delay: 0 }, Segment { start: 24, delay: -6 }]);
        let out = run(&segs, &ramp(60), 0);
        assert_eq!(out[23], 23.0);
        assert_eq!(out[24], 18.0);
        assert_eq!(out[29], 23.0);
        assert_eq!(out[30], 24.0);
        assert_eq!(out.len(), 66);
    }

    #[test]
    fn cut_without_room_for_the_repeat_starts_at_the_previous_cut() {
        let segs = plan(&[cut(0.010, 0.0), cut(0.012, -0.020)], 1000);
        assert_eq!(segs, vec![Segment { start: 0, delay: -20 }]);
    }

    #[test]
    fn crossfade_keeps_timing_and_level() {
        // A constant signal stays (nearly) constant through an equal-power crossfade of itself.
        let src = vec![0.5f32; 400];
        let segs = plan(&[cut(0.1, 0.02)], 1000);
        let out = run(&segs, &src, 10);
        assert_eq!(out.len(), 380);
        for (i, s) in out.iter().enumerate() {
            assert!(*s >= 0.5 - 1e-6 && *s <= 0.5 * 2f32.sqrt() + 1e-6, "frame {i}: {s}");
        }
        // Outside the crossfade the frames are exact copies.
        let ramp_out = run(&segs, &ramp(400), 10);
        assert_eq!(ramp_out[94], 94.0);
        assert_eq!(ramp_out[105], 125.0);
        // Inside it, the old side fades out and the new side in.
        for i in 95..105 {
            let x = ((i - 95) as f64 + 0.5) / 10.0 * std::f64::consts::FRAC_PI_2;
            let want = i as f64 * x.cos() + (i + 20) as f64 * x.sin();
            assert!((ramp_out[i] as f64 - want).abs() < 1e-3, "frame {i}: {} vs {want}", ramp_out[i]);
        }
    }

    #[test]
    fn long_inputs_are_streamed() {
        let n = 3_000_000usize;
        let src = ramp(n);
        let segs = plan(&[cut(10.0, 1.0), cut(20.0, -0.5), cut(40.0, 0.25)], 48_000);
        let out = run(&segs, &src, 240);
        let last = *segs.last().unwrap();
        assert_eq!(out.len() as i64, n as i64 - last.delay);
        // Far from the joins every frame comes from frame + delay of its segment.
        for (i, s) in out.iter().enumerate().step_by(997) {
            let i = i as i64;
            let seg = segs.iter().filter(|s| s.start <= i).last().unwrap();
            if segs.iter().any(|s| (s.start - i).abs() <= 120) {
                continue;
            }
            let want = i + seg.delay;
            let want = if want >= 0 && (want as usize) < n { want as f32 } else { 0.0 };
            assert_eq!(*s, want, "frame {i}");
        }
    }

    #[test]
    fn insert_replaces_close_cut_points_and_keeps_order() {
        let mut cuts = vec![];
        insert(&mut cuts, cut(5.0, 0.1), 0.001);
        insert(&mut cuts, cut(1.0, 0.2), 0.001);
        insert(&mut cuts, cut(5.0005, 0.3), 0.001);
        assert_eq!(cuts, vec![cut(1.0, 0.2), cut(5.0005, 0.3)]);
        assert_eq!(offset_at(&cuts, 0.5), 0.0);
        assert_eq!(offset_at(&cuts, 3.0), 0.2);
        assert_eq!(offset_at(&cuts, 9.0), 0.3);
    }
}
