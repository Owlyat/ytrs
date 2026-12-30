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


Transcript summaries work with [Ollama](https://ollama.com/) or any OpenAI-compatible AI server (llama.cpp, LM Studio, vLLM, ...). Run the interactive setup:
```
ytrs --ai-setup
```
It asks for the provider, endpoint, and model, then writes `~/.config/ytrs/ai.toml`:
```toml
provider = "openai"                  # or "ollama"
base_url = "http://localhost:8080/v1"
model = "your-model"
server = "llama.cpp"                 # set by --ai-setup; enables CLI fallback
# api_key = ""
# timeout_secs = 300
```
For Ollama, `provider = "ollama"` and the default `base_url = "http://localhost:11434"` are used when omitted. Environment variables `YTRS_AI_PROVIDER`, `YTRS_AI_BASE_URL`, `YTRS_AI_MODEL`, `YTRS_AI_API_KEY`, and `YTRS_AI_TIMEOUT` override the file.

When the provider server is unreachable, setup falls back to local listings: `ollama list` for Ollama, `llama cli -cl` for llama.cpp, and the Hugging Face cache (`hf cache list` or `huggingface-cli scan-cache`) for vLLM.

For a local backend (`server = "ollama"`, `"llama.cpp"`, or `"vllm"`), ytrs starts `ollama serve` or `vllm serve` on demand when the API is unreachable. llama.cpp is different: if its HTTP server is unavailable, ytrs runs `llama cli` directly for that request and reads the response from a temporary output file; no llama.cpp server is started. Only `localhost`, `127.0.0.1`, and `::1` endpoints are eligible; started servers are left running after ytrs exits.

### Local files
Artwork comes from the file's tags, then an image with the same name, then `cover`/`folder`/`front`/`album` (`.jpg`, `.png`, `.webp`) in the same folder. Without any, a spectrum analyser is shown instead.

If artwork does not display, try `ytrs player --img-protocol halfblocks` (also `sixel`, `kitty`, `iterm2`).

### AI playlists
Open the play queue with `Shift+P`, then press `a`. Enter a genre or vibe and the number of entries (1-50). The configured AI server proposes searches, picks matching results, and appends them to the queue; partial results can be topped up by pressing `Enter` again. This uses the same `ai.toml` configuration as transcript summaries. If the model returns invalid JSON, ytrs falls back to the search results for that round and shows a warning.

### Installation
To run the app you can clone the repo and:
```
cargo build --release
```
You can also use:
```
cargo install ytrs
```
