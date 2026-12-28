//! What the server and the page both know. Nothing here reads a file or talks to anybody.

pub mod api;
mod clip;
mod note;
mod rules;
mod state;

pub use clip::{ClipFile, Service, Text, account_name, is_slug};
pub use note::{NoteRefusal, NoteState, moment, note_problem};
pub use rules::{Count, Problem, counts, problems};
pub use state::{Refusal, State};
