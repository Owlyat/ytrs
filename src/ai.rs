//! AI provider configuration and transcript summarization.
//!
//! Supports Ollama's native API and any OpenAI-compatible server
//! (llama.cpp, LM Studio, vLLM, OpenAI, ...), configured in
//! `~/.config/ytrs/ai.toml` or through `YTRS_AI_*` environment variables.

#[cfg(test)]
#[path = "../test/ai_test.rs"]
mod tests;

use anyhow::{Context, Result, bail};
use inquire::{Select, Text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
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
            "openai" | "llama.cpp" | "llamacpp" | "lmstudio" | "vllm" | "openai-compatible"
            | "openai_compatible" => Some(Self::OpenAi),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
enum ServerKind {
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "llama.cpp", alias = "llamacpp")]
    LlamaCpp,
    #[serde(rename = "vllm")]
    Vllm,
}

impl ServerKind {
    fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::LlamaCpp => "llama.cpp",
            Self::Vllm => "vLLM",
        }
    }
}

fn infer_server(provider: AiProvider, model: Option<&str>) -> Option<ServerKind> {
    match provider {
        AiProvider::Ollama => Some(ServerKind::Ollama),
        AiProvider::OpenAi => model
            .is_some_and(|model| model.to_ascii_lowercase().contains("gguf"))
            .then_some(ServerKind::LlamaCpp),
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct AiFile {
    provider: Option<AiProvider>,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    timeout_secs: Option<u64>,
    server: Option<ServerKind>,
}

#[derive(Debug, Clone)]
pub(crate) struct AiConfig {
    provider: AiProvider,
    base_url: String,
    model: Option<String>,
    api_key: Option<String>,
    timeout: Duration,
    server: Option<ServerKind>,
}

impl AiConfig {
    pub(crate) fn load() -> Self {
        let file = read_file();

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
        let model = env("YTRS_AI_MODEL").or(file.model);
        let server = file
            .server
            .or_else(|| infer_server(provider, model.as_deref()));

        Self {
            provider,
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
            api_key: env("YTRS_AI_API_KEY").or(file.api_key),
            timeout: Duration::from_secs(timeout_secs.max(1)),
            server,
        }
    }

    fn client(&self) -> Result<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .context("Could not create AI HTTP client")
    }

    async fn send_json(&self, url: &str, body: &Value) -> Result<reqwest::Response> {
        let mut request = self.client()?.post(url).json(body);
        if let Some(key) = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            request = request.bearer_auth(key);
        }
        request
            .send()
            .await
            .with_context(|| format!("AI request to {url} failed"))
    }
}

fn config_path() -> PathBuf {
    crate::config::ytrs_config_dir().join("ai.toml")
}

fn read_file() -> AiFile {
    let path = config_path();
    match std::fs::read_to_string(&path) {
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
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupProvider {
    Ollama,
    LlamaCpp,
    Vllm,
    Other,
}

impl SetupProvider {
    fn labels() -> Vec<&'static str> {
        vec!["Ollama", "llama.cpp", "vLLM", "Other (OpenAI-compatible)"]
    }

    fn from_label(label: &str) -> Self {
        match label {
            "Ollama" => Self::Ollama,
            "llama.cpp" => Self::LlamaCpp,
            "vLLM" => Self::Vllm,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::LlamaCpp => "llama.cpp",
            Self::Vllm => "vLLM",
            Self::Other => "Other (OpenAI-compatible)",
        }
    }

    fn provider(self) -> AiProvider {
        match self {
            Self::Ollama => AiProvider::Ollama,
            Self::LlamaCpp | Self::Vllm | Self::Other => AiProvider::OpenAi,
        }
    }

    fn server_kind(self) -> Option<ServerKind> {
        match self {
            Self::Ollama => Some(ServerKind::Ollama),
            Self::LlamaCpp => Some(ServerKind::LlamaCpp),
            Self::Vllm => Some(ServerKind::Vllm),
            Self::Other => None,
        }
    }

    fn default_base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434",
            Self::LlamaCpp => "http://localhost:8080/v1",
            Self::Vllm => "http://localhost:8000/v1",
            Self::Other => "http://localhost:8000/v1",
        }
    }

    fn url_help(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama root URL (without /api)",
            Self::LlamaCpp | Self::Vllm | Self::Other => {
                "OpenAI-compatible base URL (usually ends with /v1)"
            }
        }
    }

    fn needs_api_key(self) -> bool {
        matches!(self, Self::Other)
    }
}

fn prompt_error(error: inquire::InquireError) -> anyhow::Error {
    anyhow::anyhow!("AI setup cancelled: {error}")
}

/// Interactively configure the AI provider, endpoint, and model, then write
/// the result to `~/.config/ytrs/ai.toml`.
pub(crate) async fn setup() -> Result<()> {
    let mut file = read_file();
    let selected = Select::new("AI provider:", SetupProvider::labels())
        .prompt()
        .map_err(prompt_error)?;
    let setup = SetupProvider::from_label(selected);

    let base_url = Text::new("Base URL:")
        .with_default(setup.default_base_url())
        .with_help_message(setup.url_help())
        .prompt()
        .map_err(prompt_error)?;
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    if base_url.is_empty() {
        bail!("Base URL cannot be empty");
    }

    let mut api_key = file.api_key.clone().filter(|key| !key.trim().is_empty());
    if setup.needs_api_key() {
        let existing = api_key.clone().unwrap_or_default();
        let mut prompt = Text::new("API key (optional):");
        if !existing.is_empty() {
            prompt = prompt.with_default(&existing);
        }
        let key = prompt.prompt().map_err(prompt_error)?;
        api_key = (!key.trim().is_empty()).then(|| key.trim().to_string());
    }

    let config = AiConfig {
        provider: setup.provider(),
        base_url: base_url.clone(),
        model: None,
        api_key: api_key.clone(),
        timeout: Duration::from_secs(file.timeout_secs.unwrap_or(300).max(1)),
        server: setup.server_kind(),
    };
    let model = choose_model(&config, file.model.as_deref(), setup).await?;

    file.provider = Some(config.provider);
    file.base_url = Some(base_url);
    file.model = Some(model.clone());
    file.api_key = api_key;
    file.server = setup.server_kind();

    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Could not create {}", parent.display()))?;
    }
    let text = toml::to_string_pretty(&file).context("Could not serialize AI config")?;
    std::fs::write(&path, text).with_context(|| format!("Could not write {}", path.display()))?;
    println!("AI config saved to {}", path.display());
    println!("Provider: {} | Model: {model}", setup.label());
    Ok(())
}

async fn choose_model(
    config: &AiConfig,
    previous: Option<&str>,
    setup: SetupProvider,
) -> Result<String> {
    let mut unreachable = false;
    match list_models_for(config).await {
        Ok(models) if !models.is_empty() => return select_model(models, previous),
        Ok(_) => println!("The provider returned no models."),
        Err(e) => {
            unreachable = is_connect_error(&e);
            println!("Could not fetch models: {e:#}");
        }
    }

    if unreachable && setup == SetupProvider::Ollama {
        println!("Starting Ollama server...");
        match ensure_server(config).await {
            Ok(()) => match list_models_for(config).await {
                Ok(models) if !models.is_empty() => {
                    println!("Ollama is ready.");
                    return select_model(models, previous);
                }
                Ok(_) => println!("Ollama returned no models."),
                Err(e) => println!("Could not fetch models after starting Ollama: {e:#}"),
            },
            Err(e) => println!("Could not start Ollama: {e:#}"),
        }
    }

    let local_models = match setup {
        SetupProvider::Ollama => Some(("`ollama list`", ollama_models().await)),
        SetupProvider::LlamaCpp => Some(("`llama cli -cl`", llama_cpp_models().await)),
        SetupProvider::Vllm => Some(("the Hugging Face cache", vllm_models().await)),
        SetupProvider::Other => None,
    };
    if let Some((source, models)) = local_models {
        match models {
            Ok(models) if !models.is_empty() => {
                println!("Using cached models from {source}.");
                let model = select_model(models, previous)?;
                if unreachable {
                    start_after_selection(config, setup, &model).await;
                }
                return Ok(model);
            }
            Ok(_) => println!("{source} reported no cached models."),
            Err(e) => println!("Could not list models from {source}: {e:#}"),
        }
    }

    println!("Enter one manually.");
    let model = prompt_model(previous)?;
    if unreachable {
        start_after_selection(config, setup, &model).await;
    }
    Ok(model)
}

async fn start_after_selection(config: &AiConfig, setup: SetupProvider, model: &str) {
    let Some(kind) = setup.server_kind() else {
        return;
    };
    if kind == ServerKind::LlamaCpp {
        println!("llama.cpp will run via `llama cli` when its server is unavailable.");
        return;
    }
    let mut server_config = config.clone();
    server_config.model = Some(model.to_string());
    println!("Starting {} server with {model}...", setup.label());
    match ensure_server(&server_config).await {
        Ok(()) => println!("{} server is ready.", setup.label()),
        Err(e) => println!("Could not start {} server: {e:#}", setup.label()),
    }
}

static SERVER_PROCESS: OnceLock<Mutex<Option<Child>>> = OnceLock::new();

fn server_process() -> &'static Mutex<Option<Child>> {
    SERVER_PROCESS.get_or_init(|| Mutex::new(None))
}

fn is_connect_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_connect)
    })
}

fn local_endpoint(base_url: &str) -> Result<(String, u16)> {
    let url =
        reqwest::Url::parse(base_url).with_context(|| format!("Invalid AI base URL {base_url}"))?;
    let host = url
        .host_str()
        .context("AI base URL does not contain a host")?
        .to_string();
    if !matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1") {
        bail!(
            "Refusing to start an AI server for non-local base URL {base_url}; start it manually"
        );
    }
    let port = url
        .port_or_known_default()
        .context("AI base URL does not contain a port")?;
    Ok((host, port))
}

fn bind_address(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn server_program(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Ollama => "ollama",
        ServerKind::LlamaCpp => "llama",
        ServerKind::Vllm => "vllm",
    }
}

fn is_local_model(model: &str) -> bool {
    Path::new(model).exists() || model.to_ascii_lowercase().ends_with(".gguf")
}

fn server_command(kind: ServerKind, config: &AiConfig, host: &str, port: u16) -> Result<Command> {
    let mut command = Command::new(server_program(kind));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    match kind {
        ServerKind::Ollama => {
            command.arg("serve");
            command.env("OLLAMA_HOST", bind_address(host, port));
        }
        ServerKind::LlamaCpp => {
            bail!("llama.cpp runs directly through `llama cli`; no server is started");
        }
        ServerKind::Vllm => {
            let model = config.model.as_deref().context(
                "No vLLM model configured; select one with --ai-setup before starting it",
            )?;
            command
                .args(["serve", model, "--host", host, "--port"])
                .arg(port.to_string());
        }
    }

    Ok(command)
}

async fn probe_models(config: &AiConfig) -> Result<()> {
    let mut probe = config.clone();
    probe.timeout = Duration::from_secs(2);
    list_models_for(&probe).await.map(|_| ())
}

async fn wait_until_ready(config: &AiConfig, child: &mut Child, kind: ServerKind) -> Result<()> {
    let timeout_secs = if kind == ServerKind::Ollama { 60 } else { 300 };
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if probe_models(config).await.is_ok() {
            info!(server = kind.label(), url = %config.base_url, "ai: server is ready");
            return Ok(());
        }
        if let Some(status) = child
            .try_wait()
            .context("Could not check the AI server process")?
        {
            bail!(
                "{} server exited before becoming ready: {status}",
                kind.label()
            );
        }
        if Instant::now() >= deadline {
            bail!(
                "{} server did not become ready at {} within {timeout_secs}s",
                kind.label(),
                config.base_url
            );
        }
        sleep(Duration::from_millis(500)).await;
    }
}

/// Probe the configured endpoint and, when it is a local managed backend,
/// start the matching CLI and wait for it to accept requests.
async fn ensure_server(config: &AiConfig) -> Result<()> {
    let Some(kind) = config.server else {
        bail!("Automatic server startup is not configured; rerun --ai-setup");
    };
    if kind == ServerKind::LlamaCpp {
        bail!("llama.cpp runs directly through `llama cli`; no server is started");
    }
    if probe_models(config).await.is_ok() {
        return Ok(());
    }

    let (host, port) = local_endpoint(&config.base_url)?;
    let slot = server_process();
    let mut process = slot.lock().await;
    if probe_models(config).await.is_ok() {
        return Ok(());
    }

    if let Some(child) = process.as_mut() {
        match child
            .try_wait()
            .context("Could not check the AI server process")?
        {
            None => return wait_until_ready(config, child, kind).await,
            Some(status) => warn!(%status, "ai: previous server process exited"),
        }
    }

    *process = None;
    let mut command = server_command(kind, config, &host, port)?;
    info!(server = kind.label(), %host, port, "ai: starting local server");
    let child = command.spawn().with_context(|| {
        format!(
            "Could not start {} with `{}`; install it or start it manually",
            kind.label(),
            server_program(kind)
        )
    })?;
    *process = Some(child);
    let child = process.as_mut().expect("server process was just set");
    wait_until_ready(config, child, kind).await
}

fn temp_ai_path(extension: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "ytrs-ai-{}-{nanos}-{count}.{extension}",
        std::process::id()
    ))
}

async fn generate_with_llama_cli(
    config: &AiConfig,
    model: &str,
    prompt: &str,
) -> Result<(String, String)> {
    let prompt = prompt.replace("\r\n", "\n");
    let prompt = prompt.trim_end_matches('\n');
    if prompt.trim().is_empty() {
        bail!("Cannot run llama.cpp with an empty prompt");
    }

    let prompt_path = temp_ai_path("prompt.txt");
    let output_path = temp_ai_path("output.txt");
    std::fs::write(&prompt_path, prompt)
        .with_context(|| format!("Could not write {}", prompt_path.display()))?;

    let result = run_llama_cli(config, model, &prompt_path, &output_path).await;
    let _ = std::fs::remove_file(&prompt_path);
    let _ = std::fs::remove_file(&output_path);
    result.map(|text| (model.to_string(), text))
}

async fn run_llama_cli(
    config: &AiConfig,
    model: &str,
    prompt_path: &Path,
    output_path: &Path,
) -> Result<String> {
    let mut last_error = None;

    for (program, subcommand) in [("llama", true), ("llama-cli", false)] {
        let mut command = Command::new(program);
        if subcommand {
            command.arg("cli");
        }
        command.arg(if is_local_model(model) { "-m" } else { "-hf" });
        command.arg(model);
        command
            .arg("-f")
            .arg(prompt_path)
            .args(["-st", "-o"])
            .arg(output_path)
            .stdin(Stdio::null())
            .kill_on_drop(true);

        let output = match tokio::time::timeout(config.timeout, command.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                last_error = Some(anyhow::anyhow!("could not run `{program}`: {e}"));
                continue;
            }
            Ok(Err(e)) => {
                last_error = Some(anyhow::anyhow!("could not run `{program}`: {e}"));
                break;
            }
            Err(_) => {
                last_error = Some(anyhow::anyhow!(
                    "`{program}` timed out after {}s",
                    config.timeout.as_secs()
                ));
                break;
            }
        };

        if output.status.success() {
            let raw = std::fs::read_to_string(output_path).with_context(|| {
                format!(
                    "`{program}` did not produce an output file at {}",
                    output_path.display()
                )
            })?;
            return parse_llama_cli_output(&raw);
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        last_error = Some(anyhow::anyhow!(
            "`{program}` failed ({}): {detail}",
            output.status
        ));
        break;
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no llama.cpp CLI found")))
}

fn parse_llama_cli_output(output: &str) -> Result<String> {
    let output = output.replace("\r\n", "\n");
    let marker = "\n\nAssistant:\n";
    let Some(start) = output.find(marker).or_else(|| output.find("Assistant:\n")) else {
        bail!(
            "llama cli output did not contain an Assistant response ({} chars, starts with {:?})",
            output.chars().count(),
            output.chars().take(300).collect::<String>()
        );
    };
    let response = output[start..].trim_start_matches('\n');
    let text = response
        .strip_prefix("Assistant:\n")
        .unwrap_or(response)
        .trim();
    if text.is_empty() {
        bail!("llama cli returned an empty response");
    }
    Ok(text.to_string())
}

fn select_model(models: Vec<String>, previous: Option<&str>) -> Result<String> {
    let start = previous
        .and_then(|previous| models.iter().position(|model| model == previous))
        .unwrap_or(0);
    Select::new("Model:", models)
        .with_starting_cursor(start)
        .prompt()
        .map_err(prompt_error)
}

/// Ask the llama.cpp launcher for models already present in its cache.
async fn llama_cpp_models() -> Result<Vec<String>> {
    run_model_list_command(
        &[("llama", &["cli", "-cl"]), ("llama-cli", &["-cl"])],
        parse_llama_cache,
    )
    .await
}

/// Ask the Ollama CLI for locally available models.
async fn ollama_models() -> Result<Vec<String>> {
    run_model_list_command(
        &[("ollama", &["list"]), ("ollama", &["ls"])],
        parse_ollama_list,
    )
    .await
}

/// vLLM has no model-list command; local models live in the Hugging Face cache.
async fn vllm_models() -> Result<Vec<String>> {
    run_model_list_command(
        &[
            ("hf", &["cache", "list", "-q", "-f", "type=model"]),
            ("huggingface-cli", &["scan-cache"]),
        ],
        parse_hf_cache,
    )
    .await
}

async fn run_model_list_command(
    attempts: &[(&str, &[&str])],
    parse: fn(&str) -> Vec<String>,
) -> Result<Vec<String>> {
    let mut last_error: Option<anyhow::Error> = None;

    for &(program, args) in attempts {
        let command = format!("{program} {}", args.join(" "));
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::process::Command::new(program).args(args).output(),
        )
        .await;
        match output {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                if output.status.success() {
                    return Ok(parse(&stdout));
                }
                last_error = Some(anyhow::anyhow!(
                    "`{command}` failed ({}): {}",
                    output.status,
                    stderr.trim()
                ));
            }
            Ok(Err(e)) => {
                last_error = Some(anyhow::anyhow!("could not run `{command}`: {e}"));
            }
            Err(_) => {
                last_error = Some(anyhow::anyhow!("`{command}` timed out"));
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no model-list command found")))
}

fn parse_llama_cache(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let (number, name) = line.trim().split_once(". ")?;
            number.parse::<usize>().ok()?;
            let name = name.trim();
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect()
}

fn parse_ollama_list(output: &str) -> Vec<String> {
    let mut models = Vec::new();
    for line in output.lines() {
        let name = line.split_whitespace().next().unwrap_or_default();
        if name.is_empty() || name.eq_ignore_ascii_case("name") {
            continue;
        }
        if !models.iter().any(|model| model == name) {
            models.push(name.to_string());
        }
    }
    models
}

fn parse_hf_cache(output: &str) -> Vec<String> {
    let mut models = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((id, repo_type)) = hf_cache_line(line) else {
            continue;
        };
        if repo_type.is_some_and(|repo_type| repo_type != "model") {
            continue;
        }
        if !models.iter().any(|model| model == id) {
            models.push(id.to_string());
        }
    }
    models
}

fn hf_cache_line(line: &str) -> Option<(&str, Option<&str>)> {
    if let Some(id) = line.strip_prefix("model/") {
        return (!id.is_empty()).then_some((id, None));
    }
    if line.starts_with("dataset/") || line.starts_with("space/") {
        return None;
    }
    let mut parts = line.split_whitespace();
    let id = parts.next()?;
    if id == "REPO" || id == "Found" || id == "Done" || id == "Scanned" || id == "Got" {
        return None;
    }
    Some((id, parts.next()))
}

fn prompt_model(previous: Option<&str>) -> Result<String> {
    let mut prompt = Text::new("Model name:");
    if let Some(previous) = previous.filter(|model| !model.trim().is_empty()) {
        prompt = prompt.with_default(previous);
    }
    let model = prompt.prompt().map_err(prompt_error)?.trim().to_string();
    if model.is_empty() {
        bail!("Model name cannot be empty");
    }
    Ok(model)
}

/// List available models, falling back to the configured model when the
/// server does not expose a model list.
pub(crate) async fn list_models() -> Result<Vec<String>> {
    let config = AiConfig::load();
    match list_models_or_start(&config).await {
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

async fn list_models_or_start(config: &AiConfig) -> Result<Vec<String>> {
    match list_models_for(config).await {
        Err(e) if is_connect_error(&e) => match config.server {
            Some(ServerKind::LlamaCpp) if local_endpoint(&config.base_url).is_ok() => {
                llama_cpp_models().await
            }
            Some(ServerKind::LlamaCpp) => Err(e),
            Some(_) => {
                info!(url = %config.base_url, "ai: server is not running, starting it");
                ensure_server(config)
                    .await
                    .context("AI server is not running and could not be started")?;
                list_models_for(config).await
            }
            None => Err(e),
        },
        result => result,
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
    let value: Value =
        serde_json::from_str(&body).with_context(|| format!("Invalid model list from {url}"))?;
    let models = match config.provider {
        AiProvider::Ollama => value["models"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["name"].as_str().or_else(|| item["model"].as_str()))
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

/// Generate text with the configured model, or the first available model.
pub(crate) async fn complete(prompt: &str) -> Result<(String, String)> {
    let config = AiConfig::load();
    let model = match config.model.clone() {
        Some(model) => model,
        None => list_models_or_start(&config)
            .await
            .context("Could not find an AI model")?
            .into_iter()
            .next()
            .context("No AI models available")?,
    };
    generate(&config, &model, prompt).await
}

/// Summarize text with the configured model, or the first available model.
pub(crate) async fn summarize(prompt: &str) -> Result<(String, String)> {
    complete(prompt).await
}

/// Summarize text with a specific model.
pub(crate) async fn summarize_with_model(prompt: &str, model: &str) -> Result<(String, String)> {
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
    let response = match config.send_json(&url, &body).await {
        Ok(response) => response,
        Err(e) if is_connect_error(&e) => match config.server {
            Some(ServerKind::LlamaCpp) if local_endpoint(&config.base_url).is_ok() => {
                info!(
                    model,
                    "ai: llama.cpp server unavailable, falling back to `llama cli`"
                );
                return generate_with_llama_cli(config, model, prompt).await;
            }
            Some(ServerKind::LlamaCpp) => return Err(e),
            Some(_) => {
                info!(url = %config.base_url, "ai: server is not running, starting it");
                ensure_server(config)
                    .await
                    .context("AI server is not running and could not be started")?;
                config.send_json(&url, &body).await?
            }
            None => return Err(e),
        },
        Err(e) => return Err(e),
    };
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
