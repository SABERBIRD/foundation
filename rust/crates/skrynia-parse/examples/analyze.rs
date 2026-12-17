//! Print what the image reader takes from each picture named on the command line (one JSON line each).
fn main() {
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).expect("read");
        match skrynia_parse::decode::open(&data) {
            Ok(p) => {
                let a = skrynia_parse::image::analyze(&p);
                let pal: Vec<_> = a
                    .palette
                    .iter()
                    .map(|c| serde_json::json!([c.name, c.share, c.role]))
                    .collect();
                let q = a.quality;
                println!(
                    "{}",
                    serde_json::json!({"path": path, "format": a.format, "mode": p.mode, "width": a.width, "height": a.height,
                        "frames": a.frames, "pixel_hash": a.pixel_hash, "dhash": a.dhash, "palette": pal,
                        "quality": {"sharp": q.sharp, "clipped": q.clipped, "brightness": q.brightness, "contrast": q.contrast},
                        "taken": a.exif.taken.map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()), "camera": a.exif.camera,
                        "software": a.exif.software, "gps": a.exif.gps, "tags": a.exif.tags, "subsec": a.exif.subsec})
                );
            }
            Err(e) => println!(
                "{}",
                serde_json::json!({"path": path, "error": e.to_string()})
            ),
        }
    }
}
