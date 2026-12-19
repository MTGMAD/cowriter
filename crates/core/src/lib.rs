//! Platform-independent pieces of Cowriter: configuration, prompt building,
//! cleaning model output and the suggestion state machine.

pub mod config;
pub mod prompt;
pub mod suggestion;

pub use config::{AppRules, BackendConfig, BackendKind, Config};
pub use suggestion::{clean_completion, clean_continuation, split_next_word, Suggestion};
