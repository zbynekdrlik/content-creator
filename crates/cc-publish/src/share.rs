//! A public address for a video, for a service that fetches it itself.

use std::process::Stdio;
use std::time::Duration;

use tempfile::TempDir;
use tokio::process::Command;

use crate::proof::{Trouble, Why};
use crate::{Tools, Video};

/// It copies the file and looks whether the address answers.
const PATIENCE: Duration = Duration::from_mins(3);

pub struct Shared {
    pub address: String,
    /// The copy goes away with this. `airuleset.py share` has made one of its own by then, and
    /// `cc-fake` reads this one.
    _copy: TempDir,
}

/// Runs the command of `CC_SHARE` with a copy of exactly the bytes that the person has seen, and
/// takes the address that it prints.
pub async fn share(tools: Tools<'_>, video: &Video) -> Result<Shared, Trouble> {
    let wrong = |told: String| Trouble::new(Why::Link, told);
    let Some((program, arguments)) = tools.settings.share.split_first() else {
        return Err(wrong("CC_SHARE is not set".into()));
    };
    let copy = video.clone();
    let copied = tokio::task::spawn_blocking(move || {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("clip.mp4");
        copy.copy_to(&path)?;
        Ok::<_, std::io::Error>((folder, path))
    });
    let copied = copied.await.map_err(std::io::Error::other).and_then(|copied| copied);
    let (folder, path) = copied.map_err(|e| Trouble::new(Why::File, e.to_string()))?;

    let mut command = Command::new(program);
    command.args(arguments).arg(&path).stdin(Stdio::null()).kill_on_drop(true);
    let ended = tokio::time::timeout(PATIENCE, command.output()).await;
    let ended = ended.map_err(|_| wrong("CC_SHARE took too long".into()))?;
    let ended = ended.map_err(|e| wrong(format!("CC_SHARE: {e}")))?;
    let told = String::from_utf8_lossy(&ended.stdout);
    let address = told.lines().map(str::trim).rfind(|line| line.starts_with("https://"));
    match address {
        Some(address) if ended.status.success() => {
            // Whoever has it can watch the video, also when it does not go out in the end.
            tools.secrets.add(address);
            Ok(Shared { address: address.into(), _copy: folder })
        }
        _ => {
            let error = String::from_utf8_lossy(&ended.stderr);
            Err(wrong(format!("CC_SHARE, {}: {}", ended.status, error.trim())))
        }
    }
}
