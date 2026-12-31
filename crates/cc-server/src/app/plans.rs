//! Publishing at a time that a person has chosen. A plan is made, moved and cancelled only here, by
//! a person at the page; the socket for the notes has no way to it.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use cc_core::api::{self, Connection};
use cc_core::plan::{PlanState, Stop, good_for, is_late, is_too_late, moment_of};
use cc_core::{Refusal, Service, State as PostState, Text, problems};
use cc_publish::Video;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use super::{Answer, App, Who};
use crate::clips::Found;
use crate::store::{Attempt, Of, Plan, Row, Seen};

/// The moment that a person means by a time on the wall.
fn moment(at: DateTime, now: Timestamp, zone: &TimeZone) -> Result<Timestamp, api::Error> {
    moment_of(at, zone, now).map_err(|wrong| api::Error::Text(wrong.words().into()))
}

impl App {
    /// From now on every plan goes out at its time. Those whose time was while no server lived are
    /// looked at first. Call it after [`Self::begin`].
    pub fn begin_plans(&self) {
        let app = self.clone();
        tokio::spawn(async move {
            loop {
                // In a task of its own, so that not even a panic ends this.
                let round = tokio::spawn(app.clone().publish_planned()).await;
                let pause = round.unwrap_or_else(|error| {
                    tracing::error!(%error, "the plans");
                    app.0.clock.wake
                });
                // A change while this was busy has left its mark, and the sleep ends at once.
                let _ = tokio::time::timeout(pause, app.0.replanned.notified()).await;
            }
        });
    }

    /// Does what is due and says how long there is nothing to do.
    async fn publish_planned(self) -> Duration {
        let wake = self.0.clock.wake;
        let Ok(plans) = self.0.store.waiting_plans() else { return wake };
        for plan in plans {
            let left = plan.at.duration_since(self.0.clock.now());
            if left.is_positive() {
                // The earliest one that is still ahead.
                return Duration::try_from(left).unwrap_or(wake).min(wake);
            }
            let clip = plan.clip.clone();
            if let Err(error) = self.clone().begin_planned(plan).await {
                // It waits still, and is tried again until it is too late.
                tracing::error!(clip, ?error, "a plan is due and could not be looked at");
            }
            self.tell(&clip);
        }
        wake
    }

    /// Takes a plan whose time has come and publishes, or writes down why nothing goes out.
    async fn begin_planned(self, plan: Plan) -> Result<(), api::Error> {
        let taken = self.reading(move |app| app.take(&plan)).await?;
        if let Some((attempt, video, text)) = taken {
            // The same way as after a press.
            tokio::spawn(self.publish(attempt, video, text));
        }
        Ok(())
    }

    /// The attempt that the plan has begun, with what goes out. Nothing when nothing goes out, or not
    /// yet.
    fn take(&self, plan: &Plan) -> Result<Option<(Attempt, Video, Text)>, api::Error> {
        let (found, proposal) = self.of_plan(plan);
        let of = Of { clip: &plan.clip, service: plan.service, proposal: &proposal };
        let row = self.0.store.post(of)?;
        // As it is now: while the ones before it were looked at, a note may have been answered.
        let last = self.0.store.plan(&plan.clip, plan.service)?;
        let is_same = |last: &Plan| (last.number, last.state) == (plan.number, plan.state);
        let Some(plan) = last.filter(is_same) else { return Ok(None) };
        // Reading a new video takes a while, so the clock is looked at after it.
        let video = self.stop(&plan, found.as_ref(), &row);
        let now = self.0.clock.now();
        let is_too_late = is_too_late(plan.at, now);
        let why = match video {
            Err(stop) if stop.is_unreadable() => {
                if !is_too_late {
                    tracing::warn!(clip = plan.clip, ?stop, "a plan is due and is tried again");
                    return Ok(None);
                }
                format!("{} {}", Stop::TooLate.words(), stop.words())
            }
            _ if is_too_late => Stop::TooLate.words(),
            Err(stop) => stop.words(),
            Ok(video) => match self.0.store.take_plan(of, plan.number, now) {
                Ok(row) => {
                    let (clip, service) = (plan.clip.clone(), plan.service);
                    let attempt = Attempt { clip, service, number: row.attempt };
                    return Ok(Some((attempt, video, row.text)));
                }
                Err(api::Error::Changed) => Stop::TextChanged.words(),
                // It was moved or cancelled a moment ago.
                Err(api::Error::State(Refusal::OldPlan)) => return Ok(None),
                Err(api::Error::State(refusal)) => Stop::State(refusal).words(),
                Err(error) => return Err(error),
            },
        };
        match self.0.store.miss_plan(of, plan.number, &why, now) {
            Ok(()) | Err(api::Error::State(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The folder of a planned clip, and what is proposed there now.
    fn of_plan(&self, plan: &Plan) -> (Option<Found>, Text) {
        let found = self.0.clips.find(&plan.clip);
        let file = found.as_ref().and_then(|found| found.file.as_ref());
        let proposal = file.and_then(|file| file.proposal(plan.service)).cloned();
        (found, proposal.unwrap_or_default())
    }

    /// The video that the person has seen, or why nothing would go out now.
    fn stop(&self, plan: &Plan, found: Option<&Found>, row: &Row) -> Result<Video, Stop> {
        let found = found.ok_or(Stop::NoVideo)?;
        if found.file.is_none() {
            return Err(Stop::NoTexts);
        }
        row.state.press().map_err(Stop::State)?;
        if row.text != plan.text {
            return Err(Stop::TextChanged);
        }
        let video = self.open(found).map_err(|_| Stop::NoVideo)?;
        if video.fingerprint() != plan.fingerprint {
            return Err(Stop::VideoChanged);
        }
        if plan.has_new_note {
            return Err(Stop::Note);
        }
        let (planned, now) = (plan.visibility, self.0.services.visibility(plan.service));
        if planned != now {
            return Err(Stop::Visibility { planned, now });
        }
        match self.0.services.connection(plan.service) {
            Connection::Ready => {}
            Connection::Refused(words) => return Err(Stop::Told(words)),
            Connection::None | Connection::ByHand => return Err(Stop::NotConnected),
        }
        match problems(plan.service, &plan.text).first() {
            Some(problem) => Err(Stop::Told(problem.words())),
            None => Ok(video),
        }
    }

    /// What there is to say against a plan that waits.
    fn against(&self, plan: &Plan, found: Option<&Found>, row: &Row) -> Option<Stop> {
        let now = self.0.clock.now();
        if is_too_late(plan.at, now) {
            return Some(Stop::TooLate);
        }
        // The page never promises a time that is over.
        self.stop(plan, found, row).err().or_else(|| is_late(plan.at, now).then_some(Stop::Due))
    }

    /// The plan of a post as the page shows it.
    pub(super) fn planned(
        &self,
        clip: &str,
        service: Service,
        found: Option<&Found>,
        row: &Row,
    ) -> Result<Option<api::Plan>, api::Error> {
        let Some(plan) = self.0.store.plan(clip, service)? else { return Ok(None) };
        let is_waiting = plan.state == PlanState::Waiting;
        // Since then there was another press, or a person has said that it is not there.
        if !is_waiting
            && (plan.attempt != Some(row.attempt)
                || (plan.state, row.state) == (PlanState::Begun, PostState::Draft))
        {
            return Ok(None);
        }
        let stop = if is_waiting { self.against(&plan, found, row) } else { None };
        let now = self.0.clock.now();
        let local = |at| self.0.zone.to_datetime(at);
        let begun = plan.ended.filter(|_| plan.state == PlanState::Begun);
        Ok(Some(api::Plan {
            number: plan.number,
            at: local(plan.at),
            who: plan.who,
            state: plan.state,
            why: stop.as_ref().map(Stop::words).or(plan.why),
            is_due: is_waiting && now >= plan.at,
            good_for: if is_waiting && stop.is_none() { good_for(plan.at, now) } else { 0 },
            stop,
            late: begun.filter(|begun| is_late(plan.at, *begun)).map(local),
        }))
    }

    /// A plan of another video or text than there is now is not moved: it would never go out.
    async fn can_move(&self, clip: &str, service: Service, number: i64) -> Result<(), api::Error> {
        let clip = clip.to_owned();
        let look = move |app: &Self| {
            let plan = app.0.store.plan(&clip, service)?;
            // Of any other the store says what is true instead.
            let is_it = |plan: &Plan| (plan.number, plan.state) == (number, PlanState::Waiting);
            let Some(plan) = plan.filter(is_it) else { return Ok(()) };
            let (found, proposal) = app.of_plan(&plan);
            let row = app.0.store.post(Of { clip: &clip, service, proposal: &proposal })?;
            match app.stop(&plan, found.as_ref(), &row) {
                Err(stop) if stop.is_over() => {
                    let words = format!("{} {}", stop.words(), stop.advice(false));
                    Err(api::Error::Text(words))
                }
                _ => Ok(()),
            }
        };
        self.reading(look).await
    }

    /// After a plan was made, moved or cancelled.
    async fn answer_plan(&self, slug: String) -> Answer<api::Clip> {
        self.0.replanned.notify_one();
        self.tell(&slug);
        self.answer_open(slug).await
    }
}

pub async fn make(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(plan): Json<api::MakePlan>,
) -> Answer<api::Clip> {
    let api::MakePlan { seen, fingerprint, at, visibility, seen_note, knows_others } = plan;
    let (found, service, proposal) = app.find(&slug, &service)?;
    app.can_go_out(service, &seen, knows_others)?;
    app.watched(found, &fingerprint).await?;
    let now = app.0.services.visibility(service);
    if now != visibility {
        let words = Stop::Visibility { planned: visibility, now }.words();
        return Err(api::Error::Text(format!("{words} Pozrite si to a naplánujte znova.")).into());
    }
    let at = moment(at, app.0.clock.now(), &app.0.zone)?;
    let of = Of { clip: &slug, service, proposal: &proposal };
    app.0.store.make_plan(
        of,
        &who,
        Seen { text: &seen, fingerprint: &fingerprint, visibility, note: seen_note },
        at,
    )?;
    app.answer_plan(slug).await
}

/// Not `find`, here and below: a plan can be moved and cancelled also when the folder of the clip is
/// not as it was.
pub async fn shift(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::MovePlan { plan, at, seen_note }): Json<api::MovePlan>,
) -> Answer<api::Clip> {
    let service = Service::from_key(&service).ok_or(api::Error::NotFound)?;
    let at = moment(at, app.0.clock.now(), &app.0.zone)?;
    app.can_move(&slug, service, plan).await?;
    let of = Of { clip: &slug, service, proposal: &Text::default() };
    app.0.store.move_plan(of, &who, plan, at, seen_note)?;
    app.answer_plan(slug).await
}

pub async fn cancel(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::CancelPlan { plan }): Json<api::CancelPlan>,
) -> Answer<api::Clip> {
    let service = Service::from_key(&service).ok_or(api::Error::NotFound)?;
    let of = Of { clip: &slug, service, proposal: &Text::default() };
    app.0.store.cancel_plan(of, &who, plan, app.0.clock.now())?;
    app.answer_plan(slug).await
}
