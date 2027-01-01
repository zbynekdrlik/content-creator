//! What the server and the page both know. Nothing here reads a file or talks to anybody.

pub mod api;
mod clip;
pub mod news;
mod note;
pub mod plan;
mod rules;
mod state;
pub mod stats;
pub mod talk;

pub use clip::{ClipFile, Service, Text, account_name, is_slug};
pub use note::{NoteRefusal, NoteState, answer_problem, moment, note_problem, sent_problem};
pub use rules::{Count, Problem, counts, problems};
pub use state::{Refusal, State};
