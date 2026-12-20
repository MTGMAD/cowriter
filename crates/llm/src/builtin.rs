//! The built-in backend: llama.cpp running inside Cowriter, on the GPU where
//! there is one (Metal on Apple Silicon).
//!
//! The model is a base model, so the prompt is simply the user's text and the
//! model continues it. The KV cache is kept between requests: while the user
//! types, only the new tokens at the end are processed.

use crate::Completer;
use cowriter_core::prompt::CompletionRequest;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::time::Instant;

const N_CTX: u32 = 2048;
/// Longest prompt kept, in tokens; older text is dropped from the front.
const MAX_PROMPT_TOKENS: usize = 1536;

type Job = (String, u32, usize, Sender<Result<String, String>>);

pub struct BuiltIn {
    jobs: Mutex<Sender<Job>>,
}

impl BuiltIn {
    /// Loads the model on its own thread. Returns once it is ready, or failed to load.
    pub fn start(model_path: &Path) -> Result<Self, String> {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let path = model_path.to_path_buf();
        std::thread::Builder::new()
            .name("cowriter-llama".into())
            .spawn(move || {
                let started = Instant::now();
                // Silence llama.cpp and ggml (Metal) logs unless debugging.
                llama_cpp_2::send_logs_to_tracing(
                    llama_cpp_2::LogOptions::default()
                        .with_logs_enabled(log::log_enabled!(log::Level::Debug)),
                );
                let backend = match LlamaBackend::init() {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("llama.cpp: {e}")));
                        return;
                    }
                };
                let params = LlamaModelParams::default().with_n_gpu_layers(999);
                let model = match LlamaModel::load_from_file(&backend, &path, &params) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ =
                            ready_tx.send(Err(format!("could not load {}: {e}", path.display())));
                        return;
                    }
                };
                let threads = std::thread::available_parallelism()
                    .map(|n| n.get() as i32)
                    .unwrap_or(4)
                    .min(8);
                let ctx_params = LlamaContextParams::default()
                    .with_n_ctx(NonZeroU32::new(N_CTX))
                    .with_n_batch(N_CTX)
                    .with_n_threads(threads)
                    .with_n_threads_batch(threads);
                let ctx = match model.new_context(&backend, ctx_params) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("llama.cpp context: {e}")));
                        return;
                    }
                };
                let mut worker = Worker {
                    model: &model,
                    ctx,
                    cached: Vec::new(),
                };
                // Run once so the GPU kernels are ready before the first real suggestion.
                let _ = worker.complete("Hello", 2, 1);
                log::info!("model loaded in {:.1}s", started.elapsed().as_secs_f32());
                let _ = ready_tx.send(Ok(()));
                while let Ok((prompt, max_tokens, max_words, reply)) = job_rx.recv() {
                    let t = Instant::now();
                    let result = worker.complete(&prompt, max_tokens, max_words);
                    log::debug!("generated in {:?}", t.elapsed());
                    let _ = reply.send(result);
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx
            .recv()
            .map_err(|_| "the model thread stopped".to_string())??;
        Ok(Self {
            jobs: Mutex::new(job_tx),
        })
    }
}

impl Completer for BuiltIn {
    fn complete(&self, req: &CompletionRequest) -> Result<String, String> {
        // A base model continues best from the last real character, so drop
        // trailing spaces; the reply then starts with the space itself.
        let text = req.full_text.trim_end();
        if text.is_empty() {
            return Ok(String::new());
        }
        let prompt = if req.style_prefix.is_empty() {
            text.to_string()
        } else {
            format!("{}\n\n{text}", req.style_prefix)
        };
        let (tx, rx) = mpsc::channel();
        self.jobs
            .lock()
            .map_err(|_| "model lock poisoned".to_string())?
            .send((prompt, req.max_tokens, req.max_words, tx))
            .map_err(|_| "the model thread stopped".to_string())?;
        rx.recv()
            .map_err(|_| "the model thread stopped".to_string())?
    }

    fn raw_continuation(&self) -> bool {
        true
    }
}

/// True once `text` holds more than `max_words` words or ends a sentence,
/// so generation can stop as soon as nothing more would be shown.
fn enough(text: &str, max_words: usize) -> bool {
    let words = text.split_whitespace().count();
    let ended =
        text.trim_end().ends_with(['.', '!', '?']) && text.chars().any(char::is_alphanumeric);
    // The last word may still be growing, so wait for the one after it to start.
    words > max_words || ended
}

struct Worker<'m> {
    model: &'m LlamaModel,
    ctx: LlamaContext<'m>,
    /// Prompt tokens currently in the KV cache.
    cached: Vec<LlamaToken>,
}

impl Worker<'_> {
    fn complete(
        &mut self,
        prompt: &str,
        max_tokens: u32,
        max_words: usize,
    ) -> Result<String, String> {
        let vocab = self.model.vocab();
        let mut tokens = vocab.tokenize(prompt.as_bytes(), true, false);
        if tokens.len() > MAX_PROMPT_TOKENS {
            tokens.drain(..tokens.len() - MAX_PROMPT_TOKENS);
        }
        if tokens.is_empty() {
            return Ok(String::new());
        }

        // Reuse the cached prefix; always re-run at least the last token to get its logits.
        let common = self
            .cached
            .iter()
            .zip(&tokens)
            .take_while(|(a, b)| a == b)
            .count();
        let keep = common.min(tokens.len() - 1);
        self.ctx
            .clear_kv_cache_seq(Some(0), Some(keep as u32), None)
            .map_err(|e| format!("kv cache: {e}"))?;
        self.cached.truncate(keep);

        let mut batch = LlamaBatch::new(N_CTX as usize, 1);
        let last = tokens.len() - 1;
        for (i, tok) in tokens.iter().enumerate().skip(keep) {
            batch
                .add(*tok, i as i32, &[0], i == last)
                .map_err(|e| format!("batch: {e}"))?;
        }
        if let Err(e) = self.ctx.decode(&mut batch) {
            self.reset();
            return Err(format!("decode: {e}"));
        }
        self.cached = tokens.clone();

        let mut sampler = LlamaSampler::greedy();
        let mut out_bytes: Vec<u8> = Vec::new();
        let mut logits_idx = batch.n_tokens() - 1;
        for pos in (tokens.len() as i32..).take(max_tokens as usize) {
            let tok = sampler.sample(&self.ctx, logits_idx);
            if vocab.is_eog(tok) {
                break;
            }
            let piece = vocab.token_to_piece(tok, false, None);
            if piece.contains(&b'\n') {
                // Keep anything before the newline, then stop.
                out_bytes.extend(piece.split(|b| *b == b'\n').next().unwrap_or(&[]));
                break;
            }
            out_bytes.extend_from_slice(&piece);
            if enough(&String::from_utf8_lossy(&out_bytes), max_words) {
                break;
            }
            batch.clear();
            batch
                .add(tok, pos, &[0], true)
                .map_err(|e| format!("batch: {e}"))?;
            if let Err(e) = self.ctx.decode(&mut batch) {
                self.reset();
                return Err(format!("decode: {e}"));
            }
            logits_idx = batch.n_tokens() - 1;
        }

        // Drop the generated tokens so the cache holds only the prompt.
        let _ = self
            .ctx
            .clear_kv_cache_seq(Some(0), Some(tokens.len() as u32), None);
        Ok(String::from_utf8_lossy(&out_bytes).into_owned())
    }

    fn reset(&mut self) {
        self.ctx.clear_kv_cache();
        self.cached.clear();
    }
}
