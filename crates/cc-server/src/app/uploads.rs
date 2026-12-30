//! The requests about videos that people bring.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Json, Path, Query, State};
use cc_core::api::{self, BeginUpload, Upload};
use serde::Deserialize;

use super::{Answer, App, Who};
use crate::Uploads;
use crate::uploads::No;

impl From<No> for api::Error {
    fn from(no: No) -> Self {
        match no {
            No::Words(words) => Self::Text(words.into()),
            No::NotFound => Self::NotFound,
            // The page asks how far it is, and goes on from there.
            No::Elsewhere(there) => {
                tracing::info!(there, "a part for another place");
                Self::Changed
            }
            No::Broken => Self::Server,
        }
    }
}

impl App {
    fn uploads(&self) -> Result<&Uploads, api::Error> {
        self.0.uploads.as_ref().ok_or(api::Error::NotFound)
    }

    /// How far it is. The first who hears that every byte is there begins the work.
    fn far(&self, id: &str) -> Result<Upload, api::Error> {
        let (upload, is_mine) = self.uploads()?.state(id)?;
        if is_mine {
            let (app, id) = (self.clone(), id.to_owned());
            // It goes on when the person closes the page.
            tokio::spawn(async move {
                let Ok(uploads) = app.uploads() else { return };
                if let Some(slug) = uploads.finish(&id).await {
                    app.tell(&slug);
                }
            });
        }
        Ok(upload)
    }
}

pub(super) async fn begin(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Json(what): Json<BeginUpload>,
) -> Answer<Upload> {
    let begun = app.reading(move |app| Ok(app.uploads()?.begin(&who, what)?)).await?;
    Ok(Json(begun))
}

#[derive(Deserialize)]
pub(super) struct Place {
    at: u64,
}

pub(super) async fn put(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(Place { at }): Query<Place>,
    part: Bytes,
) -> Answer<Upload> {
    let to = id.clone();
    app.reading(move |app| Ok(app.uploads()?.put(&to, at, &part)?)).await?;
    Ok(Json(app.far(&id)?))
}

pub(super) async fn far(State(app): State<App>, Path(id): Path<String>) -> Answer<Upload> {
    Ok(Json(app.far(&id)?))
}
