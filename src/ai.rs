//! AI provider configuration and transcript summarization.
//!
//! Supports Ollama's native API and any OpenAI-compatible server
//! (llama.cpp, LM Studio, vLLM, OpenAI, ...), configured in
//! `~/.config/ytrs/ai.toml` or through `YTRS_AI_*` environment variables.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tracing::{debug, warn};

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AiProvider {
    #[default]
    Ollama,
    #[serde(
        alias = "llama.cpp",
        alias = "llamacpp",
        alias = "lmstudio",
        alias = "vllm",
        alias = "openai-compatible",
        alias = "openai_compatible"
    )]
    OpenAi,
}

impl AiProvider {
    fn default_base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434",
            Self::OpenAi => "http://localhost:8080/v1",
        }
    }

    fn from_env(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "ollama" => Some(Self::Ollama),
            "openai" | "llama.cpp" | "llamacpp" | "lmstudio" | "vllm"
            | "openai-compatible" | "openai_compatible" => Some(Self::OpenAi),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct AiFile {
    provider: Option<AiProvider>,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    timeout_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct AiConfig {
    provider: AiProvider,
    base_url: String,
    model: Option<String>,
    api_key: Option<String>,
    timeout: Duration,
}

impl AiConfig {
    pub(crate) fn load() -> Self {
        let path = crate::config::ytrs_config_dir().join("ai.toml");
        let file = match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<AiFile>(&text) {
                Ok(file) => file,
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "ai: invalid config, using defaults");
                    AiFile::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => AiFile::default(),
            Err(e) => {
                warn!(path = %path.display(), error = %e, "ai: could not read config");
                AiFile::default()
            }
        };

        let env = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let provider = env("YTRS_AI_PROVIDER")
            .and_then(|value| AiProvider::from_env(&value))
            .or(file.provider)
            .unwrap_or_default();
        let base_url = env("YTRS_AI_BASE_URL")
            .or(file.base_url)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| provider.default_base_url().to_string());
        let timeout_secs = env("YTRS_AI_TIMEOUT")
            .and_then(|value| value.parse().ok())
            .or(file.timeout_secs)
            .unwrap_or(300);

        Self {
            provider,
            base_url: base_url.trim_end_matches('/').to_string(),
            model: env("YTRS_AI_MODEL").or(file.model),
            api_key: env("YTRS_AI_API_KEY").or(file.api_key),
            timeout: Duration::from_secs(timeout_secs.max(1)),
        }
    }

    fn client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .context("Could not create AI HTTP client")
    }
}

/// List available models, falling back to the configured model when the
/// server does not expose a model list.
pub(crate) async fn list_models() -> Result<Vec<String>> {
    let config = AiConfig::load();
    match list_models_for(&config).await {
        Ok(models) if !models.is_empty() => Ok(models),
        Ok(_) => configured_model_or_error(&config),
        Err(e) => {
            if let Some(model) = config.model.clone() {
                warn!(error = %e, "ai: model list unavailable, using configured model");
                Ok(vec![model])
            } else {
                Err(e)
            }
        }
    }
}

fn configured_model_or_error(config: &AiConfig) -> Result<Vec<String>> {
    match config.model.clone() {
        Some(model) => Ok(vec![model]),
        None => bail!(
            "No models available at {}; set `model` in ai.toml or YTRS_AI_MODEL",
            config.base_url
        ),
    }
}

async fn list_models_for(config: &AiConfig) -> Result<Vec<String>> {
    let url = match config.provider {
        AiProvider::Ollama => format!("{}/api/tags", config.base_url),
        AiProvider::OpenAi => format!("{}/models", config.base_url),
    };
    let mut request = config.client()?.get(&url);
    if let Some(key) = config.api_key.as_deref() {
        request = request.bearer_auth(key);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("Could not list AI models from {url}"))?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        bail!("Could not list AI models from {url}: {status}: {body}");
    }
    let value: Value = serde_json::from_str(&body)
        .with_context(|| format!("Invalid model list from {url}"))?;
    let models = match config.provider {
        AiProvider::Ollama => value["models"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        item["name"].as_str().or_else(|| item["model"].as_str())
                    })
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        AiProvider::OpenAi => value["data"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["id"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    };
    Ok(models)
}

/// Summarize text with the configured model, or the first available model.
pub(crate) async fn summarize(prompt: &str) -> Result<(String, String)> {
    let config = AiConfig::load();
    let model = match config.model.clone() {
        Some(model) => model,
        None => list_models_for(&config)
            .await
            .context("Could not find an AI model")?
            .into_iter()
            .next()
            .context("No AI models available")?,
    };
    generate(&config, &model, prompt).await
}

/// Summarize text with a specific model.
pub(crate) async fn summarize_with_model(
    prompt: &str,
    model: &str,
) -> Result<(String, String)> {
    let config = AiConfig::load();
    generate(&config, model, prompt).await
}

async fn generate(config: &AiConfig, model: &str, prompt: &str) -> Result<(String, String)> {
    let (url, body) = match config.provider {
        AiProvider::Ollama => (
            format!("{}/api/generate", config.base_url),
            json!({ "model": model, "prompt": prompt, "stream": false }),
        ),
        AiProvider::OpenAi => (
            format!("{}/chat/completions", config.base_url),
            json!({
                "model": model,
                "messages": [{ "role": "user", "content": prompt }],
                "stream": false
            }),
        ),
    };
    debug!(?config.provider, model, %url, "ai: generating summary");
    let mut request = config.client()?.post(&url).json(&body);
    if let Some(key) = config.api_key.as_deref() {
        request = request.bearer_auth(key);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("AI request to {url} failed"))?;
    let status = response.status();
    let response_body = response.text().await?;
    if !status.is_success() {
        bail!("AI request to {url} failed: {status}: {response_body}");
    }
    let value: Value = serde_json::from_str(&response_body)
        .with_context(|| format!("Invalid AI response from {url}"))?;
    let text = match config.provider {
        AiProvider::Ollama => value["response"].as_str(),
        AiProvider::OpenAi => value["choices"]
            .as_array()
            .and_then(|choices| choices.first())
            .and_then(|choice| {
                choice["message"]["content"]
                    .as_str()
                    .or_else(|| choice["text"].as_str())
            }),
    }
    .context("AI response did not contain any text")?;
    let returned_model = value["model"].as_str().unwrap_or(model).to_string();
    Ok((returned_model, text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_aliases_and_default_base_urls() {
        assert_eq!(AiProvider::from_env("llama.cpp"), Some(AiProvider::OpenAi));
        assert_eq!(AiProvider::from_env("OLLAMA"), Some(AiProvider::Ollama));
        assert_eq!(AiProvider::from_env("nope"), None);
        assert_eq!(
            AiProvider::OpenAi.default_base_url(),
            "http://localhost:8080/v1"
        );
    }

    #[test]
    fn config_accepts_llama_cpp_provider_alias() {
        let file: AiFile = toml::from_str(
            r#"
provider = "llama.cpp"
base_url = "http://localhost:8080/v1"
model = "local"
"#,
        )
        .unwrap();
        assert_eq!(file.provider, Some(AiProvider::OpenAi));
        assert_eq!(file.model.as_deref(), Some("local"));
    }
}
