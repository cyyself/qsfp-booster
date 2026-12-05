//! Unit conversions and number formatting.

/// Optical power in dBm; None for no light (0 mW).
pub fn mw_to_dbm(mw: f32) -> Option<f32> {
    (mw > 0.0).then(|| 10.0 * mw.log10())
}

/// "-3.01 dBm", or "no light".
pub fn fmt_dbm(dbm: Option<f32>) -> String {
    match dbm {
        Some(d) => format!("{d:.2} dBm"),
        None => "-inf dBm".to_owned(),
    }
}

/// An optional value with a unit, or "-".
pub fn fmt_opt(value: Option<f32>, decimals: usize, unit: &str) -> String {
    match value {
        Some(v) => format!("{v:.decimals$}{unit}"),
        None => "-".to_owned(),
    }
}

/// An uptime as "3d 04:05:06".
pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 {
        format!("{d}d {h:02}:{m:02}:{s:02}")
    } else {
        format!("{h:02}:{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!(mw_to_dbm(1.0), Some(0.0));
        assert_eq!(mw_to_dbm(0.0), None);
        assert_eq!(fmt_dbm(Some(-3.0103)), "-3.01 dBm");
        assert_eq!(fmt_opt(Some(3.3), 2, " V"), "3.30 V");
        assert_eq!(fmt_opt(None, 2, " V"), "-");
        assert_eq!(fmt_duration(93784), "1d 02:03:04");
        assert_eq!(fmt_duration(59), "00:00:59");
    }
}
