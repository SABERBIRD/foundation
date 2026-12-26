//! Times and JSON in the form the Python code writes them.

/// The current local time, ISO 8601 with seconds and the UTC offset: `2026-12-12T03:04:05+02:00`
/// (Python: `datetime.now(timezone.utc).astimezone().replace(microsecond=0).isoformat()`).
pub fn now() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// Compact JSON with non-ASCII kept as is (Python: `json.dumps(obj, ensure_ascii=False,
/// separators=(",", ":"))`). Keys keep their insertion order.
///
/// One known difference: very small or very large floats may be written with a different exponent form
/// (`1e-5` here, `1e-05` in Python). Both read back as the same number.
pub fn dumps(value: &serde_json::Value) -> String {
    serde_json::to_string(value).expect("a JSON value always serialises")
}
