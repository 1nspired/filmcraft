//! Optional clip-local envelope. No lane is cleared/remixed, so simultaneous
//! edge fades multiply and leave unrelated material untouched.
use filmcraft_project::TrackItem;
use filmcraft_time::Tick;
#[derive(Default)]
pub(crate) struct Envelope {
    input: i64,
    output: i64,
    out_start: i64,
    in_linear: bool,
    out_linear: bool,
    source_window: Option<(f64, f64, f64, f64, f64)>,
}
// ECMAScript toFixed(3), for finite nonnegative bounded timeline seconds:
// round the actual binary64 rational, not an already-rounded x * 1000.
fn milliseconds(value: f64) -> i64 {
    crate::decimal::rounded_positive(value, 1000)
}

fn samples(microseconds: i64, rate: u32) -> i64 {
    ((microseconds as i128 * rate as i128 + 500_000) / 1_000_000).min(i64::MAX as i128) as i64
}
impl Envelope {
    pub(crate) fn for_item(item: &TrackItem, rate: u32) -> Self {
        if let Some(window) = item.effect("clip_audio_window").filter(|e| e.enabled).and_then(filmcraft_project::AudioWindow::from_effect) {
            let initial = item.source_time_at(Tick::from_units(crate::audio::record_sample(item, item.start, rate), i64::from(rate))).seconds();
            let speed = item.speed.abs().clamp(1e-6, 100.0) * if item.reverse { -1.0 } else { 1.0 };
            return Self {
                input: samples((window.input * 1e6).round() as i64, rate),
                output: samples((window.output * 1e6).round() as i64, rate),
                out_start: 0,
                in_linear: window.in_linear,
                out_linear: window.out_linear,
                source_window: Some((
                    (initial - window.in_source) * f64::from(rate),
                    (window.out_source - initial) * f64::from(rate),
                    speed,
                    window.input * f64::from(rate),
                    window.output * f64::from(rate),
                )),
            };
        }
        let Some(effect) = item.effect("clip_audio_fades").filter(|e| e.enabled) else {
            return Self::default();
        };
        let duration = |key| effect.f64_at(key, Tick::ZERO).clamp(0.0, 5.0);
        let input = duration("in_seconds");
        let output = duration("out_seconds");
        Self {
            input: samples((input * 1_000_000.0).round() as i64, rate),
            output: samples((output * 1_000_000.0).round() as i64, rate),
            out_start: samples(milliseconds((item.duration.seconds() - output).max(0.0)) * 1000, rate),
            in_linear: effect.param("in_linear").and_then(|p| p.value.as_bool()).unwrap_or(false),
            out_linear: effect.param("out_linear").and_then(|p| p.value.as_bool()).unwrap_or(false),
            source_window: None,
        }
    }
    pub(crate) fn gain(&self, position: i64) -> f32 {
        let shape = |progress: f64, linear: bool| if linear { progress } else { (progress * std::f64::consts::FRAC_PI_2).sin() };
        if let Some((elapsed, remaining, speed, input_duration, output_duration)) = self.source_window {
            let position = position as f64 * speed;
            let input = if input_duration > 0.0 { shape(((elapsed + position) / input_duration).clamp(0.0, 1.0), self.in_linear) } else { 1.0 };
            let output = if output_duration > 0.0 { shape(((remaining - position) / output_duration).clamp(0.0, 1.0), self.out_linear) } else { 1.0 };
            return (input * output) as f32;
        }
        let input = if self.input > 0 { shape((position as f64 / self.input as f64).clamp(0.0, 1.0), self.in_linear) } else { 1.0 };
        let output =
            if self.output > 0 { shape((1.0 - (position - self.out_start) as f64 / self.output as f64).clamp(0.0, 1.0), self.out_linear) } else { 1.0 };
        (input * output) as f32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_start_rounds_the_binary_value_like_to_fixed() {
        assert_eq!(milliseconds(0.4995), 499);
        assert_eq!(milliseconds(0.5005), 500);
        assert_eq!(milliseconds(1.0005), 1000);
        assert_eq!(milliseconds(0.499500000001), 500);
        assert_eq!(milliseconds(1.9996), 2000);
        assert_eq!(milliseconds(f64::NAN), 0);
    }
    #[test]
    fn simultaneous_linear_edges_multiply_without_block_grid_dependence() {
        let e = Envelope { input: 48000, output: 48000, out_start: 0, in_linear: true, out_linear: true, source_window: None };
        assert_eq!(e.gain(0), 0.0);
        assert_eq!(e.gain(24000), 0.25);
        assert_eq!(e.gain(48000), 0.0);
        assert_eq!(samples(123456, 48000), 5926);
        assert_eq!(samples(5000, 44100), 221);
    }
}
