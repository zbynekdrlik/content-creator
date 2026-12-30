use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::fs::{FileExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use aws_lc_rs::digest::{Context, SHA256, digest};
use futures_util::{Stream, stream};
use reqwest::header::CONTENT_LENGTH;
use reqwest::{Body, RequestBuilder};

use crate::proof::Before;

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

const CHANGED: &str = "the video was changed while it was uploaded";

/// Stands before the last piece of a video. Without that piece no service has a whole video, so
/// where the upload itself puts the video out, the proof that it is not out lies here, and the last
/// piece takes it away.
#[derive(Clone)]
pub struct Gate(Arc<Mutex<Pass>>);

enum Pass {
    /// The last piece may leave. The proof is there unless an earlier last piece took it.
    Open(Option<Before>),
    Closed,
}

impl Gate {
    pub fn new(before: Option<Before>) -> Self {
        Self(Arc::new(Mutex::new(Pass::Open(before))))
    }

    fn close(&self) -> Option<Option<Before>> {
        let mut pass = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match std::mem::replace(&mut *pass, Pass::Closed) {
            Pass::Open(before) => Some(before),
            Pass::Closed => None,
        }
    }

    fn pass(&self) -> io::Result<()> {
        let is_open = self.close().is_some();
        if is_open { Ok(()) } else { Err(io::Error::other("the upload was given up")) }
    }

    /// Gives the proof back when the last piece is still here. It cannot leave after this, also when
    /// the connection still works on the request.
    pub fn take_back(&self) -> Option<Before> {
        self.close().flatten()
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
    is_made_with_ai: bool,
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
        let video = Video {
            file: Arc::new(file),
            stamp,
            size: about.len(),
            fingerprint,
            is_made_with_ai: false,
        };
        if !video.is_untouched() {
            return Err(io::Error::other("the video is being written"));
        }
        let entry = (stamp, video.fingerprint.clone());
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(path.into(), entry);
        Ok(video)
    }
}

impl Video {
    /// What `clip.json` says about its pictures, for a service that wants to know.
    #[must_use]
    pub fn made_with_ai(self, is_made_with_ai: bool) -> Self {
        Self { is_made_with_ai, ..self }
    }

    pub(crate) const fn is_made_with_ai(&self) -> bool {
        self.is_made_with_ai
    }
}

/// SHA-256 as letters.
pub fn print_of(bytes: &[u8]) -> String {
    digest(&SHA256, bytes).as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The same of a file.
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

    /// Writes the bytes of the fingerprint into a new file.
    ///
    /// # Errors
    /// When they are not those any more, or the disk is full.
    pub(crate) fn copy_to(&self, path: &Path) -> io::Result<()> {
        let copy = File::create_new(path)?;
        let mut part = vec![0; PART];
        let mut at = 0;
        loop {
            let read = self.file.read_at(&mut part, at)?;
            if read == 0 {
                break;
            }
            copy.write_all_at(&part[..read], at)?;
            at += read as u64;
        }
        if fingerprint(&File::open(path)?)? == self.fingerprint {
            Ok(())
        } else {
            Err(io::Error::other(CHANGED))
        }
    }

    /// Puts `length` bytes from `from` into a request, never all of them in memory. The last piece
    /// of the video stays here until the gate lets it out.
    pub(crate) fn put_into(
        &self,
        request: RequestBuilder,
        from: u64,
        length: u64,
        gate: &Gate,
    ) -> RequestBuilder {
        let pieces = self.pieces(from, length, gate.clone());
        request.header(CONTENT_LENGTH, length).body(Body::wrap_stream(pieces))
    }

    fn pieces(
        &self,
        from: u64,
        length: u64,
        gate: Gate,
    ) -> impl Stream<Item = io::Result<Vec<u8>>> + Send + 'static {
        let (video, end) = (self.clone(), from + length);
        stream::try_unfold(from, move |at| {
            let (video, gate) = (video.clone(), gate.clone());
            async move {
                if at >= end {
                    return Ok(None);
                }
                let size = usize::try_from(end - at).unwrap_or(PART).min(PART);
                let next = at + size as u64;
                let read = tokio::task::spawn_blocking(move || {
                    let mut piece = vec![0; size];
                    video.file.read_exact_at(&mut piece, at)?;
                    // After the reading: what was read is then the old one, or it is not sent.
                    if !video.is_untouched() {
                        return Err(io::Error::other(CHANGED));
                    }
                    if next == video.size {
                        // The time of a file can be set back, its bytes cannot.
                        if fingerprint(&video.file)? != video.fingerprint || !video.is_untouched() {
                            return Err(io::Error::other(CHANGED));
                        }
                        gate.pass()?;
                    }
                    Ok(piece)
                });
                Ok(Some((read.await.map_err(io::Error::other)??, next)))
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

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use futures_util::StreamExt as _;

    use super::*;

    const SIZE: usize = 2 * PART + 1000;

    fn rig() -> (tempfile::TempDir, PathBuf, Video) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("clip.mp4");
        std::fs::write(&path, vec![b'a'; SIZE]).unwrap();
        let video = Videos::default().open(&path).unwrap();
        (folder, path, video)
    }

    #[tokio::test]
    async fn nothing_of_a_changed_file_is_sent_on() {
        let (_folder, path, video) = rig();
        let gate = Gate::new(Some(Before::new()));
        let mut pieces = pin!(video.pieces(0, SIZE as u64, gate.clone()));
        assert!(pieces.next().await.unwrap().is_ok());
        std::fs::write(&path, vec![b'b'; SIZE]).unwrap();
        assert!(pieces.next().await.unwrap().is_err());
        assert!(gate.take_back().is_some(), "the last piece is still here");
    }

    #[test]
    fn only_the_bytes_of_the_fingerprint_are_copied() {
        let (folder, path, video) = rig();
        let copy = folder.path().join("copy.mp4");
        video.copy_to(&copy).unwrap();
        assert!(std::fs::read(&copy).unwrap() == vec![b'a'; SIZE]);
        std::fs::write(&path, vec![b'b'; SIZE]).unwrap();
        assert!(video.copy_to(&folder.path().join("other.mp4")).is_err());
    }

    #[tokio::test]
    async fn the_last_piece_is_held_back_also_when_the_time_of_the_file_lies() {
        let (_folder, path, video) = rig();
        let time = std::fs::metadata(&path).unwrap().modified().unwrap();
        let gate = Gate::new(Some(Before::new()));
        let mut pieces = pin!(video.pieces(0, SIZE as u64, gate.clone()));
        std::fs::write(&path, vec![b'b'; SIZE]).unwrap();
        File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        assert!(pieces.next().await.unwrap().is_ok());
        assert!(pieces.next().await.unwrap().is_ok());
        assert!(pieces.next().await.unwrap().is_err());
        assert!(gate.take_back().is_some());
    }

    #[tokio::test]
    async fn the_last_piece_takes_the_proof_and_does_not_leave_without_the_gate() {
        let (_folder, _, video) = rig();
        let gate = Gate::new(Some(Before::new()));
        let all: Vec<_> = video.pieces(0, SIZE as u64, gate.clone()).collect().await;
        assert_eq!(all.iter().map(|piece| piece.as_ref().unwrap().len()).sum::<usize>(), SIZE);
        assert!(gate.take_back().is_none());

        // Given up while the connection still asks for pieces.
        let gate = Gate::new(Some(Before::new()));
        assert!(gate.take_back().is_some());
        let all: Vec<_> = video.pieces(0, SIZE as u64, gate).collect().await;
        assert_eq!(all.iter().filter(|piece| piece.is_ok()).count(), 2);
    }
}
