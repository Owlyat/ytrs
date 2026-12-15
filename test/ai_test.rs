use super::*;

#[test]
fn parses_ollama_list() {
    let output = "\
NAME                ID              SIZE      MODIFIED
llama3.2:latest     a80c4f17acd5    2.0 GB    2 days ago
qwen2.5-coder:7b    2f4e8c1d9a7b    4.7 GB    1 week ago
";
    assert_eq!(
        parse_ollama_list(output),
        vec!["llama3.2:latest", "qwen2.5-coder:7b"]
    );
}

#[test]
fn parses_hf_cache_quiet_and_table() {
    assert_eq!(
        parse_hf_cache("org/model-a\nmodel/org/model-b\ndataset/org/data\n"),
        vec!["org/model-a", "org/model-b"]
    );
    let table = "\
REPO ID          REPO TYPE SIZE ON DISK
org/model-a      model     1.2G
org/data         dataset   2.0M
";
    assert_eq!(parse_hf_cache(table), vec!["org/model-a"]);
}

#[test]
fn parses_llama_cache_list() {
    let output = "\
number of models in cache: 2
   1. ggml-org/gemma-3-270m-it-qat-GGUF:Q4_0
   2. unsloth/Qwen3.8-27B-GGUF:IQ4_XS
";
    assert_eq!(
        parse_llama_cache(output),
        vec![
            "ggml-org/gemma-3-270m-it-qat-GGUF:Q4_0",
            "unsloth/Qwen3.8-27B-GGUF:IQ4_XS"
        ]
    );
}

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

#[test]
fn config_round_trips_server_kind() {
    let file: AiFile = toml::from_str(
        r#"
server = "llama.cpp"
"#,
    )
    .unwrap();
    assert_eq!(file.server, Some(ServerKind::LlamaCpp));

    let text = toml::to_string(&file).unwrap();
    assert!(text.contains("server = \"llama.cpp\""));
}

#[test]
fn infers_managed_server_from_existing_config() {
    assert_eq!(
        infer_server(AiProvider::Ollama, None),
        Some(ServerKind::Ollama)
    );
    assert_eq!(
        infer_server(AiProvider::OpenAi, Some("ggml-org/Qwen3.8-27B-GGUF:Q4_K_M")),
        Some(ServerKind::LlamaCpp)
    );
    assert_eq!(
        infer_server(AiProvider::OpenAi, Some("Qwen/Qwen3-0.6B")),
        None
    );
}

#[test]
fn parses_llama_cli_transcript() {
    let output = "User:\r\nFirst line.\r\nSecond line.\r\n\r\nAssistant:\r\nOK.\r\n\r\n";
    assert_eq!(parse_llama_cli_output(output).unwrap(), "OK.");
}

#[test]
fn parses_llama_cli_transcript_with_extra_newlines() {
    let output = "User:\nFirst line.\nSecond line.\n\n\nAssistant:\nOK.\n";
    assert_eq!(parse_llama_cli_output(output).unwrap(), "OK.");
}

#[test]
fn only_local_endpoints_are_auto_started() {
    assert_eq!(
        local_endpoint("http://localhost:8080/v1").unwrap(),
        ("localhost".to_string(), 8080)
    );
    assert_eq!(
        local_endpoint("http://127.0.0.1:11434").unwrap(),
        ("127.0.0.1".to_string(), 11434)
    );
    assert!(local_endpoint("https://api.example.com/v1").is_err());
}
