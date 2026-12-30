use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn sine(freq: f32) -> Vec<i16> {
    (0..SAMPLE_RATE * 2)
        .map(|i| ((2.0 * PI * freq * i as f32 / SAMPLE_RATE as f32).sin() * 16_000.0) as i16)
        .collect()
}

#[test]
fn tone_peaks_in_its_own_band_at_every_rate() {
    let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
    let count = 32;
    for freq in [60.0_f32, 800.0, 6_000.0] {
        let levels = analyse(fft.as_ref(), &sine(freq), SAMPLE_RATE as usize, count);
        let expected =
            ((freq / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln() * count as f32) as usize;
        let loudest = (0..count)
            .max_by(|&a, &b| levels[a].total_cmp(&levels[b]))
            .unwrap();
        assert!(
            loudest.abs_diff(expected) <= 1,
            "{freq} Hz peaked in band {loudest}, expected {expected}: {levels:?}"
        );
    }
}

#[test]
fn silence_and_out_of_range_positions_are_flat() {
    let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
    let levels = analyse(fft.as_ref(), &[], 1_000_000, 16);
    assert!(levels.iter().all(|&l| l == 0.0), "{levels:?}");
}

#[test]
fn bars_render_for_decoded_audio() {
    let mut spectrum = Spectrum::new(PathBuf::new());
    spectrum.state = State::Ready(sine(1_000.0));
    let mut term = Terminal::new(TestBackend::new(80, 16)).unwrap();
    term.draw(|f| spectrum.render(f, f.area(), 1.0, &Theme::default()))
        .unwrap();
    let buf = term.backend().buffer();
    assert!(
        buf.content().iter().any(|c| c.symbol() == "█"),
        "no bars drawn"
    );
}
