//! Turns samples into the paths that `Sparkline` in `ui/widgets.slint` draws.

use std::fmt::Write;

use crate::Chart;

/// How many samples a chart has room for. At one a second, that's the last minute.
pub const SAMPLES: usize = 60;

/// Draws samples from 0 to 1 into a box that is `SAMPLES - 1` wide and 100 high. The newest one is at
/// the right edge, so a chart that isn't full yet starts further right.
pub fn chart(samples: &[f32]) -> Chart {
    let samples = &samples[samples.len().saturating_sub(SAMPLES)..];
    if samples.len() < 2 {
        return Chart::default();
    }
    let first = SAMPLES - samples.len();
    let mut line = String::new();
    for (index, sample) in samples.iter().enumerate() {
        let command = if index == 0 { 'M' } else { 'L' };
        let y = 100.0 - sample.clamp(0.0, 1.0) * 100.0;
        let _ = write!(line, "{command} {} {y:.1} ", first + index);
    }
    let area = format!("{line}L {} 100 L {first} 100 Z", SAMPLES - 1);
    Chart {
        line: line.into(),
        area: area.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_sample_is_at_the_right_edge() {
        let chart = chart(&[0.0, 0.25, 1.0]);
        assert_eq!(chart.line, "M 57 100.0 L 58 75.0 L 59 0.0 ");
        assert!(chart.area.ends_with("L 59 0.0 L 59 100 L 57 100 Z"));
    }

    #[test]
    fn one_sample_is_no_line() {
        assert_eq!(chart(&[]), Chart::default());
        assert_eq!(chart(&[0.5]), Chart::default());
    }

    #[test]
    fn old_and_impossible_samples_stay_out() {
        let mut samples = vec![0.5; 10];
        samples.extend([2.0; SAMPLES]);
        let line = chart(&samples).line;
        assert_eq!(line.matches(['M', 'L']).count(), SAMPLES);
        assert!(line.starts_with("M 0 0.0 "), "{line}");
        assert!(!line.contains("50.0"));
    }
}
