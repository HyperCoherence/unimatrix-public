//! Images an agent shows the user, such as a screenshot, a diagram or a render. The agent names a
//! file; the Bridge Service keeps a copy with the conversation, so it outlasts the agent's file, and
//! an App fetches it when the user opens it.

use crate::read_only::{another_computers, path_inside, resolves_inside, strip_file_uri, Marks};
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The largest image an agent may show. An answer to the App is encoded twice on its way, once in
/// the answer and once sealed, and the Task Hub carries 8 MB.
pub const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Webp];

    /// Judged by the file's first bytes, whatever its name says.
    pub fn of(bytes: &[u8]) -> Option<Kind> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Kind::Png)
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Kind::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Kind::Gif)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Kind::Webp)
        } else {
            None
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Kind::Png => "png",
            Kind::Jpeg => "jpg",
            Kind::Gif => "gif",
            Kind::Webp => "webp",
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Kind::Png => "image/png",
            Kind::Jpeg => "image/jpeg",
            Kind::Gif => "image/gif",
            Kind::Webp => "image/webp",
        }
    }
}

/// An image the agent asked to show, read from its file.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub kind: Kind,
    /// The file's name, which the App shows on the image's tag.
    pub name: String,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}, {:?}, {} bytes)", self.name, self.kind, self.bytes.len())
    }
}

/// What an agent held to the project's folder is told of any path outside it: nothing of what is there, or whether
/// anything is.
const OUTSIDE: &str = "This project is shared with other people, so before Proceed you show only pictures from inside its folder.";
/// What an agent on Windows is told of a path on another computer.
const ON_ANOTHER_COMPUTER: &str = "That path is on another computer. Show a picture that is on this one.";

/// The image at `path`, which is relative to the project's `folder` unless it is absolute, if it is
/// one an App can show. The error is said to the agent.
///
/// With `held`, only one inside the folder, links followed: the project is shared with other people, who see what is
/// shown, and nothing the agent does was approved yet.
pub fn read(folder: &Path, path: &str, held: bool) -> Result<Picture> {
    let path = strip_file_uri(path.trim());
    let path = path.trim();
    if path.is_empty() {
        bail!("Give the path of the image to show.");
    }
    let file = folder.join(path);
    let project = folder.to_string_lossy();
    // Judged by its words first, so that nothing on another computer is opened to follow its links.
    if held && !(path_inside(&project, path) && resolves_inside(&project, folder, path, Marks::Names) && !on_a_broken_link(&file)) {
        bail!(OUTSIDE);
    }
    // Windows would sign in there as it opens the file.
    if cfg!(windows) && another_computers(path, &project) {
        bail!(ON_ANOTHER_COMPUTER);
    }
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
    let size = std::fs::metadata(&file).map_err(|_| anyhow!("There is no file at {path}."))?.len();
    if size > MAX_BYTES {
        bail!("{name} is larger than 4 MB. Save a smaller version, such as a JPEG or a smaller size, and show that.");
    }
    let bytes = std::fs::read(&file).map_err(|error| anyhow!("{name} could not be read: {error}"))?;
    let kind = Kind::of(&bytes).ok_or_else(|| anyhow!("{name} is not a PNG, JPEG, GIF or WebP image."))?;
    Ok(Picture { bytes, kind, name })
}

/// Whether a link on the way to the file leads to nothing. Told apart from one that leads out of the folder, it would
/// say that what it names there is missing.
fn on_a_broken_link(file: &Path) -> bool {
    file.ancestors().any(|part| part.is_symlink() && !part.exists())
}

pub(crate) fn folder_of(root: &Path, card: Uuid) -> PathBuf {
    root.join(card.to_string())
}

/// Keeps a copy of the picture with its conversation, and gives its id.
pub fn keep(root: &Path, card: Uuid, picture: &Picture) -> Result<Uuid> {
    let id = Uuid::new_v4();
    keep_as(root, card, id, picture)?;
    Ok(id)
}

/// Keeps a copy of the picture with its conversation under this id. One that is there already stays: an id given here
/// is made from the picture itself.
pub fn keep_as(root: &Path, card: Uuid, id: Uuid, picture: &Picture) -> Result<()> {
    let folder = folder_of(root, card);
    std::fs::create_dir_all(&folder)?;
    let file = folder.join(format!("{id}.{}", picture.kind.extension()));
    if !file.is_file() {
        write_whole(&file, &picture.bytes)?;
    }
    Ok(())
}

/// A kept picture of this conversation's, and its kind. Ids are parsed, so no path leaves the folder.
pub fn kept(root: &Path, card: Uuid, id: Uuid) -> Option<(Vec<u8>, Kind)> {
    let folder = folder_of(root, card);
    Kind::ALL.into_iter().find_map(|kind| std::fs::read(folder.join(format!("{id}.{}", kind.extension()))).ok().map(|bytes| (bytes, kind)))
}

/// Keeps a picture that is kept with one of them with the other too: a room's, with the conversation that is handed
/// the post it went with.
pub fn share(root: &Path, from: Uuid, to: Uuid, id: Uuid) -> Result<()> {
    if is_kept(root, to, id) {
        return Ok(());
    }
    let (bytes, kind) = kept(root, from, id).ok_or_else(|| anyhow!("that picture is not on this machine"))?;
    keep_as(root, to, id, &Picture { bytes, kind, name: String::new() })
}

/// Deletes the pictures kept with a room.
pub fn forget(root: &Path, room: Uuid) -> Result<()> {
    match std::fs::remove_dir_all(folder_of(root, room)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Whether a picture is kept with this conversation.
pub fn is_kept(root: &Path, card: Uuid, id: Uuid) -> bool {
    let folder = folder_of(root, card);
    Kind::ALL.into_iter().any(|kind| folder.join(format!("{id}.{}", kind.extension())).is_file())
}

/// A kept picture's width and height, read from its header alone.
pub fn dimensions(root: &Path, card: Uuid, id: Uuid) -> Option<(u32, u32)> {
    let folder = folder_of(root, card);
    Kind::ALL.into_iter().find_map(|kind| {
        let file = folder.join(format!("{id}.{}", kind.extension()));
        image::ImageReader::open(file).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
    })
}

/// What an App is sent of a kept picture instead of the original, by the rule measured in
/// `docs/image-delivery.md`: WebP with sharp colour conversion, at most this long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rendition {
    /// For lists and the conversation's strip.
    Thumb,
    /// What a tap opens.
    Display,
}

impl Rendition {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "thumb" => Some(Rendition::Thumb),
            "display" => Some(Rendition::Display),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Rendition::Thumb => "thumb",
            Rendition::Display => "display",
        }
    }

    /// The longest side, in pixels, and the WebP quality.
    fn rule(self) -> (u32, f32) {
        match self {
            Rendition::Thumb => (256, 80.0),
            Rendition::Display => (1600, 90.0),
        }
    }
}

/// A copy an App is sent, and whether it is the original itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub bytes: Vec<u8>,
    pub kind: Kind,
    pub original: bool,
}

/// A copy of a kept picture, made the first time it is asked for and kept beside the original as
/// `<id>.<rendition>.webp`, or as `<id>.<rendition>.original` when the original itself is sent: it is
/// animated, or no copy would be smaller. None when the picture is not kept, or a thumbnail cannot be
/// made of it. A display copy that cannot be made is the original.
pub fn copy(root: &Path, card: Uuid, id: Uuid, rendition: Rendition) -> Option<Sent> {
    let folder = folder_of(root, card);
    let made = folder.join(format!("{id}.{}.webp", rendition.name()));
    let same = folder.join(format!("{id}.{}.original", rendition.name()));
    if let Ok(bytes) = std::fs::read(&made) {
        return Some(Sent { bytes, kind: Kind::Webp, original: false });
    }
    let (original, kind) = kept(root, card, id)?;
    let as_original = |original: Vec<u8>| Some(Sent { bytes: original, kind, original: true });
    if same.exists() {
        return as_original(original);
    }
    match smaller(&original, kind, rendition) {
        Made::Smaller(bytes) => {
            keep_atomically(&made, &bytes);
            Some(Sent { bytes, kind: Kind::Webp, original: false })
        }
        // A thumbnail of something unreadable would be the whole original, which a list must not fetch.
        Made::Unreadable if rendition == Rendition::Thumb => None,
        Made::Original | Made::Unreadable => {
            keep_atomically(&same, b"");
            as_original(original)
        }
    }
}

/// Makes both copies an App is sent, so the first look at a picture waits only for the trip. On this
/// PC a display copy takes about 0.4 s and a thumbnail 0.07 s (`examples/copy_timing.rs`).
pub fn prepare(root: &Path, card: Uuid, id: Uuid) {
    for rendition in [Rendition::Thumb, Rendition::Display] {
        copy(root, card, id, rendition);
    }
}

enum Made {
    Smaller(Vec<u8>),
    /// An animated display copy, or one no smaller than the original.
    Original,
    Unreadable,
}

/// The picture made smaller by the rule, if it is to be.
fn smaller(original: &[u8], kind: Kind, rendition: Rendition) -> Made {
    match moving(original, kind) {
        None => return Made::Unreadable,
        Some(true) if rendition == Rendition::Display => return Made::Original,
        // A moving picture's thumbnail is its first frame, which is what the image crate reads.
        Some(_) => {}
    }
    let Ok(picture) = image::load_from_memory(original) else { return Made::Unreadable };
    let (side, quality) = rendition.rule();
    let picture = if picture.width().max(picture.height()) > side { picture.resize(side, side, image::imageops::FilterType::Lanczos3) } else { picture };
    let rgba = picture.to_rgba8();
    let (width, height) = rgba.dimensions();
    let Ok(mut config) = webp::WebPConfig::new() else { return Made::Unreadable };
    config.quality = quality;
    config.use_sharp_yuv = 1;
    let encoded = if rgba.pixels().all(|pixel| pixel.0[3] == 255) {
        let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
        webp::Encoder::from_rgb(rgb.as_raw(), width, height).encode_advanced(&config).map(|memory| memory.to_vec())
    } else {
        webp::Encoder::from_rgba(rgba.as_raw(), width, height).encode_advanced(&config).map(|memory| memory.to_vec())
    };
    match encoded {
        Ok(encoded) if encoded.len() < original.len() => Made::Smaller(encoded),
        Ok(_) => Made::Original,
        Err(_) => Made::Unreadable,
    }
}

/// Whether a GIF or WebP has more than one frame. None when it cannot be read.
fn moving(original: &[u8], kind: Kind) -> Option<bool> {
    use image::AnimationDecoder;
    let cursor = std::io::Cursor::new(original);
    match kind {
        Kind::Gif => image::codecs::gif::GifDecoder::new(cursor).ok().map(|gif| gif.into_frames().take(2).count() > 1),
        Kind::Webp => image::codecs::webp::WebPDecoder::new(cursor).ok().map(|webp| webp.has_animation()),
        Kind::Png | Kind::Jpeg => Some(false),
    }
}

/// The longest side of a picture an agent opens from its whiteboard, in pixels: what an App makes a pasted one, and under
/// the size Claude makes smaller itself.
const LOOKED_AT: u32 = 2400;
/// A picture made for an agent goes as JPEG when it is larger than this as PNG.
const LARGEST_PNG: usize = 3 * 1024 * 1024;
/// The most a picture may take once it is decoded. A small file can say it is a picture larger than the memory.
const MAX_DECODED: u64 = 512 * 1024 * 1024;

/// A line to draw on a picture, in its pixels: points joined one to the next, or a dot when there is one.
pub(crate) struct Stroke {
    pub(crate) path: Vec<(f64, f64)>,
    pub(crate) width: f64,
    pub(crate) color: [u8; 3],
}

/// What an agent is sent of a kept picture it opens.
pub(crate) enum Drawn {
    /// Drawn on, or made smaller.
    Made(Vec<u8>, Kind),
    /// The kept file: nothing in it changes.
    Kept,
    /// The kept file too, since it cannot be decoded here.
    Unreadable,
}

/// A picture's decoder, and how it is turned to be shown: a photo's camera notes that beside it, and an App follows it.
fn decoder(bytes: &[u8]) -> Option<(impl image::ImageDecoder + '_, image::metadata::Orientation)> {
    use image::ImageDecoder;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    let turned = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    Some((decoder, turned))
}

/// A picture's width and height as an App shows it, read from its header alone.
pub(crate) fn shown_size(bytes: &[u8]) -> Option<(u32, u32)> {
    use image::{metadata::Orientation, ImageDecoder};
    let (decoder, turned) = decoder(bytes)?;
    let (width, height) = decoder.dimensions();
    let on_its_side = matches!(turned, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
    Some(if on_its_side { (height, width) } else { (width, height) })
}

/// The size an agent is sent a picture of this size in: the same shape, at most [`LOOKED_AT`] long.
pub(crate) fn fitted((width, height): (u32, u32)) -> (u32, u32) {
    let long = width.max(height);
    if long <= LOOKED_AT {
        return (width, height);
    }
    let side = |side: u32| (f64::from(side) * f64::from(LOOKED_AT) / f64::from(long)).round().max(1.0) as u32;
    (side(width), side(height))
}

/// A picture made this size with the strokes, which are in the pixels of that size, drawn on it.
pub(crate) fn drawn_on(bytes: &[u8], size: (u32, u32), strokes: &[Stroke]) -> Drawn {
    if strokes.is_empty() && shown_size(bytes) == Some(size) {
        return Drawn::Kept;
    }
    let Some(mut picture) = upright(bytes) else { return Drawn::Unreadable };
    let resized = (picture.width(), picture.height()) != size;
    if resized {
        picture = picture.resize_exact(size.0, size.1, image::imageops::FilterType::Lanczos3);
    }
    let mut picture = picture.into_rgba8();
    let mut painted = false;
    for stroke in strokes {
        painted |= paint(&mut picture, stroke);
    }
    // Every stroke was beside the picture.
    if !resized && !painted {
        return Drawn::Kept;
    }
    encoded(&picture).map_or(Drawn::Unreadable, |(bytes, kind)| Drawn::Made(bytes, kind))
}

/// A picture decoded, and turned as an App shows it.
fn upright(bytes: &[u8]) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    let (decoder, turned) = decoder(bytes)?;
    if decoder.total_bytes() > MAX_DECODED {
        return None;
    }
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(turned);
    Some(picture)
}

/// Paints every pixel of the picture whose middle is within half the stroke's width of it, and says whether there was one.
fn paint(picture: &mut image::RgbaImage, stroke: &Stroke) -> bool {
    let (width, height) = picture.dimensions();
    let half = stroke.width / 2.0;
    let [red, green, blue] = stroke.color;
    // The pixels from one to the other along one side of the picture, as far as it goes.
    let span = |from: f64, to: f64, side: u32| (from.min(to) - half).floor().max(0.0) as u32..(from.max(to) + half).ceil().clamp(0.0, f64::from(side)) as u32;
    let mut painted = false;
    for (index, &(x, y)) in stroke.path.iter().enumerate() {
        let (to_x, to_y) = match stroke.path.get(index + 1) {
            Some(&next) => next,
            // A path of one point is a dot.
            None if index == 0 => (x, y),
            None => break,
        };
        let (dx, dy) = (to_x - x, to_y - y);
        let length = dx * dx + dy * dy;
        // Where the segment is at this height, or its end nearest to it.
        let across = |level: f64| x + ((level - y) / dy).clamp(0.0, 1.0) * dx;
        for row in span(y, to_y, height) {
            // Only the stretch of it within half the width of this row reaches a pixel here: all of a level one.
            let middle = f64::from(row) + 0.5;
            let (from, to) = if dy == 0.0 { (x, to_x) } else { (across(middle - half), across(middle + half)) };
            for column in span(from, to, width) {
                let (px, py) = (f64::from(column) + 0.5 - x, f64::from(row) + 0.5 - y);
                let along = if length > 0.0 { ((px * dx + py * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let (off_x, off_y) = (px - along * dx, py - along * dy);
                if off_x * off_x + off_y * off_y <= half * half {
                    picture.put_pixel(column, row, image::Rgba([red, green, blue, 255]));
                    painted = true;
                }
            }
        }
    }
    painted
}

/// A picture made here as it is sent: PNG, or JPEG on white when that is large.
fn encoded(picture: &image::RgbaImage) -> Option<(Vec<u8>, Kind)> {
    let (width, height) = picture.dimensions();
    let on_white = image::RgbImage::from_fn(width, height, |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
        let over = |part: u8| ((u32::from(part) * u32::from(alpha) + 255 * (255 - u32::from(alpha))) / 255) as u8;
        image::Rgb([over(red), over(green), over(blue)])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    if picture.pixels().all(|pixel| pixel.0[3] == 255) {
        on_white.write_to(&mut png, image::ImageFormat::Png).ok()?;
    } else {
        picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
    }
    let png = png.into_inner();
    if png.len() <= LARGEST_PNG {
        return Some((png, Kind::Png));
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&on_white).ok()?;
    Some((jpeg, Kind::Jpeg))
}

/// Written whole or not at all, so a reader never finds half a copy. A copy that could not be written is made again.
fn keep_atomically(path: &Path, bytes: &[u8]) {
    let _ = write_whole(path, bytes);
}

pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension(format!("part-{}", Uuid::new_v4()));
    let written = std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_only::tests::{follows_links, link};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn an_image_is_known_by_its_first_bytes() {
        assert_eq!(Kind::of(PNG), Some(Kind::Png));
        assert_eq!(Kind::of(&[0xff, 0xd8, 0xff, 0xe0]), Some(Kind::Jpeg));
        assert_eq!(Kind::of(b"GIF89a.."), Some(Kind::Gif));
        assert_eq!(Kind::of(b"RIFF\0\0\0\0WEBPVP8 "), Some(Kind::Webp));
        assert_eq!(Kind::of(b"<svg xmlns="), None);
        assert_eq!(Kind::of(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn an_agent_shows_an_image_from_the_project_and_is_told_what_is_wrong_with_others() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("shots")).unwrap();
        std::fs::write(project.path().join("shots/cart.png"), PNG).unwrap();
        let picture = read(project.path(), "shots/cart.png", false).unwrap();
        assert_eq!((picture.kind, picture.name.as_str()), (Kind::Png, "cart.png"));
        let absolute = project.path().join("shots/cart.png");
        assert_eq!(read(Path::new("/elsewhere"), &absolute.to_string_lossy(), false).unwrap(), picture);

        std::fs::write(project.path().join("notes.png"), b"just text").unwrap();
        assert!(read(project.path(), "notes.png", false).unwrap_err().to_string().contains("not a PNG, JPEG, GIF or WebP"));
        assert!(read(project.path(), "missing.png", false).unwrap_err().to_string().contains("no file at missing.png"));
        let large = std::fs::File::create(project.path().join("large.png")).unwrap();
        large.set_len(MAX_BYTES + 1).unwrap();
        assert!(read(project.path(), "large.png", false).unwrap_err().to_string().contains("larger than 4 MB"));
        assert!(read(project.path(), "  ", false).is_err());
    }

    /// An agent held to the folder of a shared project is told the same of every path outside it, also through a link:
    /// whether a file is there, too large or no picture stays unknown. One inside is read, and an outside one is too once
    /// the agent is held no longer.
    #[test]
    fn an_agent_held_to_the_folder_shows_nothing_from_outside_and_learns_nothing_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let (shop, outside, gone) = (dir.path().join("shop"), dir.path().join("outside"), dir.path().join("gone"));
        for folder in [&shop, &outside, &gone] {
            std::fs::create_dir(folder).unwrap();
        }
        std::fs::write(shop.join("cart.png"), PNG).unwrap();
        std::fs::write(outside.join("passport.png"), PNG).unwrap();
        std::fs::write(outside.join("notes.png"), b"just text").unwrap();
        std::fs::File::create(outside.join("large.png")).unwrap().set_len(MAX_BYTES + 1).unwrap();
        link(&shop.join("link"), &outside);
        link(&shop.join("broken"), &gone);
        std::fs::remove_dir(&gone).unwrap();

        let whole = |folder: &Path, name: &str| folder.join(name).to_string_lossy().into_owned();
        for path in [
            whole(&outside, "passport.png"),
            whole(&outside, "notes.png"),
            whole(&outside, "large.png"),
            whole(&outside, "missing.png"),
            "../outside/passport.png".into(),
            "../outside/missing.png".into(),
            "link/passport.png".into(),
            "link/large.png".into(),
            "link/missing.png".into(),
            whole(&shop, "link/passport.png"),
            "broken/passport.png".into(),
            "broken".into(),
        ] {
            assert_eq!(read(&shop, &path, true).unwrap_err().to_string(), OUTSIDE, "{path}");
        }
        for path in ["cart.png".to_string(), whole(&shop, "cart.png")] {
            assert_eq!(read(&shop, &path, true).unwrap().name, "cart.png", "{path}");
        }
        assert!(read(&shop, "missing.png", true).unwrap_err().to_string().contains("no file at missing.png"), "inside it is told what is wrong");
        assert_eq!(read(&shop, &whole(&outside, "passport.png"), false).unwrap().name, "passport.png");
        if follows_links("an_agent_held_to_the_folder_shows_nothing_from_outside_and_learns_nothing_of_it", &shop.join("link")) {
            assert_eq!(read(&shop, "link/passport.png", false).unwrap().name, "passport.png");
        }
    }

    /// A picture as an agent might show one: busy enough that a lossless PNG of it is large.
    fn screenshot(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let picture = image::RgbaImage::from_fn(width, height, |x, y| {
            let noise = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) % 251;
            let band = if (y / 24) % 2 == 0 { 230 } else { 40 };
            image::Rgba([(x % 256) as u8, band, noise as u8, if alpha && x < width / 2 { 128 } else { 255 }])
        });
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(picture).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    fn kept_picture(root: &Path, card: Uuid, bytes: Vec<u8>, kind: Kind) -> Uuid {
        keep(root, card, &Picture { bytes, kind, name: "shot".into() }).unwrap()
    }

    fn decoded(sent: &Sent) -> image::DynamicImage {
        image::load_from_memory(&sent.bytes).unwrap()
    }

    #[test]
    fn the_copies_follow_the_measured_rule_and_are_made_once() {
        let root = tempfile::tempdir().unwrap();
        let card = Uuid::new_v4();
        let original = screenshot(2400, 1200, false);
        let id = kept_picture(root.path(), card, original.clone(), Kind::Png);

        let display = copy(root.path(), card, id, Rendition::Display).unwrap();
        assert_eq!((display.kind, display.original), (Kind::Webp, false));
        assert!(display.bytes.len() < original.len());
        assert_eq!((decoded(&display).width(), decoded(&display).height()), (1600, 800));
        let thumb = copy(root.path(), card, id, Rendition::Thumb).unwrap();
        assert_eq!((thumb.kind, decoded(&thumb).width(), decoded(&thumb).height()), (Kind::Webp, 256, 128));

        // Kept beside the original, and read from there afterwards.
        let made = folder_of(root.path(), card).join(format!("{id}.display.webp"));
        assert_eq!(std::fs::read(&made).unwrap(), display.bytes);
        std::fs::write(&made, b"kept").unwrap();
        assert_eq!(copy(root.path(), card, id, Rendition::Display).unwrap().bytes, b"kept");
        // The original is untouched, and no half-written file is left.
        assert_eq!(kept(root.path(), card, id).unwrap().0, original);
        let names: Vec<String> = std::fs::read_dir(folder_of(root.path(), card)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|name| !name.contains("part-")), "{names:?}");
    }

    #[test]
    fn both_copies_are_made_ahead_of_the_first_look() {
        let root = tempfile::tempdir().unwrap();
        let card = Uuid::new_v4();
        let id = kept_picture(root.path(), card, screenshot(1800, 900, false), Kind::Png);
        prepare(root.path(), card, id);
        for name in ["thumb", "display"] {
            assert!(folder_of(root.path(), card).join(format!("{id}.{name}.webp")).exists(), "{name}");
        }
    }

    #[test]
    fn a_smaller_picture_keeps_its_size_and_transparency() {
        let root = tempfile::tempdir().unwrap();
        let card = Uuid::new_v4();
        let id = kept_picture(root.path(), card, screenshot(900, 600, true), Kind::Png);
        let display = decoded(&copy(root.path(), card, id, Rendition::Display).unwrap());
        assert_eq!((display.width(), display.height()), (900, 600));
        let rgba = display.to_rgba8();
        assert!(rgba.get_pixel(10, 10).0[3] < 255 && rgba.get_pixel(890, 10).0[3] == 255);
    }

    #[test]
    fn a_moving_picture_is_sent_as_it_is_and_its_thumbnail_is_its_first_frame() {
        use image::codecs::gif::GifEncoder;
        let root = tempfile::tempdir().unwrap();
        let card = Uuid::new_v4();
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            for shade in [0u8, 255] {
                let frame = image::RgbaImage::from_pixel(400, 300, image::Rgba([shade, 0, 0, 255]));
                encoder.encode_frame(image::Frame::new(frame)).unwrap();
            }
        }
        let id = kept_picture(root.path(), card, gif.clone(), Kind::Gif);
        let display = copy(root.path(), card, id, Rendition::Display).unwrap();
        assert_eq!((display.bytes, display.kind, display.original), (gif.clone(), Kind::Gif, true));
        assert!(folder_of(root.path(), card).join(format!("{id}.display.original")).exists());
        assert_eq!(copy(root.path(), card, id, Rendition::Display).unwrap().bytes, gif, "the second time too");
        let thumb = copy(root.path(), card, id, Rendition::Thumb).unwrap();
        assert_eq!((thumb.kind, thumb.original), (Kind::Webp, false));
        assert_eq!(decoded(&thumb).width(), 256);
    }

    #[test]
    fn nothing_is_made_of_a_picture_that_is_not_kept_or_cannot_be_read() {
        let root = tempfile::tempdir().unwrap();
        let card = Uuid::new_v4();
        assert_eq!(copy(root.path(), card, Uuid::new_v4(), Rendition::Display), None);
        let id = kept_picture(root.path(), card, PNG.to_vec(), Kind::Png);
        assert_eq!(copy(root.path(), card, id, Rendition::Thumb), None);
        assert_eq!(copy(root.path(), card, id, Rendition::Display), Some(Sent { bytes: PNG.to_vec(), kind: Kind::Png, original: true }));
        assert_eq!(Rendition::parse("poster"), None);
    }

    /// An agent opens a picture larger than it is sent one: the stroke is where the smaller picture has it, as wide as it
    /// says, and everything beside it is as without the stroke.
    #[test]
    fn a_stroke_lands_on_the_right_pixels_of_a_picture_made_smaller() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_fn(3000, 300, |x, y| image::Rgba([(x / 20) as u8, (y / 2) as u8, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let size = fitted(shown_size(&png).unwrap());
        assert_eq!(size, (2400, 240));
        let drawn = |strokes: &[Stroke]| match drawn_on(&png, size, strokes) {
            Drawn::Made(bytes, Kind::Png) => image::load_from_memory(&bytes).unwrap().to_rgba8(),
            _ => panic!("not made smaller as PNG"),
        };
        let plain = drawn(&[]);
        let marked = drawn(&[Stroke { path: vec![(100.0, 120.0), (2300.0, 120.0)], width: 12.0, color: [0x7b, 0x5c, 0xff] }]);
        assert_eq!((plain.dimensions(), marked.dimensions()), (size, size));
        for (x, y) in [(100, 120), (1200, 114), (1200, 125), (2300, 120)] {
            assert_eq!(marked.get_pixel(x, y).0, [0x7b, 0x5c, 0xff, 255], "on it, at {x},{y}");
        }
        for (x, y) in [(80, 120), (1200, 113), (1200, 126), (2320, 120)] {
            assert_eq!(marked.get_pixel(x, y), plain.get_pixel(x, y), "beside it, at {x},{y}");
        }
    }

    #[test]
    fn a_kept_image_is_found_only_in_its_own_conversation() {
        let root = tempfile::tempdir().unwrap();
        let (card, other) = (Uuid::new_v4(), Uuid::new_v4());
        let picture = Picture { bytes: PNG.to_vec(), kind: Kind::Png, name: "cart.png".into() };
        let id = keep(root.path(), card, &picture).unwrap();
        assert_eq!(kept(root.path(), card, id), Some((PNG.to_vec(), Kind::Png)));
        assert_eq!(kept(root.path(), other, id), None);
        assert_eq!(kept(root.path(), card, Uuid::new_v4()), None);
    }
}
