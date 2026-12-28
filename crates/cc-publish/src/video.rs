use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::{FileExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use aws_lc_rs::digest::{Context, SHA256};
use futures_util::{Stream, stream};

const PART: usize = 256 * 1024;

/// By this we know that nobody has touched a file since.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp([i64; 6]);

impl Stamp {
    fn of(about: &Metadata) -> Self {
        Self([
            about.ino().cast_signed(),
            about.len().cast_signed(),
            about.mtime(),
            about.mtime_nsec(),
            about.ctime(),
            about.ctime_nsec(),
        ])
    }
}

/// The videos that were opened, with their fingerprints: one is computed only when the file is new
/// or has changed.
#[derive(Default)]
pub struct Videos(Mutex<HashMap<PathBuf, (Stamp, String)>>);

/// An open video. What was looked at and what is uploaded is the same file, whatever is put in its
/// place meanwhile.
#[derive(Clone)]
pub struct Video {
    file: Arc<File>,
    stamp: Stamp,
    size: u64,
    fingerprint: String,
}

impl Videos {
    /// Reads the whole file when it is not known yet, so it belongs to a thread that may wait.
    ///
    /// # Errors
    /// When the file cannot be read, or is being written now.
    pub fn open(&self, path: &Path) -> io::Result<Video> {
        let file = File::open(path)?;
        let about = file.metadata()?;
        let stamp = Stamp::of(&about);
        let known = |all: &HashMap<PathBuf, (Stamp, String)>| {
            all.get(path).filter(|(old, _)| *old == stamp).map(|(_, print)| print.clone())
        };
        let known = known(&self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let fingerprint = match known {
            Some(fingerprint) => fingerprint,
            None => fingerprint(&file)?,
        };
        let video = Video { file: Arc::new(file), stamp, size: about.len(), fingerprint };
        if !video.is_untouched() {
            return Err(io::Error::other("the video is being written"));
        }
        let entry = (stamp, video.fingerprint.clone());
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(path.into(), entry);
        Ok(video)
    }
}

/// SHA-256 as letters.
fn fingerprint(file: &File) -> io::Result<String> {
    let mut hash = Context::new(&SHA256);
    let mut part = vec![0; PART];
    let mut at = 0;
    loop {
        let read = file.read_at(&mut part, at)?;
        if read == 0 {
            return Ok(hash.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect());
        }
        hash.update(&part[..read]);
        at += read as u64;
    }
}

impl Video {
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Whether the bytes are still those of the fingerprint. That another file has taken its place
    /// does not matter: this one is still open.
    #[must_use]
    pub fn is_untouched(&self) -> bool {
        self.file.metadata().is_ok_and(|about| Stamp::of(&about).0[..4] == self.stamp.0[..4])
    }

    /// `length` bytes from `from`, never all of them in memory.
    pub(crate) fn part(
        &self,
        from: u64,
        length: u64,
    ) -> impl Stream<Item = io::Result<Vec<u8>>> + Send + 'static {
        let (file, end) = (self.file.clone(), from + length);
        stream::try_unfold(from, move |at| {
            let file = file.clone();
            async move {
                if at >= end {
                    return Ok(None);
                }
                let size = usize::try_from(end - at).unwrap_or(PART).min(PART);
                let read = tokio::task::spawn_blocking(move || {
                    let mut part = vec![0; size];
                    file.read_exact_at(&mut part, at).map(|()| part)
                });
                Ok(Some((read.await.map_err(io::Error::other)??, at + size as u64)))
            }
        })
    }

    /// How long it plays, from the box `mvhd` in `moov` (ISO/IEC 14496-12, 8.2.2).
    ///
    /// # Errors
    /// When it is no MP4.
    pub fn seconds(&self) -> io::Result<f64> {
        let (moov, end) = self.find(*b"moov", 0, self.size)?;
        let (at, _) = self.find(*b"mvhd", moov, end)?;
        let mut head = [0; 32];
        self.file.read_exact_at(&mut head, at)?;
        let number =
            |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        // Version 1 has times of 8 bytes.
        let (scale, length) = if head[0] == 1 {
            (number(20), (u64::from(number(24)) << 32) | u64::from(number(28)))
        } else {
            (number(12), u64::from(number(16)))
        };
        if scale == 0 {
            return Err(io::Error::other("no time scale"));
        }
        #[expect(clippy::cast_precision_loss, reason = "a video is not as long as that")]
        Ok(length as f64 / f64::from(scale))
    }

    /// Where the content of a box begins and ends.
    fn find(&self, name: [u8; 4], mut at: u64, end: u64) -> io::Result<(u64, u64)> {
        while at + 8 <= end {
            let mut head = [0; 8];
            self.file.read_exact_at(&mut head, at)?;
            let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
            let mut content = at + 8;
            if size == 1 {
                let mut long = [0; 8];
                self.file.read_exact_at(&mut long, content)?;
                size = u64::from_be_bytes(long);
                content += 8;
            } else if size == 0 {
                size = end - at;
            }
            let next = at.checked_add(size).filter(|next| *next >= content && *next <= end);
            let next = next.ok_or_else(|| io::Error::other("a box of a wrong size"))?;
            if head[4..] == name {
                return Ok((content, next));
            }
            at = next;
        }
        Err(io::Error::other("no such box"))
    }
}
