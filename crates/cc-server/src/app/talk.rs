//! The comments of the videos that are out, and our answers. The comments are read when the page
//! asks and are kept nowhere. An answer goes out only from here, by a press of a person at the page:
//! the socket of the notes has no way to it.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use cc_core::api::{self, Visibility};
use cc_core::stats::Reader;
use cc_core::talk::{
    Comments, Given, LOOK_FIRST, LookedReply, Open, Replied, SENDING, SendReply, Talk,
    sent_reply_problem,
};
use cc_publish::{LONGEST_REPLY, ReadVideo};

use super::statistics::{YOUTUBE, id_of};
use super::{AGAIN, Answer, App, Who};
use crate::store::{Begun, Reply, now};

/// So long the page waits for the end of an answer. It goes on, and the page says that nobody knows.
/// Cloudflare would end the connection after 100 seconds.
const WAIT: Duration = Duration::from_secs(60);
// So the end is known before that, and the page is told the truth.
const _: () = assert!(LONGEST_REPLY.as_secs() + 5 <= WAIT.as_secs());

/// Says at each comment that an answer of ours may be there or not. That one of ours is there proves
/// nothing: it may be another one, from here or from YouTube itself.
fn mark(given: &mut Given, all: Vec<(String, Open)>) {
    for (comment, open) in all {
        if let Some(thread) = given.list.iter_mut().find(|one| one.first.id == comment) {
            thread.open = Some(open);
        }
    }
}

pub async fn comments(State(app): State<App>, Path(slug): Path<String>) -> Answer<Talk> {
    let out = app.out(Some(&slug))?.pop();
    if out.is_none() {
        // A person may have just taken back that it is out, while the page was asking.
        // The folder of the clip may be gone too.
        let is_known =
            app.0.clips.find(&slug).is_some() || !app.open_posts(&slug, None)?.is_empty();
        is_known.then_some(()).ok_or(api::Error::NotFound)?;
    }
    let video = out.as_ref().and_then(id_of);
    let commenting = &app.0.services.commenting;
    let (channel, mut comments) = match video {
        Some(id) => commenting.of(id).await,
        None => (None, Comments::NoLink),
    };
    // The login that reads the numbers may know why there are none.
    let known = video.and_then(|id| app.video(id));
    match (&mut comments, known) {
        (Comments::Given(given), _) => {
            mark(given, app.0.store.open_replies(&slug, YOUTUBE, app.reply_time())?);
        }
        (Comments::Hidden | Comments::Off, Some(ReadVideo::Ours(counted, _)))
            if counted.visibility == Visibility::Private =>
        {
            comments = Comments::Private;
        }
        _ => {}
    }
    let can_connect = app.0.address.is_some() && commenting.can_connect();
    // After the question: it has shown whether the login counts.
    let reader = Reader { login: commenting.login(), can_connect, channel };
    Ok(Json(Talk { reader, comments }))
}

pub async fn reply(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path(slug): Path<String>,
    Json(sent): Json<SendReply>,
) -> Answer<Replied> {
    if let Some(problem) = sent_reply_problem(&sent) {
        return Err(api::Error::Text(problem).into());
    }
    let out = app.out(Some(&slug))?.pop().ok_or(api::Error::NotFound)?;
    let video = id_of(&out).ok_or(api::Error::NotFound)?.to_owned();
    let SendReply { key, comment, text } = sent;
    let reply = Reply { key, clip: slug, service: YOUTUBE, comment, who };
    match app.0.store.begin_reply(&reply)? {
        Begun::Go => {}
        Begun::Before(came) => return Ok(Json(came)),
        Begun::Other { is_sending } => {
            let words = if is_sending { SENDING } else { LOOK_FIRST };
            return Ok(Json(Replied::Refused(words.into())));
        }
    }
    // In a task of its own: what was begun is written down also when the browser is gone.
    let sending = tokio::spawn(app.send(video, reply, text));
    let came = tokio::time::timeout(WAIT, sending).await;
    Ok(Json(came.ok().and_then(Result::ok).unwrap_or(Replied::Sending)))
}

impl App {
    /// The moment, and how long after a press nobody can say yet that the answer is not there: a third
    /// of the time for a video, so ten minutes. YouTube is given at most [`LONGEST_REPLY`] to take it.
    fn reply_time(&self) -> (i64, Duration) {
        (now(), self.0.look_after / 3)
    }

    /// Ends with the result in the database, whatever happens on the way: until then no other answer
    /// goes to this comment.
    async fn send(self, video: String, reply: Reply, text: String) -> Replied {
        let (app, comment) = (self.clone(), reply.comment.clone());
        // In a task of its own, so that a panic comes back as an error. Nobody knows the end then.
        let sent = tokio::spawn(async move {
            app.0.services.commenting.reply(&video, &comment, text.trim()).await
        });
        let (came, id) = sent.await.unwrap_or((Replied::Unknown, None));
        let mut pause = Duration::from_millis(100);
        while self.0.store.end_reply(&reply, &came, id.as_deref()).is_err() {
            tracing::error!(?reply, ?came, "what came of an answer is not written yet");
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(AGAIN);
        }
        came
    }
}

/// Asks what came of a press, and sends nothing.
pub async fn came(
    State(app): State<App>,
    Path((slug, key)): Path<(String, String)>,
) -> Answer<Replied> {
    Ok(Json(app.0.store.reply(&slug, &key)?.ok_or(api::Error::NotFound)?))
}

/// A person has looked at YouTube.
pub async fn looked(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path(slug): Path<String>,
    Json(LookedReply { key, is_there }): Json<LookedReply>,
) -> Answer<()> {
    Ok(Json(app.0.store.decide_reply(&slug, &key, &who, is_there, app.reply_time())?))
}
