//! A video that a person brings to the page themselves. It comes in parts, because Cloudflare takes
//! no request over 100 MB, and becomes a new folder among the clips. Nothing that was there before
//! is touched.

use std::collections::HashMap;
use std::io::{Error, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cc_core::api::{BeginUpload, Stage, Upload};
use cc_core::{ClipFile, Service, Text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

/// Larger parts are refused.
pub const PART: usize = 16 << 20;
const LARGEST: u64 = 1 << 30;
/// What stays free on the disk, beside three times the video: its parts, and the finished clip.
const FREE: u64 = 10 << 30;
/// Parts that nobody has gone on with for so long go away.
const FORGOTTEN: Duration = Duration::from_hours(24);
/// For one video. The slowest, three minutes from an iPhone in 4K, take a few.
const PATIENCE: Duration = Duration::from_mins(20);
const SECONDS: std::ops::RangeInclusive<f64> = 3.0..=180.5;

const ABOUT: &str = "about.json";
const BYTES: &str = "video";

/// Not taken, in words for the person.
#[derive(Debug, PartialEq, Eq)]
pub enum No {
    Words(&'static str),
    NotFound,
    /// The server has another number of bytes than the page thinks.
    Elsewhere(u64),
    Broken,
}

impl From<Error> for No {
    fn from(error: Error) -> Self {
        tracing::error!(%error, "an upload");
        Self::Broken
    }
}

#[derive(Serialize, Deserialize)]
struct About {
    who: String,
    #[serde(flatten)]
    what: BeginUpload,
}

pub struct Uploads {
    folder: PathBuf,
    clips: PathBuf,
    /// The arguments of ffmpeg that make a video for the services.
    encoder: Vec<String>,
    /// Of those whose bytes are all there. After a restart it is begun anew.
    stages: Mutex<HashMap<String, Stage>>,
    /// One video at a time: this computer has other work too.
    alone: tokio::sync::Mutex<()>,
    writing: Mutex<()>,
}

/// H.264 for every service, on the graphics card.
pub fn usual_encoder() -> Vec<String> {
    let words = "-c:v h264_nvenc -preset p5 -rc vbr -cq 19 -b:v 0 -maxrate 16M -bufsize 32M \
                 -profile:v high -c:a aac -b:a 128k -ar 48000 -ac 2";
    words.split_whitespace().map(Into::into).collect()
}

/// "Môj príbeh!" is "moj-pribeh".
fn slug_of(title: &str) -> String {
    let mut slug = String::new();
    for letter in title.to_lowercase().chars() {
        let plain = match letter {
            'á' | 'ä' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ĺ' | 'ľ' => 'l',
            'ň' => 'n',
            'ó' | 'ô' | 'ö' => 'o',
            'ŕ' | 'ř' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' | 'ü' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            other => other,
        };
        if plain.is_ascii_alphanumeric() {
            slug.push(plain);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(60);
    slug.trim_end_matches('-').to_owned()
}

/// A name that this server has given: it goes into paths.
fn is_id(id: &str) -> bool {
    (8..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What ffprobe says about a video.
#[derive(Debug, PartialEq)]
struct Seen {
    /// The services take it as it is.
    is_fine: bool,
    /// Of an iPhone, with more light than a usual screen has.
    is_hdr: bool,
    has_sound: bool,
}

fn look(told: &Value) -> Result<Seen, &'static str> {
    const NONE: Vec<Value> = Vec::new();
    let streams = told["streams"].as_array().cloned().unwrap_or(NONE);
    let of = |kind: &str| streams.iter().find(|one| one["codec_type"] == kind);
    let video = of("video").ok_or("V súbore nie je žiadne video.")?;
    let seconds = told["format"]["duration"].as_str().and_then(|s| s.parse::<f64>().ok());
    if !seconds.is_some_and(|seconds| SECONDS.contains(&seconds)) {
        return Err("Video musí mať 3 sekundy až 3 minúty.");
    }
    let side = |name: &str| video[name].as_u64().unwrap_or(0);
    let (mut width, mut height) = (side("width"), side("height"));
    let turned = video["side_data_list"].as_array().into_iter().flatten();
    let turned = turned.filter_map(|one| one["rotation"].as_i64()).next().unwrap_or(0);
    if turned % 180 != 0 {
        (width, height) = (height, width);
    }
    if width == 0 || height <= width {
        return Err("Video musí byť na výšku.");
    }
    let rate = video["avg_frame_rate"].as_str().and_then(|rate| {
        let (up, down) = rate.split_once('/')?;
        Some(up.parse::<f64>().ok()? / down.parse::<f64>().ok()?)
    });
    let sound = of("audio");
    let is_hdr =
        ["arib-std-b67", "smpte2084"].iter().any(|light| video["color_transfer"] == *light);
    let is_mp4 = told["format"]["format_name"].as_str().is_some_and(|name| name.contains("mp4"));
    let is_fine = is_mp4
        && video["codec_name"] == "h264"
        && video["pix_fmt"] == "yuv420p"
        && turned == 0
        && width <= 1080
        && height <= 1920
        && rate.is_some_and(|rate| rate <= 60.5)
        && sound.is_none_or(|sound| sound["codec_name"] == "aac");
    Ok(Seen { is_fine, is_hdr, has_sound: sound.is_some() })
}

/// Runs a program with a time and without questions, below everything else on this computer.
async fn run(program: &str, arguments: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = Command::new("nice");
    command.arg(program).args(arguments).stdin(Stdio::null()).kill_on_drop(true);
    let ended = tokio::time::timeout(PATIENCE, command.output()).await;
    let ended = ended.map_err(|_| format!("{program} took too long"))?;
    let ended = ended.map_err(|error| format!("{program}: {error}"))?;
    if ended.status.success() {
        return Ok(ended.stdout);
    }
    let told = String::from_utf8_lossy(&ended.stderr);
    let from = told.len().saturating_sub(600);
    Err(format!("{program}, {}: {}", ended.status, told.get(from..).unwrap_or_default()))
}

impl Uploads {
    /// `folder` is for the parts, `clips` where the finished clip goes.
    ///
    /// # Errors
    /// When the folder cannot be made.
    pub fn new(folder: PathBuf, clips: PathBuf, encoder: Vec<String>) -> std::io::Result<Self> {
        std::fs::create_dir_all(&folder)?;
        let (stages, alone, writing) = <_>::default();
        Ok(Self { folder, clips, encoder, stages, alone, writing })
    }

    fn stages(&self) -> MutexGuard<'_, HashMap<String, Stage>> {
        self.stages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn at(&self, id: &str) -> Result<PathBuf, No> {
        let at = self.folder.join(id);
        if is_id(id) && at.join(ABOUT).is_file() { Ok(at) } else { Err(No::NotFound) }
    }

    /// The parts of those who did not come back.
    fn forget(&self) -> std::io::Result<()> {
        for entry in std::fs::read_dir(&self.folder)? {
            let at = entry?.path();
            let bytes = std::fs::metadata(at.join(BYTES)).and_then(|about| about.modified());
            let age = bytes.map(|at| at.elapsed().unwrap_or_default());
            // Only what this server has made.
            let is_ours = at.file_name().and_then(|name| name.to_str()).is_some_and(is_id);
            if is_ours && age.is_ok_and(|age| age > FORGOTTEN) {
                std::fs::remove_dir_all(at)?;
            }
        }
        Ok(())
    }

    /// # Errors
    /// In words, when it would not come to anything.
    pub fn begin(&self, who: &str, what: BeginUpload) -> Result<Upload, No> {
        if what.title.trim().is_empty() || what.title.chars().count() > 100 {
            return Err(No::Words("Názov musí mať 1 až 100 znakov."));
        }
        if what.text.trim().is_empty() {
            return Err(No::Words("Napíšte popis."));
        }
        if what.size == 0 || what.size > LARGEST {
            return Err(No::Words("Video môže mať najviac 1 GB."));
        }
        self.forget()?;
        let disk = rustix::fs::statvfs(&self.folder).map_err(Error::from)?;
        if disk.f_bavail * disk.f_frsize < what.size * 3 + FREE {
            tracing::error!("too little space for an upload");
            return Err(No::Words("Na serveri je málo miesta. Dajte vedieť správcovi."));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let id = format!("{:x}", now.as_micros());
        let at = self.folder.join(&id);
        // Two in the same moment: the second is refused.
        std::fs::create_dir(&at)?;
        std::fs::File::create_new(at.join(BYTES))?;
        tracing::info!(who, id, size = what.size, "an upload has begun");
        let about = About { who: who.into(), what };
        std::fs::write(at.join(ABOUT), serde_json::to_vec(&about).map_err(Error::from)?)?;
        Ok(Upload { id, there: 0, stage: Stage::Coming })
    }

    /// Puts the next part behind what is there.
    ///
    /// # Errors
    /// When it belongs to another place.
    pub fn put(&self, id: &str, from: u64, part: &[u8]) -> Result<Upload, No> {
        let at = self.at(id)?;
        let _alone = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let about: About = read(&at)?;
        let mut file = std::fs::OpenOptions::new().append(true).open(at.join(BYTES))?;
        let there = file.metadata()?.len();
        let size = about.what.size;
        if from != there || there + part.len() as u64 > size {
            return Err(No::Elsewhere(there));
        }
        file.write_all(part)?;
        let there = there + part.len() as u64;
        if there == size {
            file.sync_all()?;
        }
        Ok(Upload { id: id.into(), there, stage: Stage::Coming })
    }

    /// How far it is. With every byte there it says too whether somebody has to call
    /// [`Self::finish`], which is so once.
    ///
    /// # Errors
    /// When there is no such upload.
    pub fn state(&self, id: &str) -> Result<(Upload, bool), No> {
        let mut stages = self.stages();
        if let Some(stage) = stages.get(id) {
            return Ok((Upload { id: id.into(), there: 0, stage: stage.clone() }, false));
        }
        let at = self.at(id)?;
        let there = std::fs::metadata(at.join(BYTES))?.len();
        let about: About = read(&at)?;
        let is_whole = there == about.what.size;
        let stage = if is_whole { Stage::Working } else { Stage::Coming };
        if is_whole {
            stages.insert(id.into(), Stage::Working);
        }
        Ok((Upload { id: id.into(), there, stage }, is_whole))
    }

    /// Makes the clip and says its slug, if it became one.
    pub async fn finish(&self, id: &str) -> Option<String> {
        let _alone = self.alone.lock().await;
        let made = self.make(id).await;
        let stage = match &made {
            Ok(slug) => Stage::Done(slug.clone()),
            Err(words) => Stage::Failed((*words).into()),
        };
        self.stages().insert(id.into(), stage);
        // It is a clip now, or never will be one.
        if let Err(error) = std::fs::remove_dir_all(self.folder.join(id)) {
            tracing::error!(%error, id, "the parts are still there");
        }
        made.ok()
    }

    async fn make(&self, id: &str) -> Result<String, &'static str> {
        const FAULT: &str = "Video sa nepodarilo spracovať. Skúste ho nahrať znova.";
        let fault = |error: String| {
            tracing::error!(id, error, "an upload did not become a clip");
            FAULT
        };
        let at = self.at(id).map_err(|_| FAULT)?;
        let about: About = read(&at).map_err(|_| FAULT)?;
        let from = at.join(BYTES);
        let from = from.to_str().ok_or(FAULT)?;
        // Only the file itself: a list of addresses is a video to ffmpeg too.
        let local = ["-v", "error", "-protocol_whitelist", "file"];
        let probe = ["-show_streams", "-show_format", "-of", "json", from];
        let told = run("ffprobe", &[&local[..], &probe].concat()).await.map_err(|error| {
            tracing::warn!(id, error, "not a video");
            "Tento súbor nie je video, ktoré vieme prečítať."
        })?;
        let seen = look(&serde_json::from_slice(&told).map_err(|e| fault(e.to_string()))?)?;

        // A name that no clip can have, so the page does not see it before it is whole.
        let new = self.clips.join(format!(".new-{id}"));
        std::fs::create_dir(&new).map_err(|e| fault(e.to_string()))?;
        let made = self.fill(&new, from, &local, &seen, about).await;
        let made = made.and_then(|title| {
            let slug = format!("{}-{id}", slug_of(&title)).trim_start_matches('-').to_owned();
            // An empty or missing folder alone is replaced by a rename, and this name is new.
            std::fs::rename(&new, self.clips.join(&slug)).map_err(|e| e.to_string())?;
            Ok(slug)
        });
        made.map_err(|error| {
            let _ = std::fs::remove_dir_all(&new);
            fault(error)
        })
    }

    /// Writes the two files of the clip and says its title.
    async fn fill(
        &self,
        new: &Path,
        from: &str,
        local: &[&str],
        seen: &Seen,
        About { who, what }: About,
    ) -> Result<String, String> {
        let video = new.join("clip.mp4");
        let video = video.to_str().ok_or("a strange path")?;
        let mut arguments = [local, &["-i", from, "-map", "0:v:0", "-map", "0:a:0?"]].concat();
        // Neither where it was filmed nor on what phone.
        arguments.extend(["-map_metadata", "-1", "-movflags", "+faststart"]);
        let light = if seen.is_hdr {
            ",zscale=t=linear:npl=100,format=gbrpf32le,tonemap=hable:desat=0,zscale=p=bt709:t=bt709:m=bt709:r=tv"
        } else {
            ""
        };
        let picture = format!(
            "scale=w='min(1080,iw)':h='min(1920,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2{light},format=yuv420p"
        );
        if seen.is_fine {
            arguments.extend(["-c", "copy"]);
        } else {
            arguments.extend(["-vf", &picture, "-fpsmax", "60"]);
            arguments.extend(self.encoder.iter().map(String::as_str));
        }
        arguments.extend(["-f", "mp4", video]);
        run("ffmpeg", &arguments).await?;

        let text = |service: Service| {
            let title = if service.has_title() { what.title.trim().into() } else { String::new() };
            (service, Text { title, text: what.text.trim().into() })
        };
        let file = ClipFile {
            title: what.title.trim().into(),
            made_with_ai: what.made_with_ai,
            uploaded: true,
            texts: Service::ALL.into_iter().map(text).collect(),
        };
        let written = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        std::fs::write(new.join("clip.json"), written).map_err(|e| e.to_string())?;
        tracing::info!(who, is_fine = seen.is_fine, has_sound = seen.has_sound, "a clip was made");
        Ok(file.title)
    }
}

fn read(at: &Path) -> Result<About, No> {
    let about = std::fs::read(at.join(ABOUT))?;
    Ok(serde_json::from_slice(&about).map_err(Error::from)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_title_becomes_the_name_of_a_folder() {
        assert_eq!(slug_of("Môj príbeh: Ťažký deň!"), "moj-pribeh-tazky-den");
        assert_eq!(slug_of(" 🐉 "), "");
        assert!(slug_of(&"dlhý názov ".repeat(20)).len() <= 60);
        for slug in ["../../x", "Ž/ž", "a\0b"].map(slug_of) {
            assert!(cc_core::is_slug(&slug), "{slug}");
        }
    }

    #[test]
    fn an_id_cannot_leave_the_folder() {
        assert!(is_id("63f0a1b2c3d4e"));
        for bad in ["", "..", "../../../x", "63f0a1b2/3d4e", "63f0"] {
            assert!(!is_id(bad), "{bad}");
        }
    }

    fn told(change: impl FnOnce(&mut Value)) -> Value {
        let mut told = json!({
            "format": { "format_name": "mov,mp4,m4a", "duration": "62.1" },
            "streams": [
                { "codec_type": "audio", "codec_name": "aac" },
                { "codec_type": "video", "codec_name": "h264", "pix_fmt": "yuv420p",
                  "width": 1080, "height": 1920, "avg_frame_rate": "30/1" },
            ],
        });
        change(&mut told);
        told
    }

    #[test]
    fn what_the_services_take_is_left_as_it_is() {
        let fine = Seen { is_fine: true, is_hdr: false, has_sound: true };
        assert_eq!(look(&told(|_| {})), Ok(fine));
        let changes: [fn(&mut Value); 6] = [
            |told| told["streams"][1]["codec_name"] = json!("hevc"),
            |told| told["streams"][1]["height"] = json!(3840),
            |told| told["streams"][1]["avg_frame_rate"] = json!("120/1"),
            |told| told["streams"][0]["codec_name"] = json!("opus"),
            |told| told["streams"][1]["pix_fmt"] = json!("yuv420p10le"),
            |told| told["format"]["format_name"] = json!("matroska,webm"),
        ];
        for change in changes {
            assert!(!look(&told(change)).unwrap().is_fine);
        }
    }

    #[test]
    fn a_phone_writes_a_high_video_as_a_turned_wide_one() {
        let turned = |by: i64| {
            told(|told| {
                told["streams"][1]["width"] = json!(1920);
                told["streams"][1]["height"] = json!(1080);
                told["streams"][1]["side_data_list"] = json!([{ "rotation": by }]);
                told["streams"][1]["color_transfer"] = json!("arib-std-b67");
            })
        };
        let seen = look(&turned(-90)).unwrap();
        assert!(!seen.is_fine && seen.is_hdr);
        assert_eq!(look(&turned(0)), Err("Video musí byť na výšku."));
    }

    #[test]
    fn what_no_service_takes_is_refused() {
        for seconds in ["2.9", "181", "x"] {
            assert!(look(&told(|told| told["format"]["duration"] = json!(seconds))).is_err());
        }
        assert!(look(&told(|told| told["streams"] = json!([]))).is_err());
    }
}
