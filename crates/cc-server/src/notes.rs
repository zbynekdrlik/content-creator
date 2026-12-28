//! `cc-server notes`: how the working session of the project reads what people write at the clips,
//! and answers. Only one server may use the database, so the command asks that one, through a socket
//! in its data folder.

use std::fs::Permissions;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use cc_core::api::{self, AnswerNote, Note};
use reqwest::{Client, RequestBuilder};
use serde::de::DeserializeOwned;
use tokio::net::UnixListener;

const SOCKET: &str = "notes.sock";
/// The server answers a question for a new note sooner than this, also when there is none.
const ANSWER: Duration = Duration::from_secs(60);
/// Between two tries while the server is not there.
const AGAIN: Duration = Duration::from_secs(1);

type Error = Box<dyn std::error::Error>;

/// Call it with the [`crate::Store`] of the same folder open: its lock says that no other server is
/// at this socket.
///
/// # Errors
/// When the folder cannot be written to.
pub fn listen(data: &Path) -> std::io::Result<UnixListener> {
    // Made in a folder that nobody else can enter, so there is no moment in which others could open
    // it. The new one then takes the place of the one that the last server has left.
    let hidden = data.join("notes.new");
    match std::fs::remove_dir_all(&hidden) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::DirBuilder::new().mode(0o700).create(&hidden)?;
    let new = hidden.join("s");
    let listener = UnixListener::bind(&new)?;
    std::fs::set_permissions(&new, Permissions::from_mode(0o600))?;
    std::fs::rename(&new, data.join(SOCKET))?;
    std::fs::remove_dir(&hidden)?;
    Ok(listener)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    List,
    Wait(Option<Duration>),
    Take(i64),
    Answer(i64, PathBuf),
}

impl Command {
    /// Nothing when it is not one that we know.
    #[must_use]
    pub fn read(args: &[String]) -> Option<Self> {
        let args: Vec<&str> = args.iter().map(|arg| &**arg).collect();
        Some(match args[..] {
            ["list"] => Self::List,
            ["wait"] => Self::Wait(None),
            ["wait", "--timeout", seconds] => {
                Self::Wait(Some(Duration::from_secs(seconds.parse().ok()?)))
            }
            ["take", id] => Self::Take(id.parse().ok()?),
            ["answer", id, "--text-file", file] => Self::Answer(id.parse().ok()?, file.into()),
            _ => return None,
        })
    }
}

/// How a command ends when nothing went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    /// There was no new note.
    TimeIsOver,
}

/// The server of one data folder.
struct Server {
    http: Client,
    data: PathBuf,
}

impl Server {
    fn new(data: &Path) -> reqwest::Result<Self> {
        let http = Client::builder().unix_socket(data.join(SOCKET)).timeout(ANSWER).build()?;
        Ok(Self { http, data: data.into() })
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.http.get(format!("http://localhost{path}"))
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.http.post(format!("http://localhost{path}"))
    }

    async fn ask<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T, String> {
        let away = |error: reqwest::Error| {
            format!("the server of {} does not answer: {error:?}", self.data.display())
        };
        let answer = request.send().await.map_err(away)?;
        if answer.status().is_success() {
            return answer.json().await.map_err(away);
        }
        Err(answer.json::<api::Error>().await.map_err(away)?.words())
    }

    /// Goes on when the server ends and another one starts.
    async fn wait(&self) -> Vec<Note> {
        let mut told = String::new();
        loop {
            match self.ask::<Vec<Note>>(self.get("/notes/wait")).await {
                Ok(notes) if notes.is_empty() => {}
                Ok(notes) => return notes,
                Err(error) => {
                    if error != told {
                        eprintln!("{error}\nstill waiting");
                        told = error;
                    }
                    tokio::time::sleep(AGAIN).await;
                }
            }
        }
    }
}

/// JSON with nothing but ASCII in it, so that no character of a note can end the line or reach a
/// terminal as a command.
fn line(note: &Note) -> serde_json::Result<String> {
    let mut line = String::new();
    for char in serde_json::to_string(note)?.chars() {
        if char.is_ascii() && char != '\u{7f}' {
            line.push(char);
        } else {
            for unit in char.encode_utf16(&mut [0; 2]) {
                line.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    Ok(line)
}

/// Every note is one JSON object on a line of `out`.
///
/// # Errors
/// In words, when the server is not there or refuses it. Waiting goes on without the server.
pub async fn run(data: &Path, command: Command, out: &mut impl Write) -> Result<End, Error> {
    let server = Server::new(data)?;
    let notes = match command {
        Command::List => server.ask(server.get("/notes")).await?,
        Command::Wait(None) => server.wait().await,
        Command::Wait(Some(long)) => match tokio::time::timeout(long, server.wait()).await {
            Ok(notes) => notes,
            Err(_) => return Ok(End::TimeIsOver),
        },
        Command::Take(id) => vec![server.ask(server.post(&format!("/notes/{id}/take"))).await?],
        Command::Answer(id, file) => {
            let text = std::fs::read_to_string(&file)
                .map_err(|error| format!("{}: {error}", file.display()))?;
            let request = server.post(&format!("/notes/{id}/answer")).json(&AnswerNote { text });
            vec![server.ask(request).await?]
        }
    };
    for note in &notes {
        writeln!(out, "{}", line(note)?)?;
    }
    out.flush()?;
    Ok(End::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Option<Command> {
        Command::read(&line.split(' ').map(Into::into).collect::<Vec<_>>())
    }

    #[test]
    fn commands_are_read() {
        assert_eq!(read("list"), Some(Command::List));
        assert_eq!(read("wait"), Some(Command::Wait(None)));
        let long = Some(Duration::from_secs(5));
        assert_eq!(read("wait --timeout 5"), Some(Command::Wait(long)));
        assert_eq!(read("take 7"), Some(Command::Take(7)));
        assert_eq!(read("answer 7 --text-file a"), Some(Command::Answer(7, "a".into())));
        for bad in ["", "take", "take x", "wait --timeout", "wait --timeout x", "answer 7 Hotovo"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
