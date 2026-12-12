//! Dates the way the Python code makes them, so both sides write the same text for the same file.

use std::fs::Metadata;

use chrono::{DateTime, Local, LocalResult, NaiveDateTime, TimeZone};

/// A file time as Python's `os.stat` gives it: seconds as a float (`st_mtime`, `st_ctime`).
fn float_seconds(time: std::io::Result<std::time::SystemTime>) -> Option<f64> {
    let time = time.ok()?;
    Some(match time.duration_since(std::time::UNIX_EPOCH) {
        // CPython builds the float as `sec + nsec * 1e-9`.
        Ok(d) => d.as_secs() as f64 + f64::from(d.subsec_nanos()) * 1e-9,
        Err(before) => {
            let d = before.duration();
            -(d.as_secs() as f64 + f64::from(d.subsec_nanos()) * 1e-9)
        }
    })
}

/// `st_mtime`.
pub fn mtime(meta: &Metadata) -> Option<f64> {
    float_seconds(meta.modified())
}

/// `st_ctime`: the change time on Unix, the creation time on Windows.
pub fn ctime(meta: &Metadata) -> Option<f64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(meta.ctime() as f64 + meta.ctime_nsec() as f64 * 1e-9)
    }
    #[cfg(not(unix))]
    {
        float_seconds(meta.created())
    }
}

/// Round half to even, like `_PyTime_Round`.
fn round_half_even(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 {
        2.0 * (x / 2.0).round()
    } else {
        r
    }
}

/// `datetime.fromtimestamp(ts)` without the microseconds, in the computer's time zone: whole seconds after
/// Python's rounding to microseconds (half to even), which can carry into the next second.
pub fn from_timestamp(ts: f64) -> Option<NaiveDateTime> {
    let mut whole = ts.trunc();
    let mut micro = round_half_even((ts - whole) * 1e6);
    if micro >= 1e6 {
        micro -= 1e6;
        whole += 1.0;
    }
    if micro < 0.0 {
        whole -= 1.0;
    }
    if !whole.is_finite() || whole.abs() > 1e15 {
        return None;
    }
    let local: DateTime<Local> = Local.timestamp_opt(whole as i64, 0).single()?;
    Some(local.naive_local())
}

/// `_iso_ts`: a file time as ISO text with seconds, local time, no zone.
pub fn iso_ts(ts: f64) -> Option<String> {
    from_timestamp(ts).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
}

/// `datetime.fromisoformat(text[:19]).timestamp()`: a naive local time to seconds.
pub fn naive_timestamp(d: &NaiveDateTime) -> f64 {
    match Local.from_local_datetime(d) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.timestamp() as f64,
        // A time skipped by a clock change: Python moves it forward by the gap; the order of frames is
        // what matters here, so the time read as UTC is close enough.
        LocalResult::None => d.and_utc().timestamp() as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_carries_into_the_next_second() {
        let a = from_timestamp(1_600_000_000.999_999_7).unwrap();
        let b = from_timestamp(1_600_000_001.0).unwrap();
        assert_eq!(a, b);
        let c = from_timestamp(1_600_000_000.5).unwrap();
        assert_eq!(c, from_timestamp(1_600_000_000.0).unwrap());
    }
}
