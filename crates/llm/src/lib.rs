//! Model backends. By default the model runs inside Cowriter through llama.cpp;
//! a model server the user already runs (Ollama, LM Studio) is an option.

mod builtin;
mod http;
pub mod models;

use cowriter_core::prompt::CompletionRequest;
use cowriter_core::{BackendConfig, BackendKind};

pub trait Completer: Send + Sync {
    /// Returns the model's raw reply; clean it with `cowriter_core::clean_completion`.
    fn complete(&self, req: &CompletionRequest) -> Result<String, String>;

    /// True for base models that continue `full_text` directly; clean their replies
    /// with `cowriter_core::clean_continuation` instead.
    fn raw_continuation(&self) -> bool {
        false
    }
}

/// Builds the backend the config asks for. For the built-in backend the model
/// file must already be on disk (see [`models::ensure`]).
pub fn from_config(cfg: &BackendConfig) -> Result<Box<dyn Completer>, String> {
    Ok(match cfg.kind {
        BackendKind::BuiltIn => Box::new(builtin::BuiltIn::start(&models::resolve(
            &cfg.built_in_model,
        )?)?),
        BackendKind::Ollama => Box::new(http::Ollama::new(cfg)),
        BackendKind::OpenAi => Box::new(http::OpenAi::new(cfg)),
    })
}
