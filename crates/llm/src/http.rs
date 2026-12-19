//! Optional backends that talk to a model server the user runs themselves
//! (Ollama, LM Studio, llama.cpp's `llama-server`). Off by default.

use crate::Completer;
use cowriter_core::prompt::CompletionRequest;
use cowriter_core::BackendConfig;
use serde_json::{json, Value};
use std::time::Duration;

fn agent(cfg: &BackendConfig) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(cfg.timeout_ms))
        .build()
}

pub struct Ollama {
    agent: ureq::Agent,
    cfg: BackendConfig,
}

impl Ollama {
    pub fn new(cfg: &BackendConfig) -> Self {
        Self {
            agent: agent(cfg),
            cfg: cfg.clone(),
        }
    }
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

impl OpenAi {
    pub fn new(cfg: &BackendConfig) -> Self {
        Self {
            agent: agent(cfg),
            cfg: cfg.clone(),
        }
    }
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
