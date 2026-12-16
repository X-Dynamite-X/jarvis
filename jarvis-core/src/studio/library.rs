//! The studio's pictures: PNG files in `<data>/studio/pictures/` and what is known of each
//! (what was asked, the model, the seed, the picture it was made from).

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use serde::{Deserialize, Serialize};

use super::video::Footage;
use crate::life::store::JsonFile;

/// A picture larger than this on a side is made smaller when it comes in.
const LARGEST: u32 = 4096;
const MAX_DECODED: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    pub id: String,
    /// As you said it; empty for a picture you brought.
    pub prompt: String,
    /// As the model read it.
    pub sent: String,
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub seconds: f64,
    pub created: f64,
    /// The picture this one was changed from.
    pub parent: Option<String>,
    /// Set for a video; its PNG is then the picture it is shown by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<Footage>,
}

/// A name for something new, in the order they are made.
pub(super) fn new_id() -> String {
    let unique = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), &unique[..6])
}

pub struct Library {
    folder: PathBuf,
    list: JsonFile,
}

impl Library {
    pub fn new(studio: &Path) -> Self {
        Self { folder: studio.join("pictures"), list: JsonFile::new(studio.join("library.json")) }
    }

    /// The newest first.
    pub fn all(&self) -> Vec<Picture> {
        let mut all: Vec<Picture> = self.list.read();
        all.reverse();
        all
    }

    pub fn get(&self, id: &str) -> Option<Picture> {
        self.list.read::<Vec<Picture>>().into_iter().find(|p| p.id == id)
    }

    /// The file of a picture in the list (an id that is not there has none).
    pub fn file(&self, id: &str) -> Option<PathBuf> {
        self.get(id).map(|p| self.folder.join(format!("{}.png", p.id)))
    }

    /// The MP4 of a video in the list.
    pub fn video_file(&self, id: &str) -> Option<PathBuf> {
        self.get(id).filter(|p| p.video.is_some()).map(|p| self.folder.join(format!("{}.mp4", p.id)))
    }

    /// Keep a video (its file is moved here) with the picture it is shown by.
    pub fn add_video(&self, file: &Path, poster: &RgbImage, about: Picture) -> Result<Picture, String> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        let kept = self.add(poster, about)?;
        let to = self.folder.join(format!("{}.mp4", kept.id));
        if let Err(e) = std::fs::rename(file, to) {
            let _ = self.remove(&kept.id);
            return Err(e.to_string());
        }
        Ok(kept)
    }

    /// Keep a picture; its id, size and time are filled in.
    pub fn add(&self, image: &RgbImage, mut about: Picture) -> Result<Picture, String> {
        use std::os::unix::fs::PermissionsExt;
        about.id = new_id();
        about.created = crate::events::now();
        (about.width, about.height) = image.dimensions();
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let file = self.folder.join(format!("{}.png", about.id));
        image.save(&file).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        self.list.update(|all: &mut Vec<Picture>| all.push(about.clone())).map_err(|e| e.to_string())?;
        Ok(about)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let file = self.file(id).ok_or("no such picture")?;
        let video = self.video_file(id);
        self.list.update(|all: &mut Vec<Picture>| all.retain(|p| p.id != id)).map_err(|e| e.to_string())?;
        for file in [Some(file), video].into_iter().flatten() {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Read a picture's bytes, turned the way its camera held it and no larger than the studio
/// takes.
pub fn read_picture(bytes: &[u8]) -> Result<RgbImage, String> {
    let unreadable = |e: image::ImageError| format!("the picture cannot be read: {e}");
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let turned = decoder.orientation().map_err(unreadable)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    picture.apply_orientation(turned);
    if picture.width().max(picture.height()) > LARGEST {
        picture = picture.resize(LARGEST, LARGEST, image::imageops::FilterType::Lanczos3);
    }
    Ok(picture.to_rgb8())
}

pub fn png(image: &RgbImage) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    image.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_kept_found_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path());
        let image = RgbImage::from_pixel(20, 10, image::Rgb([1, 2, 3]));
        let first = library.add(&image, Picture { prompt: "قطة".into(), ..Default::default() }).unwrap();
        let second = library.add(&image, Picture { parent: Some(first.id.clone()), ..Default::default() }).unwrap();
        assert_eq!((first.width, first.height), (20, 10));
        assert_eq!(library.all().iter().map(|p| p.id.clone()).collect::<Vec<_>>(), [second.id.clone(), first.id.clone()]);
        let kept = std::fs::read(library.file(&first.id).unwrap()).unwrap();
        assert_eq!(read_picture(&kept).unwrap(), image);
        assert!(library.file("../library").is_none());
        library.remove(&first.id).unwrap();
        assert!(library.get(&first.id).is_none() && library.remove(&first.id).is_err());
        assert!(read_picture(b"not a picture").is_err());
    }
}
