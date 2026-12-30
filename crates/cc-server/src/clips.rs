use std::path::PathBuf;
use std::time::SystemTime;

use cc_core::{ClipFile, is_slug};

/// The folder with the finished clips, one folder for each. Only what a person has brought is ever
/// taken away.
pub struct Clips(PathBuf);

/// A clip that is there. `file` is nothing when `clip.json` cannot be read.
pub struct Found {
    pub slug: String,
    pub video: PathBuf,
    pub file: Option<ClipFile>,
}

impl Clips {
    #[must_use]
    pub const fn new(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// The newest first.
    ///
    /// # Errors
    /// When the folder itself cannot be read.
    pub fn all(&self) -> std::io::Result<Vec<Found>> {
        let mut found: Vec<(SystemTime, Found)> = Vec::new();
        for entry in std::fs::read_dir(&self.0)? {
            let name = entry?.file_name();
            let Some(clip) = name.to_str().and_then(|slug| self.find(slug)) else { continue };
            let at = std::fs::metadata(&clip.video)?.modified()?;
            found.push((at, clip));
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.slug.cmp(&b.1.slug)));
        Ok(found.into_iter().map(|(_, clip)| clip).collect())
    }

    /// Takes the folder of a clip that a person has brought out of the way, and then away.
    ///
    /// # Errors
    /// When the clip is not of that kind, or the folder cannot be changed.
    pub fn discard(&self, found: &Found) -> std::io::Result<()> {
        if !found.file.as_ref().is_some_and(|file| file.uploaded) {
            return Err(std::io::Error::other("this clip was not brought by a person"));
        }
        let gone = self.0.join(format!(".gone-{}", found.slug));
        std::fs::rename(self.0.join(&found.slug), &gone)?;
        std::fs::remove_dir_all(gone)
    }

    #[must_use]
    pub fn find(&self, slug: &str) -> Option<Found> {
        if !is_slug(slug) {
            return None;
        }
        let folder = self.0.join(slug);
        let video = folder.join("clip.mp4");
        if !video.is_file() {
            return None;
        }
        let read = std::fs::read(folder.join("clip.json")).map_err(|e| e.to_string());
        let file = read.and_then(|file| serde_json::from_slice(&file).map_err(|e| e.to_string()));
        let file =
            file.inspect_err(|error| tracing::warn!(slug, error, "clip.json cannot be read"));
        Some(Found { slug: slug.into(), video, file: file.ok() })
    }
}
