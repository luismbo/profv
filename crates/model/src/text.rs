//! Numbers as text, the same in every interface.

use crate::Unit;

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

pub fn count_text(count: usize, what: &str) -> String {
    if count == 1 { format!("1 {what}") } else { format!("{count} {what}s") }
}
