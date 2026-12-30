//! Videos that people bring to the page.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cc_core::api::{self, Stage, Upload};
use cc_core::{Refusal, Service, State};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::rig::{CLIP, Rig};

/// A test picture with a tone, made by ffmpeg.
fn video(folder: &Path, size: &str, seconds: u32, more: &[&str]) -> Vec<u8> {
    let to = folder.join("mine.mp4");
    let picture = format!("testsrc2=size={size}:rate=30:duration={seconds}");
    let tone = format!("sine=duration={seconds}");
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-y", "-f", "lavfi", "-i", &picture]);
    command.args(["-f", "lavfi", "-i", &tone]).args(more).arg(&to);
    assert!(command.status().unwrap().success());
    std::fs::read(to).unwrap()
}

const H264: [&str; 8] =
    ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"];

async fn begin(rig: &Rig, size: usize) -> (StatusCode, Value) {
    let what = json!({ "title": "Môj príbeh", "text": "Jeden popis #viera", "made_with_ai": true,
        "size": size });
    rig.ask(Method::POST, "/api/uploads", &what).await
}

async fn put(rig: &Rig, id: &str, at: usize, part: &[u8]) -> (StatusCode, Value) {
    let to = format!("{}/api/uploads/{id}?at={at}", rig.base);
    let answer = rig.http.put(to).body(part.to_vec()).send().await.unwrap();
    (answer.status(), answer.json().await.unwrap_or_default())
}

async fn far(rig: &Rig, id: &str) -> Upload {
    let (_, told) = rig.ask(Method::GET, &format!("/api/uploads/{id}"), &json!(null)).await;
    serde_json::from_value(told).unwrap()
}

async fn ended(rig: &Rig, id: &str) -> Stage {
    for _ in 0..600 {
        match far(rig, id).await.stage {
            Stage::Coming | Stage::Working => tokio::time::sleep(Duration::from_millis(50)).await,
            stage => return stage,
        }
    }
    panic!("not in half a minute");
}

/// Brings the whole file at once.
async fn bring(rig: &Rig, bytes: &[u8]) -> Stage {
    let (status, told) = begin(rig, bytes.len()).await;
    assert_eq!(status, StatusCode::OK, "{told}");
    let id = told["id"].as_str().unwrap();
    assert_eq!(put(rig, id, 0, bytes).await.0, StatusCode::OK);
    ended(rig, id).await
}

async fn clip(rig: &Rig, slug: &str) -> api::Clip {
    let (_, told) = rig.ask(Method::GET, &format!("/api/clips/{slug}"), &json!(null)).await;
    serde_json::from_value(told).unwrap()
}

fn left(rig: &Rig) -> usize {
    std::fs::read_dir(rig.folder.path().join("data/uploads")).unwrap().count()
}

#[tokio::test]
async fn a_video_comes_in_parts_and_becomes_a_clip() {
    let rig = Rig::new().await;
    let bytes = video(rig.folder.path(), "360x640", 4, &H264);
    let id = begin(&rig, bytes.len()).await.1["id"].as_str().unwrap().to_owned();
    let half = bytes.len() / 2;
    assert_eq!(put(&rig, &id, 0, &bytes[..half]).await.0, StatusCode::OK);
    // The answer was lost, so the page sends it again, and asks.
    assert_eq!(put(&rig, &id, 0, &bytes[..half]).await.0, StatusCode::CONFLICT);
    assert_eq!(far(&rig, &id).await.there, half as u64);
    // More than was said is not taken.
    let long = [&bytes[half..], b"x"].concat();
    assert_eq!(put(&rig, &id, half, &long).await.0, StatusCode::CONFLICT);
    assert_eq!(put(&rig, &id, half, &bytes[half..]).await.0, StatusCode::OK);
    let Stage::Done(slug) = ended(&rig, &id).await else { panic!("no clip") };
    assert!(slug.starts_with("moj-pribeh-"), "{slug}");
    assert_eq!(left(&rig), 0);

    let clip = clip(&rig, &slug).await;
    assert_eq!((&*clip.title, clip.can_discard), ("Môj príbeh", true));
    assert!(clip.fingerprint.is_some());
    assert_eq!(clip.posts.len(), Service::ALL.len());
    for post in clip.posts {
        let title = if post.service.has_title() { "Môj príbeh" } else { "" };
        assert_eq!((&*post.text.title, &*post.text.text), (title, "Jeden popis #viera"));
        assert_eq!(post.state, State::Draft);
    }
    // Nothing goes out by itself.
    assert_eq!(rig.fake.calls(), Vec::<String>::new());
}

fn codecs(file: &Path) -> String {
    let show = ["-v", "error", "-show_entries", "stream=codec_name,width,height", "-of", "csv=p=0"];
    let told = Command::new("ffprobe").args(show).arg(file).output().unwrap();
    String::from_utf8(told.stdout).unwrap().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test]
async fn another_kind_of_video_is_converted() {
    let rig = Rig::new().await;
    let more = ["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-c:a", "libopus"];
    let bytes = video(rig.folder.path(), "1440x2560", 3, &more);
    let Stage::Done(slug) = bring(&rig, &bytes).await else { panic!("no clip") };
    let file = rig.folder.path().join("clips").join(slug).join("clip.mp4");
    assert_eq!(codecs(&file), "h264,1080,1920 aac");
}

#[tokio::test]
async fn what_is_no_vertical_video_is_refused_in_words() {
    let rig = Rig::new().await;
    let wide = video(rig.folder.path(), "640x360", 4, &H264);
    // A list of addresses, which ffmpeg would go and fetch.
    let list = b"#EXTM3U\n#EXTINF:10,\nhttp://127.0.0.1:1/x.ts\n#EXT-X-ENDLIST\n".to_vec();
    for (bytes, words) in [(wide, "na výšku"), (b"text".to_vec(), "nie je video"), (list, "nie je")]
    {
        let Stage::Failed(told) = bring(&rig, &bytes).await else { panic!("a clip of nothing") };
        assert!(told.contains(words), "{told}");
    }
    assert_eq!(left(&rig), 0);
    let clips = std::fs::read_dir(rig.folder.path().join("clips")).unwrap().count();
    assert_eq!(clips, 1, "only the one that was there");
}

#[tokio::test]
async fn a_wrong_beginning_is_told_before_the_bytes() {
    let rig = Rig::new().await;
    for size in [0, (1 << 30) + 1] {
        assert_eq!(begin(&rig, size).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for id in ["63f0a1b2c3d4e", "..%2F..%2Fclips"] {
        assert_eq!(put(&rig, id, 0, b"x").await.0, StatusCode::NOT_FOUND, "{id}");
    }
}

#[tokio::test]
async fn only_what_a_person_brought_and_did_not_publish_is_thrown_away() {
    let rig = Rig::new().await;
    let discard = async |slug: &str| {
        rig.ask(Method::POST, &format!("/api/clips/{slug}/discard"), &json!(null)).await
    };
    let no: api::Error = serde_json::from_value(discard(CLIP).await.1).unwrap();
    assert_eq!(no, api::Error::State(Refusal::InUse));
    assert!(rig.folder.path().join("clips").join(CLIP).join("clip.mp4").is_file());

    let bytes = video(rig.folder.path(), "360x640", 4, &H264);
    let mut slugs = Vec::new();
    for _ in 0..2 {
        let Stage::Done(slug) = bring(&rig, &bytes).await else { panic!("no clip") };
        slugs.push(slug);
    }
    let told = clip(&rig, &slugs[0]).await;
    let press =
        json!({ "seen": told.posts[0].text, "fingerprint": told.fingerprint, "seen_note": 0 });
    let service = told.posts[0].service;
    let at = format!("/api/clips/{}/{}/publish", slugs[0], service.key());
    assert_eq!(rig.ask(Method::POST, &at, &press).await.0, StatusCode::OK);
    assert_eq!(discard(&slugs[0]).await.0, StatusCode::CONFLICT);

    assert_eq!(discard(&slugs[1]).await.0, StatusCode::OK);
    assert_eq!(discard(&slugs[1]).await.0, StatusCode::NOT_FOUND);
    let all = std::fs::read_dir(rig.folder.path().join("clips")).unwrap().count();
    assert_eq!(all, 2);
}
