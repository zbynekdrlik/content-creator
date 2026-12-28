use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use cc_publish::{GoogleLogin, Settings};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// So long somebody has to say yes.
const PATIENCE: Duration = Duration::from_mins(15);

/// What Google adds to the address when it sends the person back.
#[derive(Deserialize)]
struct Back {
    #[serde(default)]
    state: String,
    code: Option<String>,
    error: Option<String>,
}

type Try = (Arc<GoogleLogin>, mpsc::Sender<Result<(), String>>);

fn page(status: StatusCode, words: &str) -> Response {
    let page = format!(
        "<!doctype html><html lang=\"sk\"><meta charset=\"utf-8\"><title>YouTube</title><p>{words}</p>"
    );
    // The address of this page has the code in it.
    (status, [(header::REFERRER_POLICY, "no-referrer")], Html(page)).into_response()
}

async fn back(State((login, tell)): State<Try>, Query(back): Query<Back>) -> Response {
    // Not an answer to our question: a browser asks for an icon, and anybody can call this address.
    if !login.is_ours(&back.state) {
        return page(
            StatusCode::BAD_REQUEST,
            "Táto adresa nepatrí k práve prebiehajúcemu pripojeniu.",
        );
    }
    let result = match (back.code, back.error) {
        (Some(code), None) => login.finish(&back.state, &code).await,
        // One word of a list, but whoever knows the state could write anything.
        (_, error) => Err(format!("Google said no: {:.40}", error.unwrap_or_default())),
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
