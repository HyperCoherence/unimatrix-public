//! Measures how to send an agent's images to the Apps: every image in a folder is encoded as each
//! candidate (format, quality, size), timed, and scored against its original with SSIMULACRA2.
//! The results go to a CSV, one row per image and candidate, which `docs/image-delivery.md` sums up.
//!
//!     cargo run --release -p unimatrix-bridge-core --example image_bakeoff -- <images folder> <out.csv>
//!
//! Only the folder is read. A smaller copy is scored against the original scaled to the same size
//! with Lanczos, so the score is the encoding's alone. Transparent images are judged on white, as the
//! App shows them.

use image::{imageops::FilterType, AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage, RgbaImage};
use std::{
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{atomic::AtomicUsize, atomic::Ordering, Mutex},
    time::Instant,
};

/// The long side of a display copy. `None` keeps the original's size.
const SIZES: [Option<u32>; 4] = [None, Some(2048), Some(1600), Some(1280)];
const THUMB: u32 = 256;

#[derive(Clone, Copy, Debug)]
enum Codec {
    Png,
    WebpLossless,
    /// Quality, and whether colour is kept at full resolution (4:4:4) rather than halved (4:2:0).
    Jpeg(u8, bool),
    Webp(u8),
    /// Lossy WebP with libwebp's sharper conversion to its half-resolution colour.
    WebpSharp(u8),
}

impl Codec {
    fn name(self) -> String {
        match self {
            Codec::Png => "png".into(),
            Codec::WebpLossless => "webp-lossless".into(),
            Codec::Jpeg(q, false) => format!("jpeg-{q}"),
            Codec::Jpeg(q, true) => format!("jpeg444-{q}"),
            Codec::Webp(q) => format!("webp-{q}"),
            Codec::WebpSharp(q) => format!("webpsharp-{q}"),
        }
    }

    fn lossless(self) -> bool {
        matches!(self, Codec::Png | Codec::WebpLossless)
    }
}

const DISPLAY: [Codec; 12] = [
    Codec::Png,
    Codec::WebpLossless,
    Codec::Jpeg(85, false),
    Codec::Jpeg(90, false),
    Codec::Jpeg(80, true),
    Codec::Jpeg(85, true),
    Codec::Jpeg(90, true),
    Codec::Webp(85),
    Codec::Webp(90),
    Codec::WebpSharp(80),
    Codec::WebpSharp(85),
    Codec::WebpSharp(90),
];
const THUMBS: [Codec; 6] =
    [Codec::Jpeg(80, false), Codec::Jpeg(80, true), Codec::Webp(80), Codec::Webp(90), Codec::WebpSharp(80), Codec::WebpSharp(90)];

struct Profile {
    file: String,
    format: &'static str,
    bytes: usize,
    width: u32,
    height: u32,
    alpha: bool,
    icc: &'static str,
    animated: bool,
    /// Share of pixels the same as the one to their right: high for a screenshot, low for a render or photo.
    flat: f64,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("the images folder"));
    let out = PathBuf::from(args.next().expect("the CSV to write"));
    let mut files = Vec::new();
    collect(&folder, &mut files);
    files.sort();
    eprintln!("{} images", files.len());

    // Rows go out as each image is done, so a run that stops is carried on from where it was.
    let done: std::collections::HashSet<String> = std::fs::read_to_string(&out)
        .map(|text| text.lines().skip(1).filter_map(|line| line.split(',').next().map(str::to_string)).collect())
        .unwrap_or_default();
    files.retain(|file| !done.contains(&file.file_name().unwrap().to_string_lossy().into_owned()));
    eprintln!("{} measured before, {} to go", done.len(), files.len());
    let fresh = done.is_empty();
    let mut csv = std::fs::OpenOptions::new().create(true).append(true).open(&out).expect("the CSV");
    if fresh {
        writeln!(csv, "file,format,bytes,width,height,alpha,icc,animated,flat,use,long_side,codec,out_width,out_height,out_bytes,encode_ms,score").unwrap();
    }
    let csv = Mutex::new(csv);
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(file) = files.get(index) else { break };
                let started = Instant::now();
                match measure(file) {
                    Ok(found) => {
                        eprintln!("{:>3}/{} {} ({:.1} s)", index + 1, files.len(), file.display(), started.elapsed().as_secs_f64());
                        let mut csv = csv.lock().unwrap();
                        for row in found {
                            writeln!(csv, "{row}").unwrap();
                        }
                        csv.flush().unwrap();
                    }
                    Err(error) => eprintln!("{:>3}/{} {} failed: {error}", index + 1, files.len(), file.display()),
                }
            });
        }
    });

    eprintln!("wrote {}", out.display());
}

fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("the images folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "gif", "webp"].contains(&e)) {
            files.push(path);
        }
    }
}

fn measure(file: &Path) -> Result<Vec<String>, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let (image, profile) = profile(file, &bytes)?;
    let head = format!(
        "{},{},{},{},{},{},{},{},{:.3}",
        profile.file, profile.format, profile.bytes, profile.width, profile.height, profile.alpha, profile.icc, profile.animated, profile.flat
    );
    let original = on_white(&image.to_rgba8());
    let mut rows = Vec::new();
    let long = profile.width.max(profile.height);
    for size in SIZES {
        if size.is_some_and(|cap| cap >= long) {
            continue;
        }
        let reference = scaled(&image, size);
        let reference_rgb = if size.is_none() { original.clone() } else { on_white(&reference) };
        for codec in DISPLAY {
            rows.push(candidate(&head, "display", size.map_or(long, |cap| cap), codec, &reference, &reference_rgb)?);
        }
    }
    let thumb = scaled(&image, Some(THUMB.min(long)));
    let thumb_rgb = on_white(&thumb);
    for codec in THUMBS {
        rows.push(candidate(&head, "thumb", THUMB.min(long), codec, &thumb, &thumb_rgb)?);
    }
    Ok(rows)
}

fn candidate(head: &str, use_: &str, long_side: u32, codec: Codec, source: &RgbaImage, reference: &RgbImage) -> Result<String, String> {
    let started = Instant::now();
    let encoded = encode(codec, source)?;
    let encode_ms = started.elapsed().as_secs_f64() * 1000.0;
    // BAKEOFF_DUMP=<folder> keeps every candidate (or only BAKEOFF_ONLY=<codec name>'s), with it read back
    // and the reference it is scored against as PNGs, to look at and to score with other tools.
    if let Ok(dump) = std::env::var("BAKEOFF_DUMP") {
        if std::env::var("BAKEOFF_ONLY").map_or(true, |only| only == codec.name()) {
            let file = head.split(',').next().unwrap_or("image");
            let extension = match codec {
                Codec::Png => "png",
                Codec::Jpeg(..) => "jpg",
                Codec::WebpLossless | Codec::Webp(_) | Codec::WebpSharp(_) => "webp",
            };
            let stem = Path::new(&dump).join(format!("{file}.{use_}.{long_side}.{}", codec.name()));
            let _ = std::fs::write(format!("{}.{extension}", stem.display()), &encoded);
            if let Ok(decoded) = decode(codec, &encoded) {
                let _ = decoded.save(format!("{}.decoded.png", stem.display()));
            }
            let _ = reference.save(format!("{}.reference.png", stem.display()));
        }
    }
    let score = if codec.lossless() {
        100.0
    } else {
        ssimulacra2(reference, &decode(codec, &encoded)?)?
    };
    Ok(format!("{head},{use_},{long_side},{},{},{},{},{encode_ms:.0},{score:.2}", codec.name(), source.width(), source.height(), encoded.len()))
}

fn profile(file: &Path, bytes: &[u8]) -> Result<(DynamicImage, Profile), String> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let format = match reader.format() {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpeg",
        Some(ImageFormat::Gif) => "gif",
        Some(ImageFormat::WebP) => "webp",
        _ => return Err("not an image this measures".into()),
    };
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let icc = match decoder.icc_profile().ok().flatten() {
        None => "none",
        Some(profile) if profile.windows(4).any(|w| w == b"sRGB") || contains_utf16(&profile, "sRGB") => "srgb",
        Some(_) => "other",
    };
    let image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let animated = format == "gif"
        && image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map(|gif| gif.into_frames().take(2).count() > 1).unwrap_or(false);
    let rgba = image.to_rgba8();
    let alpha = rgba.pixels().any(|p| p.0[3] < 255);
    let rgb = on_white(&rgba);
    let (width, height) = rgb.dimensions();
    let mut same = 0u64;
    for y in 0..height {
        for x in 1..width {
            if rgb.get_pixel(x, y) == rgb.get_pixel(x - 1, y) {
                same += 1;
            }
        }
    }
    let flat = same as f64 / ((width.saturating_sub(1)) as f64 * height as f64).max(1.0);
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    Ok((image, Profile { file: name, format, bytes: bytes.len(), width, height, alpha, icc, animated, flat }))
}

fn contains_utf16(bytes: &[u8], text: &str) -> bool {
    let wide: Vec<u8> = text.encode_utf16().flat_map(|unit| unit.to_be_bytes()).collect();
    bytes.windows(wide.len()).any(|w| w == wide.as_slice())
}

fn scaled(image: &DynamicImage, long_side: Option<u32>) -> RgbaImage {
    let rgba = image.to_rgba8();
    let Some(cap) = long_side else { return rgba };
    let (w, h) = rgba.dimensions();
    let long = w.max(h);
    if cap >= long {
        return rgba;
    }
    let (nw, nh) = if w >= h { (cap, ((h as f64 * cap as f64 / w as f64).round() as u32).max(1)) } else { (((w as f64 * cap as f64 / h as f64).round() as u32).max(1), cap) };
    image::imageops::resize(&rgba, nw, nh, FilterType::Lanczos3)
}

/// The picture as the App shows it: transparent parts over white.
fn on_white(rgba: &RgbaImage) -> RgbImage {
    let (w, h) = rgba.dimensions();
    RgbImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = a as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

fn encode(codec: Codec, source: &RgbaImage) -> Result<Vec<u8>, String> {
    let (w, h) = source.dimensions();
    match codec {
        Codec::Png => {
            let mut png = Vec::new();
            DynamicImage::ImageRgba8(source.clone()).write_to(&mut Cursor::new(&mut png), ImageFormat::Png).map_err(|e| e.to_string())?;
            oxipng::optimize_from_memory(&png, &oxipng::Options::from_preset(2)).map_err(|e| e.to_string())
        }
        // In lossless mode the quality is the effort; libwebp's own default of 75 is what a Bridge could afford.
        Codec::WebpLossless => webp::Encoder::from_rgba(source.as_raw(), w, h).encode_simple(true, 75.0).map(|m| m.to_vec()).map_err(|e| format!("{e:?}")),
        Codec::Webp(q) => {
            let rgb = on_white(source);
            webp::Encoder::from_rgb(rgb.as_raw(), w, h).encode_simple(false, q as f32).map(|m| m.to_vec()).map_err(|e| format!("{e:?}"))
        }
        Codec::WebpSharp(q) => {
            let rgb = on_white(source);
            let mut config = webp::WebPConfig::new().map_err(|_| "no WebP config")?;
            config.quality = q as f32;
            config.use_sharp_yuv = 1;
            webp::Encoder::from_rgb(rgb.as_raw(), w, h).encode_advanced(&config).map(|m| m.to_vec()).map_err(|e| format!("{e:?}"))
        }
        Codec::Jpeg(q, full_colour) => {
            let rgb = on_white(source);
            let mut out = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut out, q);
            encoder.set_optimized_huffman_tables(true);
            encoder.set_sampling_factor(if full_colour { jpeg_encoder::SamplingFactor::F_1_1 } else { jpeg_encoder::SamplingFactor::F_2_2 });
            encoder.encode(rgb.as_raw(), w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
            Ok(out)
        }
    }
}

/// A candidate read back as the App would show it. JPEG is read with `jpeg-decoder`: the `image`
/// crate's own reader (zune-jpeg) misreads `jpeg-encoder`'s 4:2:0 files, which browsers show right.
fn decode(codec: Codec, encoded: &[u8]) -> Result<RgbImage, String> {
    if let Codec::Jpeg(..) = codec {
        let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(encoded));
        let pixels = decoder.decode().map_err(|e| format!("{}: {e}", codec.name()))?;
        let info = decoder.info().ok_or("no JPEG info")?;
        return RgbImage::from_raw(info.width as u32, info.height as u32, pixels).ok_or_else(|| "a JPEG of the wrong size".to_string());
    }
    let decoded = image::load_from_memory(encoded).map_err(|e| format!("{}: {e}", codec.name()))?;
    Ok(on_white(&decoded.to_rgba8()))
}

fn ssimulacra2(reference: &RgbImage, distorted: &RgbImage) -> Result<f64, String> {
    let frame = |image: &RgbImage| {
        let data: Vec<[f32; 3]> = image.pixels().map(|p| [p.0[0] as f32 / 255.0, p.0[1] as f32 / 255.0, p.0[2] as f32 / 255.0]).collect();
        ssimulacra2::Rgb::new(data, image.width() as usize, image.height() as usize, ssimulacra2::TransferCharacteristic::SRGB, ssimulacra2::ColorPrimaries::BT709)
            .map_err(|e| format!("{e:?}"))
    };
    ssimulacra2::compute_frame_ssimulacra2(frame(reference)?, frame(distorted)?).map_err(|e| format!("{e:?}"))
}
