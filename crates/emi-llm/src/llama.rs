//! CPU-only embedded `llama-cpp-2` provider with GBNF grammar decoding and non-thinking guards.

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::json_schema_to_grammar;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use serde_json::Value;

use crate::traits::{ModelError, TurnModel};

const DEFAULT_LLAMA_MAX_TOKENS: u32 = 1024;
const DEFAULT_BATCH_CAP: u32 = 2048;
const BENCHMARK_PROMPT: &str = "Write a short sentence about desktop assistants.";

static LLAMA_BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();

fn global_backend() -> Result<&'static LlamaBackend, ModelError> {
    let entry = LLAMA_BACKEND.get_or_init(|| {
        let mut backend = LlamaBackend::init().map_err(|err| err.to_string())?;
        backend.void_logs();
        Ok(backend)
    });
    entry.as_ref().map_err(|err| ModelError::new(err.clone()))
}

/// CPU-only GGUF provider backed by embedded `llama-cpp-2`.
pub struct LlamaProvider {
    backend: &'static LlamaBackend,
    model: LlamaModel,
    n_ctx: u32,
    chat_template: Option<LlamaChatTemplate>,
    n_threads: i32,
}

impl LlamaProvider {
    /// Loads a local `.gguf` model on CPU only (`n_gpu_layers = 0`).
    pub fn load(model_path: &Path, n_ctx: u32) -> Result<Self, ModelError> {
        if n_ctx == 0 {
            return Err(ModelError::new("llama context size n_ctx must be > 0"));
        }
        if !model_path.exists() {
            return Err(ModelError::new(format!(
                "GGUF model file not found: {}",
                model_path.display()
            )));
        }

        let backend = global_backend()?;
        let params = LlamaModelParams::default().with_n_gpu_layers(0);
        let model = LlamaModel::load_from_file(backend, model_path, &params)
            .map_err(|err| ModelError::new(format!("failed to load GGUF model: {err}")))?;
        let chat_template = model.chat_template(None).ok();
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, i32::MAX as usize) as i32;

        Ok(Self {
            backend,
            model,
            n_ctx,
            chat_template,
            n_threads,
        })
    }

    /// Compiles a Draft-07 JSON Schema string into a `llama.cpp` GBNF grammar string.
    pub fn compile_grammar(schema_json: &str) -> Result<String, ModelError> {
        json_schema_to_grammar(schema_json)
            .map_err(|err| ModelError::new(format!("failed to compile JSON schema to GBNF: {err}")))
    }

    /// Measures greedy generation throughput (tokens/second) using a short fixed prompt.
    pub fn measure_tps(&mut self, max_tokens: u32) -> Result<f32, ModelError> {
        let cap = max_tokens.max(1);
        let (_, generated, elapsed) = self.generate_tokens(BENCHMARK_PROMPT, cap, None)?;
        let secs = elapsed.as_secs_f32();
        if generated == 0 || secs <= 0.0 {
            return Err(ModelError::new(
                "unable to compute tokens/sec: no tokens generated",
            ));
        }
        Ok(generated as f32 / secs)
    }

    fn format_prompt(&self, system: &str, user: &str) -> Result<String, ModelError> {
        let tmpl_text = self
            .chat_template
            .as_ref()
            .and_then(|t| t.to_str().ok())
            .unwrap_or("");
        let guarded_user = apply_no_think_guard(tmpl_text, user);

        let rendered = if let Some(tmpl) = &self.chat_template {
            let sys_msg = LlamaChatMessage::new("system".to_string(), system.to_string())
                .map_err(|err| ModelError::new(format!("invalid system message: {err}")))?;
            let user_msg = LlamaChatMessage::new("user".to_string(), guarded_user.clone())
                .map_err(|err| ModelError::new(format!("invalid user message: {err}")))?;
            self.model
                .apply_chat_template(tmpl, &[sys_msg, user_msg], true)
                .ok()
        } else {
            None
        };

        let prompt = rendered.unwrap_or_else(|| {
            format!(
                "<|im_start|>system\n{system}\n<|im_end|>\n\
                 <|im_start|>user\n{guarded_user}\n<|im_end|>\n\
                 <|im_start|>assistant\n"
            )
        });

        Ok(close_unclosed_think_prefix(prompt))
    }

    fn generate_tokens(
        &self,
        prompt: &str,
        max_tokens: u32,
        grammar: Option<&str>,
    ) -> Result<(String, u32, Duration), ModelError> {
        let n_batch = self.n_ctx.min(DEFAULT_BATCH_CAP);
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(self.n_ctx))
            .with_n_batch(n_batch)
            .with_n_threads(self.n_threads)
            .with_n_threads_batch(self.n_threads);

        let mut ctx = self
            .model
            .new_context(self.backend, ctx_params)
            .map_err(|err| ModelError::new(format!("failed to create llama context: {err}")))?;

        let vocab = self.model.vocab();
        let mut prompt_tokens = vocab.tokenize(prompt.as_bytes(), true, true);
        dedup_leading_bos(&mut prompt_tokens, vocab.bos(), vocab.should_add_bos());
        if prompt_tokens.is_empty() {
            return Err(ModelError::new("tokenized prompt is empty"));
        }
        if prompt_tokens.len() >= self.n_ctx as usize {
            return Err(ModelError::new(format!(
                "prompt ({} tokens) exceeds context window ({})",
                prompt_tokens.len(),
                self.n_ctx
            )));
        }

        let mut batch = LlamaBatch::new(n_batch as usize, 1);
        let mut pos = 0i32;
        for chunk in prompt_tokens.chunks(n_batch as usize) {
            batch.clear();
            for (idx, token) in chunk.iter().enumerate() {
                let global_idx = pos as usize + idx;
                let is_last_prompt_token = global_idx + 1 == prompt_tokens.len();
                batch
                    .add(*token, global_idx as i32, &[0], is_last_prompt_token)
                    .map_err(|err| ModelError::new(format!("batch add failed: {err}")))?;
            }
            ctx.decode(&mut batch)
                .map_err(|err| ModelError::new(format!("prompt decode failed: {err}")))?;
            pos += chunk.len() as i32;
        }

        // Workaround for llama-cpp-rs#1007: keep grammar sampler standalone and apply it
        // directly to LlamaTokenDataArray instead of chaining inside LlamaSampler::sample().
        let mut grammar_sampler =
            match grammar {
                Some(gbnf) => Some(LlamaSampler::grammar(&self.model, gbnf, "root").map_err(
                    |err| ModelError::new(format!("failed to init GBNF sampler: {err}")),
                )?),
                None => None,
            };
        let mut picker =
            LlamaSampler::chain_simple([LlamaSampler::temp(0.1), LlamaSampler::greedy()]);

        let remaining_ctx = self.n_ctx.saturating_sub(prompt_tokens.len() as u32);
        let token_limit = max_tokens.min(remaining_ctx);

        let mut output_bytes = Vec::new();
        let mut generated = 0u32;
        let started = Instant::now();

        while generated < token_limit {
            let mut candidates = ctx.token_data_array();
            if let Some(gs) = grammar_sampler.as_mut() {
                gs.apply(&mut candidates);
            }
            picker.apply(&mut candidates);
            let token = candidates
                .selected_token()
                .ok_or_else(|| ModelError::new("sampler did not select a token"))?;
            if let Some(gs) = grammar_sampler.as_mut() {
                gs.accept(token);
            }

            if vocab.is_eog(token) {
                break;
            }

            vocab.token_to_piece_into(token, &mut output_bytes, false, None);
            generated += 1;

            if generated >= token_limit {
                break;
            }

            batch.clear();
            batch
                .add(token, pos, &[0], true)
                .map_err(|err| ModelError::new(format!("batch add failed: {err}")))?;
            ctx.decode(&mut batch)
                .map_err(|err| ModelError::new(format!("token decode failed: {err}")))?;
            pos += 1;
        }

        let elapsed = started.elapsed();
        let text = String::from_utf8_lossy(&output_bytes).into_owned();
        Ok((text, generated, elapsed))
    }
}

impl TurnModel for LlamaProvider {
    fn complete(&mut self, system: &str, user: &str, schema: &Value) -> Result<String, ModelError> {
        let schema_json = serde_json::to_string(schema)
            .map_err(|err| ModelError::new(format!("schema serialize failed: {err}")))?;
        let grammar = Self::compile_grammar(&schema_json)?;
        let prompt = self.format_prompt(system, user)?;
        let (text, _, _) =
            self.generate_tokens(&prompt, DEFAULT_LLAMA_MAX_TOKENS, Some(&grammar))?;
        Ok(text)
    }
}

fn template_supports_thinking(template: &str) -> bool {
    let lower = template.to_ascii_lowercase();
    lower.contains("enable_thinking") || lower.contains("<think>")
}

fn apply_no_think_guard(template: &str, user: &str) -> String {
    // llama.cpp's C chat template renderer ignores Jinja kwargs like enable_thinking=false,
    // so append /no_think for hybrid reasoning templates.
    if template_supports_thinking(template) && !user.contains("/no_think") {
        format!("{user}\n/no_think")
    } else {
        user.to_string()
    }
}

fn dedup_leading_bos<T: PartialEq>(tokens: &mut Vec<T>, bos: T, should_add_bos: bool) {
    if should_add_bos && tokens.len() >= 2 && tokens[0] == bos && tokens[1] == bos {
        tokens.remove(0);
    }
}

fn close_unclosed_think_prefix(mut prompt: String) -> String {
    if prompt.trim_end().ends_with("<think>") {
        if !prompt.ends_with('\n') {
            prompt.push('\n');
        }
        prompt.push_str("</think>\n");
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::dedup_leading_bos;

    #[test]
    fn dedup_leading_bos_handles_double_single_non_bos_and_disabled() {
        let mut double_bos = vec![1, 1, 2, 3];
        dedup_leading_bos(&mut double_bos, 1, true);
        assert_eq!(double_bos, vec![1, 2, 3]);

        let mut single_bos = vec![1, 2, 3];
        dedup_leading_bos(&mut single_bos, 1, true);
        assert_eq!(single_bos, vec![1, 2, 3]);

        let mut non_bos = vec![5, 5, 2];
        dedup_leading_bos(&mut non_bos, 1, true);
        assert_eq!(non_bos, vec![5, 5, 2]);

        let mut disabled = vec![1, 1, 2];
        dedup_leading_bos(&mut disabled, 1, false);
        assert_eq!(disabled, vec![1, 1, 2]);
    }
}
