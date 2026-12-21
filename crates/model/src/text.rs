//! Numbers as text, the same in every interface.

use crate::Unit;
use std::ops::Range;

pub fn unit_name(unit: Unit) -> &'static str {
    match unit {
        Unit::Samples => "samples",
        Unit::Bytes => "bytes",
        Unit::Milliseconds => "ms",
    }
}

/// `weight`, of samples in `unit`, for a column.
pub fn weight_text(weight: f64, unit: Unit) -> String {
    match unit {
        Unit::Milliseconds => format!("{weight:.1}"),
        _ if weight.fract() == 0.0 => format!("{weight:.0}"),
        _ => format!("{weight:.1}"),
    }
}

/// `ms` milliseconds, with digits for what matters at that size.
pub fn time_text(ms: f64) -> String {
    match ms.abs() {
        t if t >= 1000.0 => format!("{:.3} s", ms / 1000.0),
        t if t >= 1.0 || t == 0.0 => format!("{ms:.1} ms"),
        _ => format!("{:.1} µs", ms * 1000.0),
    }
}

/// `ms` milliseconds in as little space as possible, for times where only
/// differences of at least `step` matter.
pub fn brief_time(ms: f64, step: f64) -> String {
    let (scale, unit) = match ms.abs() {
        t if t >= 60_000.0 => {
            let seconds = (ms / 1000.0).round();
            let (minutes, seconds) = ((seconds / 60.0).floor(), seconds % 60.0);
            return match seconds {
                0.0 => format!("{minutes}min"),
                _ => format!("{minutes}min{seconds}s"),
            };
        }
        t if t >= 999.5 => (1000.0, "s"),
        t if t >= 0.9995 || t == 0.0 => (1.0, "ms"),
        _ => (1e-3, "µs"),
    };
    let digits = (-(step / scale * 1.000001).log10().floor()).clamp(0.0, 6.0) as usize;
    format!("{:.digits$}{unit}", ms / scale)
}

/// How long something took, with two digits or so.
pub fn brief_length(ms: f64) -> String {
    if ms == 0.0 {
        return "0ms".into();
    }
    // What rounds to the next power of ten counts as it.
    brief_time(ms, 10f64.powf((ms.abs().max(1e-6) * 1.0005).log10().floor() - 1.0))
}

/// The multiples of 1, 2, 5, 10, 20... that are in `range`, at least `least`
/// apart, and how far apart they are.
pub fn round_times(range: &Range<f64>, least: f64) -> (Vec<f64>, f64) {
    if range.is_empty() || least <= 0.0 {
        return (Vec::new(), 1.0);
    }
    let power = 10f64.powf(least.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].map(|n| n * power).into_iter().find(|s| *s >= least);
    let step = step.unwrap_or(10.0 * power);
    let first = (range.start / step - 1e-9).ceil() as i64;
    let times = (first..).map(|i| i as f64 * step).take_while(|t| *t <= range.end);
    (times.collect(), step)
}

/// An amount of memory, as "1.5 MB".
pub fn bytes_text(bytes: f64) -> String {
    let units = ["B", "kB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (bytes, 0);
    while value.abs() >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{value:.0} B") } else { format!("{value:.1} {}", units[unit]) }
}

pub fn count_text(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}
