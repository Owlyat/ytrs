//! Artwork lookup for local files.

use std::path::Path;

use image::DynamicImage;
use lofty::file::{TaggedFile, TaggedFileExt};
use lofty::picture::PictureType;

/// Folder images that stand for every track next to them.
const FOLDER_NAMES: [&str; 4] = ["cover", "folder", "front", "album"];
const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// Embedded picture from any tag (front cover first), else an image named
/// after the file, else a folder cover.
pub(crate) fn load(tagged: &TaggedFile, path: &Path) -> Option<DynamicImage> {
    let pictures = || tagged.tags().iter().flat_map(|tag| tag.pictures());
    pictures()
        .filter(|p| p.pic_type() == PictureType::CoverFront)
        .chain(pictures())
        .find_map(|p| image::load_from_memory(p.data()).ok())
        .or_else(|| sidecar(path))
}

fn sidecar(path: &Path) -> Option<DynamicImage> {
    let same_name = EXTENSIONS.iter().map(|ext| path.with_extension(ext));
    let folder = FOLDER_NAMES.iter().flat_map(|name| {
        EXTENSIONS
            .iter()
            .map(move |ext| path.with_file_name(format!("{name}.{ext}")))
    });
    same_name
        .chain(folder)
        .filter(|candidate| candidate.is_file())
        .find_map(|candidate| image::open(candidate).ok())
}
