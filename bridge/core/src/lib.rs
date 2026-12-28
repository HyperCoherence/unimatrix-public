//! The Bridge Service: holds the project list, polls the Task Hub and runs signed
//! instructions through the Project Agents. It has no user interface of its own.

pub mod agent;
mod helpers;
pub mod briefs;
pub mod direct;
pub mod director;
mod drives;
pub mod engine;
pub mod harness;
pub mod images;
mod mentions;
mod neutts;
mod phonon;
mod read_only;
mod run_folder;
pub mod sessions;
pub mod setup;
mod speaker;
mod speech;
pub mod steps;
pub mod store;
mod usage;
pub mod vault;
mod voices;


pub use direct::DirectOptions;
#[cfg(unix)]
pub use drives::keep_private;
pub use engine::{CodePairing, Engine, Invite, Number, PairingView, Person, Role, Status, CARDS_AT_ONCE, LONGEST_BRIEF, LOOKUPS_AT_ONCE};
pub use sessions::Homes;
pub use speaker::{VoiceModel, VoiceQuality};
pub use speech::VoiceMessages;
pub use store::{Project, Secret, SecretOutcome, SecretProxy, SecretUse, Store, TrustedApp};
pub use voices::{CustomVoice, SpokenAudio, VoiceListItem, VoiceSamplePreview, BUILTIN_VOICES};
