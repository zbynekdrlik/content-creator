//! What is new about a clip since the last time somebody was told. The server sends it to the
//! phones of those who want it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::plan::PlanState;
use crate::{NoteState, Service, State, api};

/// What the phones have been told about a clip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    fingerprint: Option<String>,
    /// The newest note with an answer.
    answered: i64,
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
    /// How it stands with a clip. Nothing for one that a person cannot look at, or not yet: it
    /// counts from the moment when it is whole.
    #[must_use]
    pub fn of(clip: &api::Clip) -> Option<Self> {
        if clip.is_gone || clip.is_broken {
            return None;
        }
        let fingerprint = Some(clip.fingerprint.clone()?);
        let done = clip.notes.iter().filter(|note| note.state == NoteState::Done);
        let missed = clip.posts.iter().filter_map(|post| post.plan.as_ref());
        Some(Self {
            fingerprint,
            answered: done.map(|note| note.id).max().unwrap_or(0),
            posts: clip.posts.iter().map(|p| (p.service, (p.attempt, p.state))).collect(),
            missed: missed.filter(|p| p.state == PlanState::Missed).map(|p| p.number).collect(),
        })
    }

    /// What is new at a clip that is now `self`, when `before` is what was told of it.
    #[must_use]
    pub fn news(&self, before: Option<&Self>, clip: &api::Clip) -> Vec<News> {
        let say = |title: &str, body: String| News {
            slug: clip.slug.clone(),
            title: title.into(),
            body: if body.is_empty() {
                clip.title.clone()
            } else {
                format!("{}: {body}", clip.title)
            },
        };
        let Some(before) = before else {
            return vec![say("Pribudlo nové video", String::new())];
        };
        let mut news = Vec::new();
        let is_open = clip.notes.iter().any(|note| note.state != NoteState::Done);
        if self.answered > before.answered {
            news.push(say("Úprava je hotová", "pri pripomienke je odpoveď".into()));
        } else if self.fingerprint != before.fingerprint && !is_open {
            // With an open note the work goes on, and its answer will say that it is done.
            news.push(say("Nová verzia videa", String::new()));
        }
        // What a person has said themselves is no news from us.
        let came = |state: State| {
            let posts = clip.posts.iter().filter(|post| post.state == state && !post.by_hand);
            let new = posts.filter(|post| {
                before.posts.get(&post.service) != Some(&(post.attempt, post.state))
            });
            new.map(|post| post.service.name()).collect::<Vec<_>>().join(", ")
        };
        for (state, title) in [
            (State::Published, "Video je zverejnené"),
            (State::Failed, "Video sa nezverejnilo"),
            (State::Unknown, "Pozrite, či je video vonku"),
        ] {
            let services = came(state);
            if !services.is_empty() {
                news.push(say(title, services));
            }
        }
        let missed = clip.posts.iter().filter(|post| {
            post.plan.as_ref().is_some_and(|plan| {
                plan.state == PlanState::Missed && !before.missed.contains(&plan.number)
            })
        });
        let missed = missed.map(|post| post.service.name()).collect::<Vec<_>>().join(", ");
        if !missed.is_empty() {
            news.push(say("Naplánované video nevyšlo", missed));
        }
        news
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

    /// What is told when `before` has become `now`.
    fn told(before: &api::Clip, now: &api::Clip) -> Vec<(String, String)> {
        let news = Told::of(now).unwrap().news(Told::of(before).as_ref(), now);
        news.into_iter().map(|news| (news.title, news.body)).collect()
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
            assert_eq!(Told::of(&half), None);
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
        let words = one("Úprava je hotová", "Klip: pri pripomienke je odpoveď");
        assert_eq!(told(&begun, &done), words);
        assert_eq!(told(&asked, &done), words);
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
        assert_eq!(told(&away, &with(1, State::Unknown)), one("Pozrite, či je video vonku", names));
        let mut said = out.clone();
        for post in &mut said.posts {
            post.by_hand = true;
        }
        assert_eq!(told(&clip(), &said), []);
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
    fn it_is_kept_as_text() {
        let told = Told::of(&clip()).unwrap();
        let text = serde_json::to_string(&told).unwrap();
        assert_eq!(serde_json::from_str::<Told>(&text).unwrap(), told);
    }
}
