//! The comments of the videos that are out, and our answers. The comments are read when the page
//! asks and are kept nowhere. An answer goes out only from here, by a press of a person at the page:
//! the socket of the notes has no way to it.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use cc_core::api::{self, Visibility};
use cc_core::stats::Reader;
use cc_core::talk::{Comments, Given, Replied, SendReply, Talk, sent_reply_problem};
use cc_publish::{LONGEST_REPLY, ReadVideo};
use jiff::Timestamp;

use super::statistics::{YOUTUBE, id_of};
use super::{Answer, App, Who};
use crate::store::Reply;

/// So long the page waits for the end of an answer. It goes on, and the page says that nobody knows.
/// Cloudflare would end the connection after 100 seconds.
const WAIT: Duration = Duration::from_secs(60);
// So the end is known before that, and the page is told the truth.
const _: () = assert!(LONGEST_REPLY.as_secs() + 5 <= WAIT.as_secs());

/// Says at each comment that an answer of ours may be there or not. When an answer of ours is there
/// since the press, it is out.
fn mark(given: &mut Given, unclear: Vec<(String, String)>) {
    for (comment, pressed) in unclear {
        let Some(thread) = given.list.iter_mut().find(|one| one.first.id == comment) else {
            continue;
        };
        let at = |when: &str| when.parse::<Timestamp>().ok();
        // The clocks may differ a little.
        let since = at(&pressed).map(|at| at.saturating_sub(jiff::SignedDuration::from_mins(1)));
        let is_out = thread.replies.iter().any(|reply| {
            reply.is_ours && matches!((at(&reply.when), &since), (Some(when), Some(Ok(since))) if when >= *since)
        });
        if !is_out {
            thread.unclear = Some(pressed);
        }
    }
}

pub async fn comments(State(app): State<App>, Path(slug): Path<String>) -> Answer<Talk> {
    let out = app.out(Some(&slug))?.pop().ok_or(api::Error::NotFound)?;
    let commenting = &app.0.services.commenting;
    let (channel, mut comments) = match id_of(&out) {
        Some(id) => commenting.of(id).await,
        None => (None, Comments::NoLink),
    };
    // The login that reads the numbers may know why there are none.
    let known = id_of(&out).and_then(|id| app.video(id));
    match (&mut comments, known) {
        (Comments::Given(given), _) => mark(given, app.0.store.unclear_replies(&slug, YOUTUBE)?),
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
    if let Some(came) = app.0.store.begin_reply(&reply)? {
        return Ok(Json(came));
    }
    // In a task of its own: what was begun is written down also when the browser is gone.
    let sending = tokio::spawn(async move {
        let commenting = &app.0.services.commenting;
        let (came, id) = commenting.reply(&video, &reply.comment, text.trim()).await;
        if app.0.store.end_reply(&reply, &came, id.as_deref()).is_err() {
            // The row still says "sending", which is taken for unknown, and is never sent again.
            tracing::error!(?reply, ?came, "what came of an answer is not written");
        }
        came
    });
    // Also after a panic nobody knows.
    let came = tokio::time::timeout(WAIT, sending).await;
    Ok(Json(came.ok().and_then(Result::ok).unwrap_or(Replied::Unknown)))
}

#[cfg(test)]
mod tests {
    use cc_core::talk::{Comment, Thread};

    use super::*;

    fn comment(id: &str, is_ours: bool, when: &str) -> Comment {
        let (link, who, text) = (String::new(), String::new(), String::new());
        Comment { id: id.into(), link, who, is_ours, text, when: when.into(), likes: None }
    }

    #[test]
    fn an_answer_that_is_there_is_not_unclear_any_more() {
        for (is_ours, when, is_unclear) in [
            (true, "2026-12-29T10:00:03Z", false),
            (true, "2026-12-29T09:59:30Z", false),
            // Another one of ours from before, and one of somebody else.
            (true, "2026-12-29T08:00:00Z", true),
            (false, "2026-12-29T10:00:03Z", true),
        ] {
            let thread = Thread {
                first: comment("Ug", false, "2026-12-01T10:00:00Z"),
                replies: vec![comment("Ug.1", is_ours, when)],
                is_more: false,
                can_reply: true,
                unclear: None,
            };
            let mut given = Given { list: vec![thread], is_more: false };
            mark(&mut given, vec![("Ug".into(), "2026-12-29T10:00:00Z".into())]);
            assert_eq!(given.list[0].unclear.is_some(), is_unclear, "{when}");
        }
    }
}
