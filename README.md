# YTRS
### Requirement
[MPV](https://mpv.io/installation/) needs to be installed.
### Info
[yt-dlp](https://github.com/yt-dlp/yt-dlp) / [ffmpeg](https://ffmpeg.org/) automatically install:
- Path for Windows:
  - `%USERPROFILE%\.config\ytrs\libs`
  - `%USERPROFILE%\.config\ytrs\output`
- Path for linux/macos:
  - `Home\.config\ytrs\libs`
  - `Home\.config\ytrs\output`

You can provide a flag in the cli to install/download where you want.
Libraries:
```
ytrs -l <Path>
```
Download:
```
ytrs -o <Path>
```
(This will always append a output directory to the path)
For more help:
```
ytrs -h
```

To control the volume and playback using midi
```
ytrs player -m
```


Transcript summaries work with [Ollama](https://ollama.com/) or any OpenAI-compatible AI server (llama.cpp, LM Studio, vLLM, ...). Configure it in `~/.config/ytrs/ai.toml`:
```toml
provider = "openai"                  # or "ollama"
base_url = "http://localhost:8080/v1"
model = "your-model"
# api_key = ""
# timeout_secs = 300
```
For Ollama, `provider = "ollama"` and the default `base_url = "http://localhost:11434"` are used when omitted. Environment variables `YTRS_AI_PROVIDER`, `YTRS_AI_BASE_URL`, `YTRS_AI_MODEL`, `YTRS_AI_API_KEY`, and `YTRS_AI_TIMEOUT` override the file.

### Installation
To run the app you can clone the repo and:
```
cargo build --release
```
You can also use:
```
cargo install ytrs
```
