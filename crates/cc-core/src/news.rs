//! What is new about a clip since the last time somebody was told. The server sends it to the
//! phones of those who want it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::plan::PlanState;
use crate::{NoteState, Service, State, api};

/// What the phones have been told about a clip. It is kept as text, so a new field needs a value
/// for a text that is older than the field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    fingerprint: Option<String>,
    /// How many notes have an answer.
    answered: usize,
    /// The video is another one than before a note that is still open.
    is_edited: bool,
    /// The last press of each service, and what came of it.
    posts: BTreeMap<Service, (i64, State)>,
    /// The plans that were missed.
    missed: BTreeSet<i64>,
}

/// A notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct News {
    /// The clip that a press on it opens.
    pub slug: String,
    pub title: String,
    pub body: String,
}

impl Told {
    /// What there is to tell about a clip after `before`, and what has been told then. Nothing as
    /// long as the clip was never whole: it is new from the moment when a person can look at it.
    #[must_use]
    pub fn next(before: Option<&Self>, clip: &api::Clip) -> Option<(Self, Vec<News>)> {
        let is_whole = !clip.is_gone && !clip.is_broken && clip.fingerprint.is_some();
        if before.is_none() && !is_whole {
            return None;
        }
        // A clip whose folder is gone or broken shows only some of its posts: of the others, and of
        // its video, the last that was told stays.
        let mut now = before.cloned().unwrap_or_default();
        if is_whole {
            now.fingerprint.clone_from(&clip.fingerprint);
        }
        let is_done = |note: &&api::Note| note.state == NoteState::Done;
        now.answered = clip.notes.iter().filter(is_done).count();
        for post in &clip.posts {
            now.posts.insert(post.service, (post.attempt, post.state));
            if let Some(plan) = post.plan.as_ref().filter(|p| p.state == PlanState::Missed) {
                now.missed.insert(plan.number);
            }
        }
        let say = |title: &str, services: &str| News {
            slug: clip.slug.clone(),
            title: title.into(),
            body: match services {
                "" => clip.title.clone(),
                services => format!("{}: {services}", clip.title),
            },
        };
        let Some(before) = before else {
            return Some((now, vec![say("Pribudlo nové video", "")]));
        };

        let mut news = Vec::new();
        let is_new_video = now.fingerprint != before.fingerprint;
        let is_open = now.answered < clip.notes.len();
        if now.answered > before.answered {
            let is_edited = is_new_video || before.is_edited;
            news.push(say(
                if is_edited { "Úprava je hotová" } else { "Pripomienka má odpoveď" },
                "",
            ));
            now.is_edited = false;
        } else if is_new_video && is_open {
            // The work goes on, and the answer will say that it is done.
            now.is_edited = true;
        } else if is_new_video {
            news.push(say("Nová verzia videa", ""));
        }
        let names = |which: &dyn Fn(&api::Post) -> bool| {
            let posts = clip.posts.iter().filter(|post| which(post));
            posts.map(|post| post.service.name()).collect::<Vec<_>>().join(", ")
        };
        // What a person has said themselves, or taken back, is no news from us.
        let is_news = |post: &api::Post| {
            let last = before.posts.get(&post.service);
            let is_taken_back =
                post.state == State::Unknown && last == Some(&(post.attempt, State::Published));
            !post.by_hand && !is_taken_back && last != Some(&(post.attempt, post.state))
        };
        for (state, is_hidden, title) in [
            (State::Published, false, "Video je zverejnené"),
            (State::Published, true, "Video je nahraté, ale nie je verejné"),
            (State::Failed, false, "Video sa nezverejnilo"),
            (State::Unknown, false, "Ešte nie je isté, či je video vonku"),
        ] {
            let services =
                names(&|post| (post.state, post.is_hidden) == (state, is_hidden) && is_news(post));
            if !services.is_empty() {
                news.push(say(title, &services));
            }
        }
        let missed = names(&|post| {
            post.plan.as_ref().is_some_and(|plan| {
                plan.state == PlanState::Missed && !before.missed.contains(&plan.number)
            })
        });
        if !missed.is_empty() {
            news.push(say("Naplánované video nevyšlo", &missed));
        }
        Some((now, news))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Text;
    use crate::api::{Connection, Note, Plan, Post, Visibility};

    fn post(service: Service, attempt: i64, state: State) -> Post {
        Post {
            service,
            connection: Connection::Ready,
            can_connect: false,
            visibility: Visibility::Public,
            is_marked_as_ai: false,
            account: None,
            state,
            text: Text::default(),
            link: None,
            is_hidden: false,
            by_hand: false,
            wait: 0,
            attempt,
            does_not_know: false,
            is_working: false,
            is_silent: false,
            note: None,
            answer: None,
            plan: None,
        }
    }

    fn note(id: i64, state: NoteState) -> Note {
        Note {
            id,
            clip: "klip".into(),
            state,
            seconds: None,
            text: "a".into(),
            who: "a".into(),
            when: "2027-01-01T10:00:00Z".into(),
            fingerprint: None,
            answer: None,
            key: format!("key-{id}"),
            plan: None,
        }
    }

    fn clip() -> api::Clip {
        api::Clip {
            slug: "klip".into(),
            title: "Klip".into(),
            fingerprint: Some("a".into()),
            is_broken: false,
            can_discard: false,
            is_gone: false,
            posts: Service::ALL.map(|service| post(service, 0, State::Draft)).into(),
            notes: vec![],
        }
    }

    /// What is told at the last of these, one after the other.
    fn after(clips: &[&api::Clip]) -> Vec<(String, String)> {
        let (mut told, mut last) = (None, Vec::new());
        for clip in clips {
            last = Vec::new();
            if let Some((now, news)) = Told::next(told.as_ref(), clip) {
                (told, last) = (Some(now), news);
            }
        }
        last.into_iter().map(|news| (news.title, news.body)).collect()
    }

    /// What is told when `before` has become `now`.
    fn told(before: &api::Clip, now: &api::Clip) -> Vec<(String, String)> {
        after(&[before, now])
    }

    fn one(title: &str, body: &str) -> Vec<(String, String)> {
        vec![(title.into(), body.into())]
    }

    #[test]
    fn a_clip_is_new_when_it_is_whole() {
        for half in [
            api::Clip { is_broken: true, ..clip() },
            api::Clip { is_gone: true, ..clip() },
            api::Clip { fingerprint: None, ..clip() },
        ] {
            assert_eq!(Told::next(None, &half), None);
            assert_eq!(told(&half, &clip()), one("Pribudlo nové video", "Klip"));
        }
        assert_eq!(told(&clip(), &clip()), []);
    }

    #[test]
    fn an_edit_is_told_once_when_it_is_done() {
        let asked = api::Clip { notes: vec![note(1, NoteState::Sent)], ..clip() };
        assert_eq!(told(&clip(), &asked), []);
        // The new video lies there before the answer is written.
        let video = Some("b".to_owned());
        let begun = api::Clip {
            fingerprint: video.clone(),
            notes: vec![note(1, NoteState::Taken)],
            ..clip()
        };
        assert_eq!(told(&asked, &begun), []);
        let done = api::Clip { notes: vec![note(1, NoteState::Done)], ..begun.clone() };
        let words = one("Úprava je hotová", "Klip");
        assert_eq!(after(&[&asked, &begun, &done]), words);
        assert_eq!(after(&[&asked, &begun, &done, &done]), []);
        assert_eq!(told(&asked, &done), words);
        // An answer without another video, and to the older of two notes.
        let two = |old, new| api::Clip { notes: vec![note(2, new), note(1, old)], ..clip() };
        let answer = one("Pripomienka má odpoveď", "Klip");
        let (open, done_first) = (NoteState::Sent, NoteState::Done);
        assert_eq!(told(&two(open, open), &two(open, done_first)), answer);
        assert_eq!(told(&two(open, done_first), &two(done_first, done_first)), answer);
        assert_eq!(told(&done, &done), []);
        // A change that nobody has asked for here.
        let changed = api::Clip { fingerprint: video, ..clip() };
        assert_eq!(told(&clip(), &changed), one("Nová verzia videa", "Klip"));
    }

    #[test]
    fn what_came_of_a_press_is_told_for_all_services_at_once() {
        let with = |attempt, state| {
            let posts = Service::ALL.map(|service| match service {
                Service::Youtube | Service::Tiktok => post(service, attempt, state),
                _ => post(service, 0, State::Draft),
            });
            api::Clip { posts: posts.into(), ..clip() }
        };
        let names = "Klip: YouTube Shorts, TikTok";
        let away = with(1, State::Publishing);
        assert_eq!(told(&clip(), &away), []);
        let out = with(1, State::Published);
        assert_eq!(told(&away, &out), one("Video je zverejnené", names));
        let failed = with(1, State::Failed);
        assert_eq!(told(&away, &failed), one("Video sa nezverejnilo", names));
        // Once more the same, after another press.
        assert_eq!(told(&failed, &with(2, State::Failed)), one("Video sa nezverejnilo", names));
        assert_eq!(
            told(&away, &with(1, State::Unknown)),
            one("Ešte nie je isté, či je video vonku", names)
        );
        let mut said = out.clone();
        for post in &mut said.posts {
            post.by_hand = true;
        }
        assert_eq!(told(&clip(), &said), []);
        // "It was a mistake."
        assert_eq!(told(&said, &with(1, State::Unknown)), []);
        let mut hidden = out.clone();
        for post in &mut hidden.posts {
            post.is_hidden = post.state == State::Published;
        }
        let words = one("Video je nahraté, ale nie je verejné", names);
        assert_eq!(told(&away, &hidden), words);
    }

    #[test]
    fn a_missed_plan_is_told_once() {
        let with = |number, state| {
            let mut clip = clip();
            clip.posts[0].plan = Some(Plan {
                number,
                at: jiff::civil::date(2027, 1, 1).at(10, 0, 0, 0),
                who: "a".into(),
                state,
                why: None,
                is_due: false,
                good_for: 0,
                stop: None,
                late: None,
            });
            clip
        };
        let waiting = with(1, PlanState::Waiting);
        let missed = with(1, PlanState::Missed);
        let words = one("Naplánované video nevyšlo", "Klip: Instagram");
        assert_eq!(told(&clip(), &waiting), []);
        assert_eq!(told(&waiting, &missed), words);
        assert_eq!(told(&missed, &missed), []);
        assert_eq!(told(&missed, &with(2, PlanState::Missed)), words);
    }

    #[test]
    fn a_clip_without_its_folder_still_has_results() {
        let mut out = clip();
        out.posts[0] = post(Service::Instagram, 1, State::Published);
        out.posts[3] = post(Service::Youtube, 1, State::Publishing);
        let gone = api::Clip {
            is_gone: true,
            is_broken: true,
            fingerprint: None,
            posts: vec![post(Service::Youtube, 1, State::Unknown)],
            ..clip()
        };
        let words = one("Ešte nie je isté, či je video vonku", "Klip: YouTube Shorts");
        assert_eq!(told(&out, &gone), words);
        // And nothing is told again when the folder is there once more.
        let mut back = out.clone();
        back.posts[3].state = State::Unknown;
        assert_eq!(after(&[&out, &gone, &back]), []);
    }

    #[test]
    fn it_is_kept_as_text() {
        let (told, _) = Told::next(None, &clip()).unwrap();
        assert_eq!(serde_json::from_str::<Told>("{}").unwrap(), Told::default());
        let text = serde_json::to_string(&told).unwrap();
        assert_eq!(serde_json::from_str::<Told>(&text).unwrap(), told);
    }
}
