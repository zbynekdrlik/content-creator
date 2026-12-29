//! Publishing at a time that a person has chosen. A plan is made, moved and cancelled only here, by
//! a person at the page; the socket for the notes has no way to it.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use cc_core::api::{self, Connection};
use cc_core::plan::{PlanState, Stop, is_late, is_too_late, moment_of};
use cc_core::{Refusal, Service, State as PostState, Text, problems};
use cc_publish::Video;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

use super::{Answer, App, Who, here};
use crate::clips::Found;
use crate::store::{Attempt, Of, Plan, Row};

fn local(at: Timestamp) -> DateTime {
    here().to_datetime(at)
}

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

    /// The attempt that the plan has begun, with what goes out. Nothing when nothing goes out.
    fn take(&self, plan: &Plan) -> Result<Option<(Attempt, Video, Text)>, api::Error> {
        let (found, proposal) = self.of_plan(plan);
        let of = Of { clip: &plan.clip, service: plan.service, proposal: &proposal };
        let row = self.0.store.post(of)?;
        // Reading a new video takes a while, so the clock is looked at after it.
        let video = self.stop(plan, found.as_ref(), &row);
        let now = self.0.clock.now();
        let stop = if is_too_late(plan.at, now) {
            Stop::TooLate
        } else {
            match video {
                Err(stop) => stop,
                Ok(video) => match self.0.store.take_plan(of, plan.number, now) {
                    Ok(row) => {
                        let (clip, service) = (plan.clip.clone(), plan.service);
                        let attempt = Attempt { clip, service, number: row.attempt };
                        return Ok(Some((attempt, video, row.text)));
                    }
                    Err(api::Error::Changed) => Stop::TextChanged,
                    // It was moved or cancelled a moment ago.
                    Err(api::Error::State(Refusal::OldPlan)) => return Ok(None),
                    Err(api::Error::State(refusal)) => Stop::State(refusal),
                    Err(error) => return Err(error),
                },
            }
        };
        match self.0.store.miss_plan(of, plan.number, &stop.words(), now) {
            Ok(()) | Err(api::Error::State(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The folder of a planned clip, and what is proposed there now.
    fn of_plan(&self, plan: &Plan) -> (Option<Found>, Text) {
        let found = self.0.clips.find(&plan.clip);
        let file = found.as_ref().and_then(|found| found.file.as_ref());
        let proposal = file.and_then(|file| file.texts.get(&plan.service)).cloned();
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
        match self.0.services.connection(plan.service) {
            Connection::Ready => {}
            Connection::Refused(words) => return Err(Stop::Told(words)),
            Connection::None | Connection::ByHand => return Err(Stop::NotConnected),
        }
        if let Some(problem) = problems(plan.service, &plan.text).first() {
            return Err(Stop::Told(problem.words()));
        }
        let video = self.open(found).map_err(|_| Stop::NoVideo)?;
        if video.fingerprint() != plan.fingerprint {
            return Err(Stop::VideoChanged);
        }
        Ok(video)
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
        let why = match plan.state {
            PlanState::Waiting => self.stop(&plan, found, row).err().map(|stop| stop.words()),
            // Since then there was another press, or a person has said that it is not there.
            _ if plan.attempt != Some(row.attempt) => return Ok(None),
            PlanState::Begun if row.state == PostState::Draft => return Ok(None),
            PlanState::Begun | PlanState::Missed => plan.why,
        };
        let begun = plan.ended.filter(|_| plan.state == PlanState::Begun);
        Ok(Some(api::Plan {
            number: plan.number,
            at: local(plan.at),
            who: plan.who,
            state: plan.state,
            why,
            late: begun.filter(|begun| is_late(plan.at, *begun)).map(local),
        }))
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
    Json(api::MakePlan { seen, fingerprint, at }): Json<api::MakePlan>,
) -> Answer<api::Clip> {
    let (found, service, proposal) = app.find(&slug, &service)?;
    app.can_go_out(service, &seen)?;
    app.watched(found, &fingerprint).await?;
    let at = moment(at, app.0.clock.now(), &here())?;
    let of = Of { clip: &slug, service, proposal: &proposal };
    app.0.store.make_plan(of, &who, &seen, &fingerprint, at)?;
    app.answer_plan(slug).await
}

/// Not `find`, here and below: a plan can be moved and cancelled also when the folder of the clip is
/// not as it was.
pub async fn shift(
    State(app): State<App>,
    Extension(Who(who)): Extension<Who>,
    Path((slug, service)): Path<(String, String)>,
    Json(api::MovePlan { plan, at }): Json<api::MovePlan>,
) -> Answer<api::Clip> {
    let service = Service::from_key(&service).ok_or(api::Error::NotFound)?;
    let at = moment(at, app.0.clock.now(), &here())?;
    let of = Of { clip: &slug, service, proposal: &Text::default() };
    app.0.store.move_plan(of, &who, plan, at)?;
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
