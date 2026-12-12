//! Opening a picture the way Pillow opens it for the Python reader: the image mode, the stored pixels
//! (`tobytes()`, which the pixel hash is made of), the number of frames and the EXIF.
//!
//! JPEG goes through libjpeg-turbo's decoder (the one Pillow uses) and PNG is unpacked as Pillow's PNG
//! plugin unpacks it, so for these two the pixel hash is the same as Python's. GIF, BMP, TIFF and WebP
//! are read with Rust decoders; their pixels can differ from Pillow's in places (see docs/rust-core.md).

use std::io::Cursor;

use crate::exif::{self, Exif};
use crate::pillow::Raster;

/// A decoded picture.
#[derive(Debug, Clone)]
pub struct Picture {
    /// Pillow's format name: `JPEG`, `PNG`, `GIF`, `BMP`, `TIFF`, `WEBP`.
    pub format: &'static str,
    /// Pillow's image mode: `L`, `RGB`, `RGBA`, `P`, `I;16` …
    pub mode: String,
    pub width: usize,
    pub height: usize,
    /// The pixels as Pillow's `tobytes()` gives them.
    pub stored: Vec<u8>,
    /// The picture as `convert("RGB")` sees it.
    pub rgb: Raster,
    /// The alpha band, for pictures that have one (previews lay them on grey).
    pub alpha: Option<Vec<u8>>,
    pub frames: usize,
    pub exif: Exif,
}

#[derive(Debug)]
pub struct DecodeError(pub String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

fn err(e: impl std::fmt::Display) -> DecodeError {
    DecodeError(e.to_string())
}

/// Read a picture of a format the Python reader reads (`images.READABLE`).
pub fn open(data: &[u8]) -> Result<Picture, DecodeError> {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg(data)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_image(data)
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        gif_image(data)
    } else if data.starts_with(b"BM") {
        other(data, image::ImageFormat::Bmp, "BMP")
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        other(data, image::ImageFormat::Tiff, "TIFF")
    } else if data.len() > 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        other(data, image::ImageFormat::WebP, "WEBP")
    } else {
        Err(DecodeError("cannot identify image file".into()))
    }
}

fn raster(width: usize, height: usize, bands: usize, pixels: Vec<u8>) -> Raster {
    Raster {
        width,
        height,
        bands,
        pixels,
    }
}

fn split_alpha(width: usize, height: usize, pixels: &[u8], bands: usize) -> (Raster, Vec<u8>) {
    let colour = bands - 1;
    let mut rgb = Vec::with_capacity(width * height * 3);
    let mut alpha = Vec::with_capacity(width * height);
    for p in pixels.chunks_exact(bands) {
        if colour == 1 {
            rgb.extend([p[0], p[0], p[0]]);
        } else {
            rgb.extend(&p[..3]);
        }
        alpha.push(p[colour]);
    }
    (raster(width, height, 3, rgb), alpha)
}

fn jpeg(data: &[u8]) -> Result<Picture, DecodeError> {
    use mozjpeg::ColorSpace;
    let exif = exif::from_jpeg(data)
        .map(exif::read)
        .unwrap_or_else(|| Exif {
            orientation: 1,
            ..Default::default()
        });
    let decoded =
        std::panic::catch_unwind(|| -> std::io::Result<(String, usize, usize, Vec<u8>)> {
            let d = mozjpeg::Decompress::new_mem(data)?;
            let (w, h) = (d.width(), d.height());
            match d.color_space() {
                ColorSpace::JCS_GRAYSCALE => {
                    let mut s = d.grayscale()?;
                    let px: Vec<u8> = s.read_scanlines()?;
                    s.finish()?;
                    Ok(("L".into(), w, h, px))
                }
                ColorSpace::JCS_CMYK | ColorSpace::JCS_YCCK => {
                    let mut s = d.to_colorspace(ColorSpace::JCS_CMYK)?;
                    let px: Vec<u8> = s.read_scanlines()?;
                    s.finish()?;
                    // Pillow reads CMYK JPEGs as Adobe writes them: inverted
                    Ok((
                        "CMYK".into(),
                        w,
                        h,
                        px.into_iter().map(|v| 255 - v).collect(),
                    ))
                }
                _ => {
                    let mut s = d.rgb()?;
                    let px: Vec<u8> = s.read_scanlines()?;
                    s.finish()?;
                    Ok(("RGB".into(), w, h, px))
                }
            }
        })
        .map_err(|_| DecodeError("broken JPEG data".into()))?
        .map_err(err)?;
    let (mode, w, h, px) = decoded;
    let rgb = match mode.as_str() {
        "L" => crate::pillow::to_rgb(&raster(w, h, 1, px.clone())),
        "CMYK" => raster(
            w,
            h,
            3,
            px.chunks_exact(4)
                .flat_map(|p| {
                    let nk = 255 - i32::from(p[3]);
                    let f = |c: u8| {
                        let tmp = i32::from(c) * nk + 128;
                        (nk - (((tmp >> 8) + tmp) >> 8)).clamp(0, 255) as u8
                    };
                    [f(p[0]), f(p[1]), f(p[2])]
                })
                .collect(),
        ),
        _ => raster(w, h, 3, px.clone()),
    };
    Ok(Picture {
        format: "JPEG",
        mode,
        width: w,
        height: h,
        stored: px,
        rgb,
        alpha: None,
        frames: 1,
        exif,
    })
}

/// Unpack 1, 2 or 4-bit samples to one byte each.
fn unpack_bits(row: &[u8], depth: u8, width: usize) -> impl Iterator<Item = u8> + '_ {
    let per = 8 / depth as usize;
    let mask = (1u8 << depth) - 1;
    (0..width).map(move |x| {
        let byte = row[x / per];
        let shift = 8 - depth as usize * (x % per + 1);
        (byte >> shift) & mask
    })
}

fn png_image(data: &[u8]) -> Result<Picture, DecodeError> {
    use png::{BitDepth, ColorType};
    let mut dec = png::Decoder::new(Cursor::new(data));
    dec.set_transformations(png::Transformations::IDENTITY);
    let mut reader = dec.read_info().map_err(err)?;
    let info = reader.info();
    let (w, h) = (info.width as usize, info.height as usize);
    let (ct, depth) = (info.color_type, info.bit_depth);
    let frames = info
        .animation_control
        .map_or(1, |a| a.num_frames as usize)
        .max(1);
    let exif = info
        .exif_metadata
        .as_deref()
        .map(exif::read)
        .unwrap_or(Exif {
            orientation: 1,
            ..Default::default()
        });
    let palette: Vec<u8> = info
        .palette
        .as_deref()
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let mut buf = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buf).map_err(err)?;
    let line = frame.line_size;
    let rows = || buf.chunks(line).take(h);
    let bits = depth as u8;
    let (mode, stored, rgb, alpha): (&str, Vec<u8>, Raster, Option<Vec<u8>>) = match (ct, depth) {
        (ColorType::Grayscale, BitDepth::One) => {
            let stored: Vec<u8> = rows().flat_map(|r| r[..w.div_ceil(8)].to_vec()).collect();
            let px: Vec<u8> = rows()
                .flat_map(|r| unpack_bits(r, 1, w).map(|v| v * 255))
                .collect();
            (
                "1",
                stored,
                crate::pillow::to_rgb(&raster(w, h, 1, px)),
                None,
            )
        }
        (ColorType::Grayscale, BitDepth::Two | BitDepth::Four) => {
            let scale = if bits == 2 { 0x55 } else { 0x11 };
            let px: Vec<u8> = rows()
                .flat_map(|r| unpack_bits(r, bits, w).map(move |v| v * scale))
                .collect();
            (
                "L",
                px.clone(),
                crate::pillow::to_rgb(&raster(w, h, 1, px)),
                None,
            )
        }
        (ColorType::Grayscale, BitDepth::Eight) => {
            let px: Vec<u8> = rows().flat_map(|r| r[..w].to_vec()).collect();
            (
                "L",
                px.clone(),
                crate::pillow::to_rgb(&raster(w, h, 1, px)),
                None,
            )
        }
        (ColorType::Grayscale, BitDepth::Sixteen) => {
            // stored little-endian as "I;16"
            let stored: Vec<u8> = rows()
                .flat_map(|r| {
                    r[..2 * w]
                        .chunks_exact(2)
                        .flat_map(|p| [p[1], p[0]])
                        .collect::<Vec<_>>()
                })
                .collect();
            // Pillow shows values above 255 as white
            let px: Vec<u8> = rows()
                .flat_map(|r| {
                    r[..2 * w]
                        .chunks_exact(2)
                        .map(|p| if p[0] == 0 { p[1] } else { 255 })
                        .collect::<Vec<_>>()
                })
                .collect();
            (
                "I;16",
                stored,
                crate::pillow::to_rgb(&raster(w, h, 1, px)),
                None,
            )
        }
        (ColorType::Rgb, BitDepth::Eight) => {
            let px: Vec<u8> = rows().flat_map(|r| r[..3 * w].to_vec()).collect();
            ("RGB", px.clone(), raster(w, h, 3, px), None)
        }
        (ColorType::Rgb, _) => {
            let px: Vec<u8> = rows()
                .flat_map(|r| r[..6 * w].chunks_exact(2).map(|p| p[0]).collect::<Vec<_>>())
                .collect();
            ("RGB", px.clone(), raster(w, h, 3, px), None)
        }
        (ColorType::Indexed, _) => {
            let idx: Vec<u8> = if bits == 8 {
                rows().flat_map(|r| r[..w].to_vec()).collect()
            } else {
                rows()
                    .flat_map(|r| unpack_bits(r, bits, w).collect::<Vec<_>>())
                    .collect()
            };
            let colour = |i: u8| -> [u8; 3] {
                let at = usize::from(i) * 3;
                palette
                    .get(at..at + 3)
                    .map_or([0, 0, 0], |c| [c[0], c[1], c[2]])
            };
            let px: Vec<u8> = idx.iter().flat_map(|&i| colour(i)).collect();
            ("P", idx, raster(w, h, 3, px), None)
        }
        (ColorType::GrayscaleAlpha, BitDepth::Eight) => {
            let px: Vec<u8> = rows().flat_map(|r| r[..2 * w].to_vec()).collect();
            let (rgb, a) = split_alpha(w, h, &px, 2);
            ("LA", px, rgb, Some(a))
        }
        (ColorType::GrayscaleAlpha, _) => {
            let px: Vec<u8> = rows()
                .flat_map(|r| {
                    r[..4 * w]
                        .chunks_exact(4)
                        .flat_map(|p| [p[0], p[0], p[0], p[2]])
                        .collect::<Vec<_>>()
                })
                .collect();
            let (rgb, a) = split_alpha(w, h, &px, 4);
            ("RGBA", px, rgb, Some(a))
        }
        (ColorType::Rgba, BitDepth::Eight) => {
            let px: Vec<u8> = rows().flat_map(|r| r[..4 * w].to_vec()).collect();
            let (rgb, a) = split_alpha(w, h, &px, 4);
            ("RGBA", px, rgb, Some(a))
        }
        (ColorType::Rgba, _) => {
            let px: Vec<u8> = rows()
                .flat_map(|r| r[..8 * w].chunks_exact(2).map(|p| p[0]).collect::<Vec<_>>())
                .collect();
            let (rgb, a) = split_alpha(w, h, &px, 4);
            ("RGBA", px, rgb, Some(a))
        }
    };
    Ok(Picture {
        format: "PNG",
        mode: mode.into(),
        width: w,
        height: h,
        stored,
        rgb,
        alpha,
        frames,
        exif,
    })
}

fn gif_image(data: &[u8]) -> Result<Picture, DecodeError> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::Indexed);
    let mut dec = opts.read_info(Cursor::new(data)).map_err(err)?;
    let (w, h) = (usize::from(dec.width()), usize::from(dec.height()));
    let global: Option<Vec<u8>> = dec.global_palette().map(<[u8]>::to_vec);
    let first = dec
        .read_next_frame()
        .map_err(err)?
        .cloned()
        .ok_or_else(|| err("no frames"))?;
    let mut frames = 1;
    while dec.next_frame_info().map_err(err)?.is_some() {
        frames += 1;
    }
    let palette = first.palette.clone().or(global);
    // Pillow drops a palette that only repeats the grey ramp, and the picture is then plain grey
    let needed = palette.as_ref().is_some_and(|p| {
        p.chunks(3)
            .enumerate()
            .any(|(i, c)| c.len() < 3 || !(i == usize::from(c[0]) && c[0] == c[1] && c[1] == c[2]))
    });
    let mut idx = vec![0u8; w * h];
    let (fl, ft) = (usize::from(first.left), usize::from(first.top));
    for y in 0..usize::from(first.height) {
        for x in 0..usize::from(first.width) {
            if fl + x < w && ft + y < h {
                idx[(ft + y) * w + fl + x] = first.buffer[y * usize::from(first.width) + x];
            }
        }
    }
    let (mode, rgb) = if needed {
        let p = palette.unwrap_or_default();
        let px: Vec<u8> = idx
            .iter()
            .flat_map(|&i| {
                let at = usize::from(i) * 3;
                p.get(at..at + 3).map_or([0, 0, 0], |c| [c[0], c[1], c[2]])
            })
            .collect();
        ("P", raster(w, h, 3, px))
    } else {
        ("L", crate::pillow::to_rgb(&raster(w, h, 1, idx.clone())))
    };
    Ok(Picture {
        format: "GIF",
        mode: mode.into(),
        width: w,
        height: h,
        stored: idx,
        rgb,
        alpha: None,
        frames,
        exif: Exif {
            orientation: 1,
            ..Default::default()
        },
    })
}

fn other(
    data: &[u8],
    format: image::ImageFormat,
    name: &'static str,
) -> Result<Picture, DecodeError> {
    use image::DynamicImage as D;
    let im = image::load_from_memory_with_format(data, format).map_err(err)?;
    let (w, h) = (im.width() as usize, im.height() as usize);
    let exif = match name {
        "TIFF" => exif::read(data),
        "WEBP" => exif::from_webp(data).map(exif::read).unwrap_or_default(),
        _ => Exif::default(),
    };
    let exif = Exif {
        orientation: exif.orientation.max(1),
        ..exif
    };
    let frames = if name == "WEBP" { webp_frames(data) } else { 1 };
    let (mode, stored, rgb, alpha) = match im {
        D::ImageLuma8(b) => {
            let px = b.into_raw();
            (
                "L",
                px.clone(),
                crate::pillow::to_rgb(&raster(w, h, 1, px)),
                None,
            )
        }
        D::ImageLumaA8(b) => {
            let px = b.into_raw();
            let (rgb, a) = split_alpha(w, h, &px, 2);
            ("LA", px, rgb, Some(a))
        }
        D::ImageRgb8(b) => {
            let px = b.into_raw();
            ("RGB", px.clone(), raster(w, h, 3, px), None)
        }
        other if other.color().has_alpha() => {
            let px = other.to_rgba8().into_raw();
            let (rgb, a) = split_alpha(w, h, &px, 4);
            ("RGBA", px, rgb, Some(a))
        }
        other => {
            let px = other.to_rgb8().into_raw();
            ("RGB", px.clone(), raster(w, h, 3, px), None)
        }
    };
    Ok(Picture {
        format: name,
        mode: mode.into(),
        width: w,
        height: h,
        stored,
        rgb,
        alpha,
        frames,
        exif,
    })
}

/// Frames of an animated WebP (the `ANMF` chunks), 1 for a still one.
fn webp_frames(data: &[u8]) -> usize {
    let mut at = 12;
    let mut n = 0;
    while at + 8 <= data.len() {
        let len = u32::from_le_bytes(data[at + 4..at + 8].try_into().unwrap_or([0; 4])) as usize;
        if &data[at..at + 4] == b"ANMF" {
            n += 1;
        }
        at = at.saturating_add(8 + len + (len & 1));
    }
    n.max(1)
}
