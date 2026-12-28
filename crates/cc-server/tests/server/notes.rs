//! The notes, through the page's addresses and through `cc-server notes`: the built program, which
//! talks to a server that is a program of its own too.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use cc_core::api::{Clip, Note};
use cc_core::{NoteState, Service};
use futures_util::StreamExt as _;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::process::{Child, Command};

use crate::rig::{CLIP, FINGERPRINT, Rig, put_clip};

fn note(key: &str, text: &str) -> Value {
    json!({ "key": key, "text": text, "seconds": 23, "fingerprint": FINGERPRINT })
}

fn program(data: &Path) -> Command {
    let mut program = Command::new(env!("CARGO_BIN_EXE_cc-server"));
    program.env("CC_DATA", data).kill_on_drop(true);
    program
}

/// `cc-server notes` with these words.
async fn notes(data: &Path, args: &[&str]) -> Output {
    let ended = program(data).arg("notes").args(args).output();
    tokio::time::timeout(Duration::from_secs(20), ended).await.expect("it does not end").unwrap()
}

/// The notes that a command has printed, one on a line.
fn lines(output: &Output) -> Vec<Note> {
    assert!(output.status.success(), "{output:?}");
    let told = String::from_utf8(output.stdout.clone()).unwrap();
    told.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// The server as a program, which can be ended and started again on the same data.
struct Server {
    folder: TempDir,
    base: String,
    child: Child,
}

fn start(folder: &Path, port: u16) -> Child {
    program(&folder.join("data"))
        .env("CC_PORT", port.to_string())
        .env("CC_LOCAL_DEV", "Manažérka")
        .env("CC_CLIPS", folder.join("clips"))
        .env("CC_PAGE", folder)
        // Nobody is there.
        .env("CC_SERVICES_AT", "http://127.0.0.1:9")
        .env_remove("CC_ACCOUNTS")
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

impl Server {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        put_clip(folder.path(), CLIP);
        // Free at this moment, and nobody else asks for this one.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let child = start(folder.path(), port);
        let server = Self { folder, base: format!("http://127.0.0.1:{port}"), child };
        server.is_up().await;
        server
    }

    async fn is_up(&self) {
        let at = format!("{}/api/status", self.base);
        for _ in 0..200 {
            if Client::new().get(&at).send().await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the server does not start");
    }

    async fn restart(&mut self) {
        self.child.kill().await.unwrap();
        let port = self.base.rsplit(':').next().unwrap().parse().unwrap();
        self.child = start(self.folder.path(), port);
        self.is_up().await;
    }

    fn data(&self) -> std::path::PathBuf {
        self.folder.path().join("data")
    }

    async fn send(&self, key: &str, text: &str) {
        let at = format!("{}/api/clips/{CLIP}/notes", self.base);
        let answer = Client::new().post(at).json(&note(key, text)).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn a_note_is_sent_once_and_shown_at_its_clip() {
    let rig = Rig::new().await;
    let at = format!("/api/clips/{CLIP}/notes");
    let mut told = Value::Null;
    for _ in 0..2 {
        let (status, answer) =
            rig.ask(Method::POST, &at, &note("key-0001", "Menšie titulky")).await;
        assert_eq!(status, StatusCode::OK);
        told = answer;
    }
    let clip: Clip = serde_json::from_value(told).unwrap();
    assert_eq!(clip.notes.len(), 1);
    let one = &clip.notes[0];
    assert_eq!((&*one.text, &*one.who, one.seconds), ("Menšie titulky", "Manažérka", Some(23)));
    assert_eq!((one.state, one.fingerprint.as_deref()), (NoteState::Sent, Some(FINGERPRINT)));
    let (_, all) = rig.ask(Method::GET, "/api/clips", &json!(null)).await;
    assert_eq!(all["clips"][0]["notes"][0]["text"], "Menšie titulky");
    // It has nothing to do with what is published.
    assert!(rig.app.audit(CLIP, Service::Youtube).unwrap().is_empty());
}

#[tokio::test]
async fn a_note_without_words_or_without_a_clip_is_refused() {
    let rig = Rig::new().await;
    let at = format!("/api/clips/{CLIP}/notes");
    for text in [" \n".to_owned(), "a".repeat(5001)] {
        let (status, told) = rig.ask(Method::POST, &at, &note("key-0001", &text)).await;
        assert_eq!((status, &told["why"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("text")));
    }
    let gone = rig.ask(Method::POST, "/api/clips/nie-je/notes", &note("key-0001", "a")).await;
    assert_eq!(gone.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_note_that_no_page_of_ours_sends_is_refused() {
    let rig = Rig::new().await;
    let at = format!("/api/clips/{CLIP}/notes");
    for (what, bad) in [
        ("fingerprint", json!("f".repeat(1_500_000))),
        ("fingerprint", json!("not hexadecimal")),
        ("seconds", json!(u32::MAX)),
        ("key", json!("short")),
        ("key", json!("k".repeat(65))),
    ] {
        let mut sent = note("key-0001", "a");
        sent[what] = bad;
        let (status, _) = rig.ask(Method::POST, &at, &sent).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{what}");
    }
}

#[tokio::test]
async fn an_open_note_stays_on_the_page_without_the_folder_of_its_clip() {
    let server = Server::new().await;
    server.send("key-0001", "Menšie titulky").await;
    std::fs::rename(server.folder.path().join("clips").join(CLIP), server.folder.path().join("x"))
        .unwrap();
    let ask = async |path: String| {
        let answer = Client::new().get(format!("{}{path}", server.base)).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        answer.json::<Value>().await.unwrap()
    };
    lines(&notes(&server.data(), &["take", "1"]).await);
    let all = ask("/api/clips".into()).await;
    assert_eq!(all["clips"][0]["is_gone"], true);
    assert_eq!(all["clips"][0]["notes"][0]["state"], "taken");
    let one = ask(format!("/api/clips/{CLIP}")).await;
    assert_eq!(one["notes"][0]["text"], "Menšie titulky");
}

#[tokio::test]
async fn a_note_is_one_line_of_plain_letters() {
    let server = Server::new().await;
    let text = "a\u{2028}b\u{85}c\u{9b}d\u{202e}e\u{7f}f\ng 🚗 ž";
    server.send("key-0001", text).await;
    let told = notes(&server.data(), &["list"]).await;
    assert!(told.stdout.iter().all(|byte| (b' '..0x7f).contains(byte) || *byte == b'\n'));
    assert_eq!(told.stdout.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(lines(&told)[0].text, text);
}

#[tokio::test]
async fn the_page_runs_also_where_no_socket_can_be() {
    let folder = tempfile::tempdir().unwrap();
    let deep = folder.path().join("d".repeat(120));
    std::fs::create_dir(&deep).unwrap();
    put_clip(&deep, CLIP);
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _child = start(&deep, port);
    let at = format!("http://127.0.0.1:{port}/api/status");
    for _ in 0..100 {
        if Client::new().get(&at).send().await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the server does not start");
}

#[tokio::test]
async fn what_the_command_may_do_the_page_may_not() {
    let rig = Rig::new().await;
    rig.ask(Method::POST, &format!("/api/clips/{CLIP}/notes"), &note("key-0001", "a")).await;
    for (how, path) in [
        (Method::GET, "/notes"),
        (Method::POST, "/notes/1/take"),
        (Method::POST, "/notes/1/answer"),
        (Method::POST, "/api/notes/1/take"),
    ] {
        let (status, _) = rig.ask(how, path, &json!({ "text": "a" })).await;
        assert!(status.is_client_error(), "{path} {status}");
    }
}

#[tokio::test]
async fn the_command_lists_takes_and_answers() {
    let server = Server::new().await;
    let data = server.data();
    let mode = std::fs::metadata(data.join("notes.sock")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(lines(&notes(&data, &["list"]).await), []);

    // Two lines of a person are still one line, and nothing in them is run.
    let text = "Prvý riadok\n$(id) `id` \"úvodzovky\"";
    server.send("key-0001", text).await;
    server.send("key-0002", "b").await;
    let open = lines(&notes(&data, &["list"]).await);
    assert_eq!(open.iter().map(|n| (n.id, &*n.text)).collect::<Vec<_>>(), [(1, text), (2, "b")]);

    // The page hears of every step.
    let changes = format!("{}/api/changes", server.base.replace("http", "ws"));
    let (mut socket, _) = tokio_tungstenite::connect_async(changes).await.unwrap();
    assert_eq!(lines(&notes(&data, &["take", "1"]).await)[0].state, NoteState::Taken);
    assert_eq!(socket.next().await.unwrap().unwrap().into_text().unwrap(), CLIP);
    let again = notes(&data, &["take", "1"]).await;
    assert_eq!((again.status.code(), again.stdout.len()), (Some(1), 0));
    assert!(String::from_utf8_lossy(&again.stderr).contains("už pracuje"));

    let file = server.folder.path().join("answer.txt");
    let answer = ["answer", "1", "--text-file", file.to_str().unwrap()];
    assert_eq!(notes(&data, &answer).await.status.code(), Some(1), "there is no such file");
    std::fs::write(&file, " \n").unwrap();
    assert_eq!(notes(&data, &answer).await.status.code(), Some(1), "it is empty");
    std::fs::write(&file, "Zmenšené o tretinu.\n").unwrap();
    let done = lines(&notes(&data, &answer).await).remove(0);
    assert_eq!(
        (done.state, done.answer.as_deref()),
        (NoteState::Done, Some("Zmenšené o tretinu."))
    );
    assert_eq!(socket.next().await.unwrap().unwrap().into_text().unwrap(), CLIP);
    assert_eq!(notes(&data, &answer).await.status.code(), Some(1), "it is answered");
    assert_eq!(notes(&data, &["take", "9"]).await.status.code(), Some(1));
    assert_eq!(notes(&data, &["publish"]).await.status.code(), Some(1));

    let open = lines(&notes(&data, &["list"]).await);
    assert_eq!(open.iter().map(|n| n.id).collect::<Vec<_>>(), [2]);
}

#[tokio::test]
async fn waiting_ends_with_a_new_note_also_over_a_restart() {
    let mut server = Server::new().await;
    let data = server.data();
    let begun = Instant::now();
    let over = notes(&data, &["wait", "--timeout", "1"]).await;
    assert_eq!((over.status.code(), over.stdout.len()), (Some(3), 0));
    assert!(begun.elapsed() >= Duration::from_secs(1));

    server.send("key-0001", "a").await;
    let told = lines(&notes(&data, &["wait", "--timeout", "10"]).await);
    assert_eq!(told.len(), 1, "it was there already");
    // One that somebody works on is not new, and is told with the next one.
    notes(&data, &["take", "1"]).await;
    let waiting = program(&data)
        .args(["notes", "wait"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.restart().await;
    server.send("key-0002", "b").await;
    let ended = tokio::time::timeout(Duration::from_secs(20), waiting.wait_with_output());
    let told = lines(&ended.await.expect("it still waits").unwrap());
    let told: Vec<_> = told.iter().map(|note| (note.id, note.state)).collect();
    assert_eq!(told, [(1, NoteState::Taken), (2, NoteState::Sent)]);
}

#[tokio::test]
async fn without_a_server_waiting_goes_on_and_the_rest_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let list = notes(folder.path(), &["list"]).await;
    assert_eq!(list.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&list.stderr).contains("does not answer"));
    let wait = notes(folder.path(), &["wait", "--timeout", "1"]).await;
    assert_eq!(wait.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&wait.stderr).contains("still waiting"));
}
