//! Connecting YouTube: from the page, and by the command `connect-youtube`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use cc_core::api::Purpose;
use cc_publish::{GoogleLogin, Settings};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// So long somebody has to say yes.
const PATIENCE: Duration = Duration::from_mins(15);

/// What Google adds to the address when it sends the person back.
#[derive(Default, Deserialize)]
pub struct Back {
    #[serde(default)]
    pub state: String,
    code: Option<String>,
    error: Option<String>,
}

impl Back {
    /// The code, or the word with which Google says no. Whoever knows the state could write
    /// anything there.
    pub fn code(self) -> Result<String, String> {
        match (self.code, self.error) {
            (Some(code), None) => Ok(code),
            (_, error) => Err(error.unwrap_or_default().chars().take(40).collect()),
        }
    }
}

/// A try that was begun on the page.
pub struct Try {
    pub login: GoogleLogin,
    /// Where the person was.
    pub clip: Option<String>,
    begun: Instant,
}

/// The last try of each person, one for each login: whoever connects the numbers does not spoil a
/// try to connect the publishing.
#[derive(Default)]
pub struct Tries(Mutex<HashMap<(String, Purpose), Try>>);

impl Tries {
    pub fn begin(&self, who: &str, login: GoogleLogin, clip: Option<String>) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, one| one.begun.elapsed() < PATIENCE);
        all.insert((who.into(), login.purpose()), Try { login, clip, begun: Instant::now() });
    }

    /// The try of this person that `state` belongs to, once and not too late. An answer that is
    /// not its own leaves it as it is.
    pub fn take(&self, who: &str, state: &str) -> Option<Try> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let is_it =
            |((of, _), one): &(&(String, Purpose), &Try)| of == who && one.login.is_ours(state);
        let key = all.iter().find(is_it)?.0.clone();
        all.remove(&key).filter(|one| one.begun.elapsed() < PATIENCE)
    }
}

/// The one try of the command, and who waits for its end.
type Waiting = (Arc<GoogleLogin>, mpsc::Sender<Result<(), String>>);

fn page(status: StatusCode, words: &str) -> Response {
    let page = format!(
        "<!doctype html><html lang=\"sk\"><meta charset=\"utf-8\"><title>YouTube</title><p>{words}</p>"
    );
    // The address of this page has the code in it.
    (status, [(header::REFERRER_POLICY, "no-referrer")], Html(page)).into_response()
}

async fn back(State((login, tell)): State<Waiting>, Query(back): Query<Back>) -> Response {
    // Not an answer to our question: a browser asks for an icon, and anybody can call this address.
    if !login.is_ours(&back.state) {
        return page(
            StatusCode::BAD_REQUEST,
            "Táto adresa nepatrí k práve prebiehajúcemu pripojeniu.",
        );
    }
    let state = back.state.clone();
    let result = match back.code() {
        Ok(code) => login.finish(&state, &code).await,
        Err(error) => Err(format!("Google said no: {error}")),
    };
    let answer = match &result {
        Ok(()) => page(StatusCode::OK, "Účet YouTube je pripojený. Túto stránku môžete zavrieť."),
        Err(_) => page(
            StatusCode::BAD_REQUEST,
            "Účet YouTube sa nepodarilo pripojiť. Dôvod je napísaný v okne, kde ste pripojenie spustili.",
        ),
    };
    // Only the first answer counts, and that one is taken.
    let _ = tell.try_send(result);
    answer
}

/// Connects YouTube: says the address of Google's page and waits until a person has said yes there.
/// `redirect` is a public address that leads to `listener`; without it the browser has to run on
/// this computer.
///
/// # Errors
/// In words without any secret. Nothing is written then.
pub async fn connect_youtube(
    accounts: &Path,
    settings: Settings,
    listener: TcpListener,
    redirect: Option<String>,
    say: impl Fn(&str),
) -> Result<(), String> {
    let redirect = match redirect {
        Some(redirect) if !redirect.starts_with("https://") => {
            return Err("the public address has to begin with https://".into());
        }
        Some(redirect) => redirect,
        None => {
            let address = listener.local_addr().map_err(|error| error.to_string())?;
            format!("http://{address}/")
        }
    };
    let login = Arc::new(GoogleLogin::new(accounts, redirect, settings)?);
    say(&login.address()?);
    let (tell, mut told) = mpsc::channel(1);
    let router = Router::new().fallback(back).with_state((login, tell));
    let (end, ended) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, router).with_graceful_shutdown(async {
        let _ = ended.await;
    });
    let server = tokio::spawn(server.into_future());
    let result = tokio::time::timeout(PATIENCE, told.recv()).await;
    // The page with the result still goes out.
    let _ = end.send(());
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
    match result {
        Ok(Some(result)) => result,
        _ => Err("nobody has said yes in time".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A try, and the state that Google sends back.
    fn login() -> (GoogleLogin, String) {
        let folder = tempfile::tempdir().unwrap();
        cc_fake::give_client(folder.path()).unwrap();
        let settings = Settings::all_at("http://127.0.0.1:9");
        let login = GoogleLogin::new(folder.path(), "http://127.0.0.1:9/".into(), settings);
        let login = login.unwrap();
        let address = reqwest::Url::parse(&login.address().unwrap()).unwrap();
        let state = address.query_pairs().find(|(name, _)| name == "state").unwrap().1.into();
        (login, state)
    }

    #[test]
    fn a_try_is_of_one_person_and_is_used_once() {
        let tries = Tries::default();
        let (login, state) = login();
        tries.begin("Jana", login, Some("klip".into()));
        assert!(tries.take("Peter", &state).is_none(), "somebody else");
        assert!(tries.take("Jana", "").is_none() && tries.take("Jana", "x").is_none());
        // None of that has spoiled it.
        assert_eq!(tries.take("Jana", &state).unwrap().clip.as_deref(), Some("klip"));
        assert!(tries.take("Jana", &state).is_none(), "used");
    }

    #[test]
    fn a_try_ends_after_fifteen_minutes_and_with_the_next_one() {
        let tries = Tries::default();
        for (minutes, is_there) in [(14, true), (15, false)] {
            let (login, state) = login();
            tries.begin("Jana", login, None);
            let begun = Instant::now().checked_sub(Duration::from_mins(minutes)).unwrap();
            tries.0.lock().unwrap().get_mut(&("Jana".into(), Purpose::Publish)).unwrap().begun =
                begun;
            assert_eq!(tries.take("Jana", &state).is_some(), is_there, "{minutes}");
        }
        let ((first, old), (second, new)) = (login(), login());
        tries.begin("Jana", first, None);
        tries.begin("Jana", second, None);
        assert!(tries.take("Jana", &old).is_none());
        assert!(tries.take("Jana", &new).is_some());
    }
}
