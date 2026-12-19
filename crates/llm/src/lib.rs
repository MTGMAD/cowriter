//! Model backends. The prototype talks to a local server (Ollama, LM Studio or
//! llama.cpp's `llama-server`); an embedded llama.cpp backend comes next so the
//! app works with nothing else installed.

use cowriter_core::prompt::CompletionRequest;
use cowriter_core::{BackendConfig, BackendKind};
use serde_json::{json, Value};
use std::time::Duration;

pub trait Completer: Send + Sync {
    /// Returns the model's raw reply; clean it with `cowriter_core::clean_completion`.
    fn complete(&self, req: &CompletionRequest) -> Result<String, String>;
}

pub fn from_config(cfg: &BackendConfig) -> Box<dyn Completer> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(cfg.timeout_ms))
        .build();
    match cfg.kind {
        BackendKind::Ollama => Box::new(Ollama {
            agent,
            cfg: cfg.clone(),
        }),
        BackendKind::OpenAi => Box::new(OpenAi {
            agent,
            cfg: cfg.clone(),
        }),
    }
}

pub struct Ollama {
    agent: ureq::Agent,
    cfg: BackendConfig,
}

impl Completer for Ollama {
    fn complete(&self, req: &CompletionRequest) -> Result<String, String> {
        let url = format!("{}/api/generate", self.cfg.url.trim_end_matches('/'));
        let body = json!({
            "model": self.cfg.model,
            "system": req.system,
            "prompt": req.prompt,
            "stream": false,
            "think": false,
            "keep_alive": "30m",
            "options": {
                "temperature": 0.2,
                "num_predict": req.max_tokens,
                "stop": ["\n"],
            }
        });
        let resp: Value = self
            .agent
            .post(&url)
            .send_json(body)
            .map_err(|e| format!("ollama: {e}"))?
            .into_json()
            .map_err(|e| format!("ollama: bad JSON: {e}"))?;
        resp["response"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("ollama: no response field in {resp}"))
    }
}

pub struct OpenAi {
    agent: ureq::Agent,
    cfg: BackendConfig,
}

impl Completer for OpenAi {
    fn complete(&self, req: &CompletionRequest) -> Result<String, String> {
        let base = self.cfg.url.trim_end_matches('/');
        let url = if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        };
        let body = json!({
            "model": self.cfg.model,
            "messages": [
                {"role": "system", "content": req.system},
                {"role": "user", "content": req.prompt},
            ],
            "temperature": 0.2,
            "max_tokens": req.max_tokens,
            "stop": ["\n"],
            "stream": false,
        });
        let mut call = self.agent.post(&url);
        if let Some(key) = &self.cfg.api_key {
            call = call.set("Authorization", &format!("Bearer {key}"));
        }
        let resp: Value = call
            .send_json(body)
            .map_err(|e| format!("openai: {e}"))?
            .into_json()
            .map_err(|e| format!("openai: bad JSON: {e}"))?;
        resp["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("openai: no content in {resp}"))
    }
}
