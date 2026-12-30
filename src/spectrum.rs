//! Spectrum bars for local files without artwork.
//!
//! mpv's IPC does not expose audio samples, so the file is decoded once with
//! ffmpeg in the background and analysed at the current playback time.
//!
//! Multi-rate FFT: the same FFT size runs on progressively decimated copies of
//! the signal, so low bands get fine frequency resolution (long window) while
//! high bands keep fine time resolution (short window).

use std::f32::consts::PI;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use ratatui::prelude::*;
use ratatui::widgets::{Bar, BarChart, BarGroup, Block, Paragraph};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use crate::config::Theme;

const SAMPLE_RATE: u32 = 32_000;
/// Decode cap (keeps memory bounded on very long files: ~230 MB per hour).
const MAX_SECONDS: &str = "7200";
const FFT_SIZE: usize = 1024;
/// `(decimation factor, highest frequency this stage is used for)`.
const STAGES: [(usize, f32); 3] = [(16, 250.0), (4, 2_000.0), (1, 16_000.0)];
const MIN_FREQ: f32 = 40.0;
const MAX_FREQ: f32 = 16_000.0;
const MAX_BARS: usize = 64;
/// Level range mapped onto the bar height.
const FLOOR_DB: f32 = -70.0;
/// Fraction of a bar kept per frame while it falls.
const DECAY: f32 = 0.8;
const BAR_MAX: u64 = 1000;

enum State {
    Idle,
    Decoding(JoinHandle<Result<Vec<i16>, String>>),
    Ready(Vec<i16>),
    Failed(String),
}

pub struct Spectrum {
    ffmpeg: PathBuf,
    path: Option<String>,
    state: State,
    fft: Arc<dyn Fft<f32>>,
    levels: Vec<f32>,
}

impl Spectrum {
    /// `ffmpeg` is the bundled binary; the one on PATH is used if it is absent.
    pub fn new(ffmpeg: PathBuf) -> Self {
        Self {
            ffmpeg,
            path: None,
            state: State::Idle,
            fft: FftPlanner::new().plan_fft_forward(FFT_SIZE),
            levels: Vec::new(),
        }
    }

    /// Follow the file that needs bars (`None` frees the samples) and collect
    /// a finished decode without blocking.
    pub async fn update(&mut self, path: Option<&str>) {
        if self.path.as_deref() != path {
            if let State::Decoding(task) = &self.state {
                task.abort();
            }
            self.path = path.map(str::to_string);
            self.levels.clear();
            self.state = match path {
                Some(path) => State::Decoding(tokio::spawn(decode(
                    self.ffmpeg.clone(),
                    path.to_string(),
                ))),
                None => State::Idle,
            };
        }
        if let State::Decoding(task) = &mut self.state
            && task.is_finished()
        {
            self.state = match task.await {
                Ok(Ok(samples)) => {
                    debug!(count = samples.len(), "spectrum: decoded");
                    State::Ready(samples)
                }
                Ok(Err(e)) => {
                    warn!(%e, "spectrum: decode failed");
                    State::Failed(e)
                }
                Err(e) => State::Failed(e.to_string()),
            };
        }
    }

    pub fn render(&mut self, f: &mut Frame<'_>, area: Rect, time: f64, theme: &Theme) {
        let block = Block::bordered()
            .title_top("Spectrum")
            .title_alignment(HorizontalAlignment::Center)
            .style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()));
        let inner = block.inner(area);
        block.render(area, f.buffer_mut());
        let samples = match &self.state {
            State::Ready(samples) => samples,
            State::Failed(e) => {
                Paragraph::new(format!("Spectrum unavailable: {e}")).render(inner, f.buffer_mut());
                return;
            }
            _ => {
                Paragraph::new("Analysing audio…").render(inner, f.buffer_mut());
                return;
            }
        };
        let count = usize::from(inner.width / 2).min(MAX_BARS);
        if count == 0 || inner.height == 0 {
            return;
        }
        let center = (time.max(0.0) * f64::from(SAMPLE_RATE)) as usize;
        let fresh = analyse(self.fft.as_ref(), samples, center, count);
        self.levels.resize(count, 0.0);
        for (level, new) in self.levels.iter_mut().zip(fresh) {
            *level = new.max(*level * DECAY);
        }
        // Widest bars that fit, one column apart, centered.
        let count_u16 = count as u16;
        let width = ((inner.width + 1) / count_u16).saturating_sub(1).max(1);
        let used = (count_u16 * (width + 1) - 1).min(inner.width);
        let chart_area = Rect::new(
            inner.x + (inner.width - used) / 2,
            inner.y,
            used,
            inner.height,
        );
        let bars: Vec<Bar> = self
            .levels
            .iter()
            .map(|level| {
                Bar::default()
                    .value((level * BAR_MAX as f32) as u64)
                    .text_value(String::new())
            })
            .collect();
        BarChart::default()
            .data(BarGroup::default().bars(&bars))
            .bar_width(width)
            .bar_gap(1)
            .max(BAR_MAX)
            .bar_style(Style::default().fg(theme.gauge_fill()))
            .render(chart_area, f.buffer_mut());
    }
}

impl Drop for Spectrum {
    fn drop(&mut self) {
        if let State::Decoding(task) = &self.state {
            task.abort();
        }
    }
}

/// Decode a file to mono 16-bit PCM at [`SAMPLE_RATE`].
async fn decode(ffmpeg: PathBuf, path: String) -> Result<Vec<i16>, String> {
    let bundled = ffmpeg.exists() || ffmpeg.with_extension("exe").exists();
    let program: &Path = if bundled {
        &ffmpeg
    } else {
        Path::new("ffmpeg")
    };
    let rate = SAMPLE_RATE.to_string();
    let output = tokio::process::Command::new(program)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&path)
        .args(["-vn", "-ac", "1", "-ar", &rate, "-t", MAX_SECONDS])
        .args(["-f", "s16le", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("could not run ffmpeg: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect())
}

/// `FFT_SIZE` samples at `SAMPLE_RATE / factor`, centered on `center`,
/// low-pass filtered (windowed sinc) before decimation.
fn decimate(samples: &[i16], center: usize, factor: usize) -> Vec<f32> {
    let half = if factor == 1 { 0 } else { 4 * factor as isize };
    let mut taps: Vec<f32> = (-half..=half)
        .map(|n| {
            if half == 0 {
                return 1.0;
            }
            let x = n as f32 / factor as f32;
            let sinc = if n == 0 {
                1.0
            } else {
                (PI * x).sin() / (PI * x)
            };
            sinc * (0.54 + 0.46 * (PI * n as f32 / half as f32).cos())
        })
        .collect();
    let gain: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= gain);

    let start = center as isize - (FFT_SIZE * factor / 2) as isize;
    (0..FFT_SIZE)
        .map(|i| {
            let first = start + (i * factor) as isize - half;
            taps.iter()
                .enumerate()
                .map(|(k, tap)| {
                    let at = usize::try_from(first + k as isize).ok();
                    let sample = at.and_then(|at| samples.get(at)).copied().unwrap_or(0);
                    tap * f32::from(sample) / 32_768.0
                })
                .sum()
        })
        .collect()
}

/// Levels in `0.0..=1.0` for `count` log-spaced bands around `center`.
fn analyse(fft: &dyn Fft<f32>, samples: &[i16], center: usize, count: usize) -> Vec<f32> {
    let spectra: Vec<Vec<f32>> = STAGES
        .iter()
        .map(|&(factor, _)| {
            let mut buf: Vec<Complex<f32>> = decimate(samples, center, factor)
                .into_iter()
                .enumerate()
                .map(|(i, s)| {
                    // Hann window.
                    let w = 0.5 - 0.5 * (2.0 * PI * i as f32 / FFT_SIZE as f32).cos();
                    Complex::new(s * w, 0.0)
                })
                .collect();
            fft.process(&mut buf);
            // A full-scale sine reads 1.0.
            buf[..FFT_SIZE / 2]
                .iter()
                .map(|c| c.norm() * 4.0 / FFT_SIZE as f32)
                .collect()
        })
        .collect();

    let edge = |i: usize| MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(i as f32 / count as f32);
    (0..count)
        .map(|band| {
            let (lo, hi) = (edge(band), edge(band + 1));
            let middle = (lo * hi).sqrt();
            let stage = STAGES
                .iter()
                .position(|&(_, top)| middle <= top)
                .unwrap_or(STAGES.len() - 1);
            let bin_hz = SAMPLE_RATE as f32 / (STAGES[stage].0 * FFT_SIZE) as f32;
            let last = FFT_SIZE / 2 - 1;
            let first_bin = ((lo / bin_hz).round() as usize).clamp(1, last);
            let end_bin = ((hi / bin_hz).round() as usize).clamp(first_bin, last);
            let peak = spectra[stage][first_bin..=end_bin]
                .iter()
                .copied()
                .fold(0.0, f32::max);
            let db = 20.0 * peak.max(1e-9).log10();
            ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
        })
        .collect()
}

#[cfg(test)]
#[path = "../test/spectrum_test.rs"]
mod tests;
