//! Pictures and files that came with a message, kept with its conversation:
//! `<data>/attachments/<conversation id>/<file>`. The conversation shows them again, and
//! the model is told where they are so it can look at them in a later question. They go
//! when the conversation is deleted. Nothing is kept in incognito mode (the caller checks).

use std::path::{Path, PathBuf};

use base64::Engine;

/// The largest file kept from a chat message.
pub const MAX_BYTES: usize = 25 * 1024 * 1024;

#[derive(Clone)]
pub struct Attachments {
    root: PathBuf,
}

/// The extension of a picture, from its first bytes.
fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        [b'B', b'M', ..] => Some("bmp"),
        _ => None,
    }
}

/// A file name that stays inside its folder: no separators, no leading dot, at most 80
/// characters (the extension kept).
fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("").trim().trim_start_matches('.');
    let cleaned: String = base.chars().map(|c| if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    if cleaned.is_empty() {
        return "file".into();
    }
    let (stem, ext) = match cleaned.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 8 => (stem.to_string(), format!(".{ext}")),
        _ => (cleaned.clone(), String::new()),
    };
    let stem: String = stem.chars().take(80 - ext.chars().count()).collect();
    format!("{stem}{ext}")
}

/// A conversation id or file name that cannot leave the attachments folder.
fn plain(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && !part.contains(['/', '\\'])
}

impl Attachments {
    pub fn new(data: &Path) -> Self {
        Self { root: data.join("attachments") }
    }

    fn folder(&self, conversation: &str) -> std::io::Result<PathBuf> {
        if !plain(conversation) {
            return Err(std::io::Error::other("bad conversation id"));
        }
        let folder = self.root.join(conversation);
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// A free name in `folder`: `name`, else `stem-2.ext`, `stem-3.ext`…
    fn free(folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(name);
        if !path.exists() {
            return path;
        }
        let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
        (2..).map(|n| folder.join(format!("{stem}-{n}{ext}"))).find(|p| !p.exists()).unwrap_or(path)
    }

    /// Keep a base64 picture (a `data:` URL is accepted too); its path.
    pub fn save_image(&self, conversation: &str, b64: &str) -> std::io::Result<PathBuf> {
        let raw = b64.split_once("base64,").map_or(b64, |(_, data)| data).trim();
        let bytes = base64::engine::general_purpose::STANDARD.decode(raw).map_err(std::io::Error::other)?;
        let ext = image_extension(&bytes).ok_or_else(|| std::io::Error::other("not a picture"))?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = Self::free(&self.folder(conversation)?, &format!("image-{stamp}.{ext}"));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    /// Keep a file under its own (cleaned) name; its path.
    pub fn save_file(&self, conversation: &str, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        if bytes.len() > MAX_BYTES {
            return Err(std::io::Error::other(format!("{name} is larger than {} MB", MAX_BYTES / 1024 / 1024)));
        }
        let path = Self::free(&self.folder(conversation)?, &clean_name(name));
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    /// The kept file `name` of `conversation`, when there is one.
    pub fn find(&self, conversation: &str, name: &str) -> Option<PathBuf> {
        (plain(conversation) && plain(name)).then(|| self.root.join(conversation).join(name)).filter(|p| p.is_file())
    }

    /// The dashboard's address of a kept file (`None` when it is not one of ours).
    pub fn url(&self, path: &str) -> Option<String> {
        let rest = Path::new(path).strip_prefix(&self.root).ok()?;
        let mut parts = rest.iter().map(|p| p.to_string_lossy().into_owned());
        let (conversation, name) = (parts.next()?, parts.next()?);
        parts.next().is_none().then(|| format!("/api/attachments/{conversation}/{}", urlencode(&name)))
    }

    pub fn remove_conversation(&self, conversation: &str) {
        if plain(conversation) {
            let _ = std::fs::remove_dir_all(self.root.join(conversation));
        }
    }
}

fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Whether a kept file is a picture (by its extension).
pub fn is_image(path: &str) -> bool {
    let lower = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"].iter().any(|ext| lower.ends_with(ext))
}

/// What the model is told about a message's kept files, in the history.
pub fn note(paths: &[String]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let (images, files): (Vec<&String>, Vec<&String>) = paths.iter().partition(|p| is_image(p));
    let mut parts = vec![];
    if !images.is_empty() {
        parts.push(format!(
            "pictures kept at {} (look at one again with image_look)",
            images.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    if !files.is_empty() {
        parts.push(format!(
            "files kept at {} (read them with file_ask or read_file)",
            files.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    format!("[Attached: {}.]", parts.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    #[test]
    fn pictures_and_files_are_kept_per_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Attachments::new(dir.path());
        let image = store.save_image("conv_a", &format!("data:image/png;base64,{PNG}")).unwrap();
        assert!(image.extension().unwrap() == "png" && image.starts_with(dir.path().join("attachments/conv_a")));
        let again = store.save_image("conv_a", PNG).unwrap();
        assert_ne!(image, again, "a second picture in the same second gets its own name");
        let file = store.save_file("conv_a", "../../etc/report.pdf", b"%PDF").unwrap();
        assert_eq!(file.file_name().unwrap(), "report.pdf");
        assert!(store.save_image("conv_a", "aGVsbG8=").is_err(), "text is not a picture");
        assert!(store.save_image("../x", PNG).is_err());

        let url = store.url(&image.to_string_lossy()).unwrap();
        assert!(url.starts_with("/api/attachments/conv_a/image-"));
        assert_eq!(store.find("conv_a", "report.pdf"), Some(file.clone()));
        assert_eq!(store.find("conv_a", "../conv_a/report.pdf"), None);
        assert_eq!(store.url("/etc/passwd"), None);

        store.remove_conversation("conv_a");
        assert!(!file.exists() && !image.exists());
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("قائمة الأسعار.xlsx"), "قائمة الأسعار.xlsx");
        assert_eq!(clean_name(".bashrc"), "bashrc");
        assert_eq!(clean_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(clean_name(""), "file");
        assert_eq!(clean_name(&format!("{}.pdf", "x".repeat(200))).chars().count(), 80);
    }

    #[test]
    fn the_model_is_told_where_things_are() {
        assert_eq!(note(&[]), "");
        let text = note(&["/a/image-1.png".into(), "/a/report.pdf".into()]);
        assert!(text.contains("pictures kept at /a/image-1.png (look at one again with image_look)"));
        assert!(text.contains("files kept at /a/report.pdf (read them with file_ask or read_file)"));
    }
}
