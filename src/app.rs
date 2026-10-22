pub(crate) mod midi;
use crate::cli::{Cli, ImgProtocol};
use anyhow::Result;
use std::path::PathBuf;
use strum::IntoEnumIterator;
use thiserror::Error;
use tracing::{debug, error, info};

pub use crate::media::{TrackInfo, VideoInfo, YoutubeResponse};

pub struct YoutubeRs {
    pub api: Option<YoutubeAPI>,
    pub action: AppAction,
    pub mpv_installed: bool,
    pub last_search: Option<String>,
    pub summarize: Option<bool>,
    pub run_midi: bool,
    pub embed: bool,
    pub vo: Option<String>,
    pub audio_device: Option<String>,
    pub no_art: bool,
    pub img_protocol: ImgProtocol,
    args: Cli,
}
#[derive(Default)]
pub struct YoutubeRsBuilder {
    api: Option<YoutubeAPI>,
    action: Option<AppAction>,
    last_search: Option<String>,
    summarize: Option<bool>,
    midi: bool,
    embed: bool,
    vo: Option<String>,
    audio_device: Option<String>,
    no_art: bool,
    img_protocol: ImgProtocol,
}

impl YoutubeRs {
    pub fn builder() -> YoutubeRsBuilder {
        YoutubeRsBuilder::default()
    }
}

/// Detect a music source URL. `None` when the domain is unknown.
pub fn url_is_music(url: &str) -> Option<bool> {
    let lower = url.to_lowercase();
    if lower.starts_with("https://music.youtube.com") {
        Some(true)
    } else if lower.starts_with("https://www.youtube.com") || lower.starts_with("https://youtu.be")
    {
        Some(false)
    } else {
        None
    }
}

/// Extract a YouTube video id from watch / youtu.be / shorts / music URLs.
pub fn extract_video_id(url: &str) -> Option<String> {
    // watch?v=ID Parsons
    if let Some(v_pos) = url.find("v=") {
        let id: String = url[v_pos + 2..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if id.len() == 11 {
            return Some(id);
        }
    }
    // youtu.be/ID, /shorts/ID, /embed/ID, /live/ID
    let last = url.split(['?', '#']).next()?.rsplit('/').next()?;
    if last.len() == 11
        && last
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return Some(last.to_string());
    }
    None
}

#[derive(strum::Display, strum::EnumIter, Clone, Copy, Default, Debug)]
pub enum AppAction {
    Download {
        format: Format,
    },
    Transcript,
    Player {
        format: Format,
    },
    #[default]
    Quit,
}

#[derive(strum::Display, strum::EnumIter, Default, Clone, Debug, Copy)]
pub enum YoutubeAPI {
    Music,
    #[default]
    Video,
}
#[derive(strum::Display, strum::EnumIter, Clone, PartialEq, Copy, Debug)]
pub enum Format {
    Audio { format: AudioFormat },
    Video { format: VideoFormat },
}

#[allow(clippy::upper_case_acronyms)]
#[derive(Clone, strum::Display, strum::EnumIter, Default, PartialEq, Copy, Debug)]
pub enum AudioFormat {
    #[default]
    MP3,
    WAV,
}

#[allow(clippy::upper_case_acronyms)]
#[derive(Clone, strum::Display, strum::EnumIter, Default, PartialEq, Copy, Debug)]
pub enum VideoFormat {
    #[default]
    MP4,
    AVI,
    MOV,
}

#[derive(Error, Debug)]
pub enum YtrsError {
    #[error("MPV not installed or not found in PATH")]
    MpvNotFound,
    #[error("Quit successfully")]
    Quit,
}

/// Options applied at TUI launch, in order: TUI, MPV, audio output, MIDI.
#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub audio_only: bool,
    pub vo: Option<String>,
    pub embed: bool,
    pub audio_device: Option<String>,
    pub midi: bool,
    pub no_art: bool,
    pub img_protocol: ImgProtocol,
}

impl YoutubeRsBuilder {
    pub fn build(&mut self, cli: Cli) -> YoutubeRs {
        let yt = YoutubeRs {
            api: self.api,
            action: self.action.unwrap_or_default(),
            mpv_installed: YoutubeRs::check_mpv().unwrap_or_default(),
            last_search: Some(self.last_search.clone().unwrap_or_default()),
            args: cli,
            summarize: self.summarize,
            run_midi: self.midi,
            embed: self.embed,
            vo: self.vo.clone(),
            audio_device: self.audio_device.clone(),
            no_art: self.no_art,
            img_protocol: self.img_protocol,
        };
        debug!(
            api = ?yt.api,
            action = %yt.action,
            mpv_installed = yt.mpv_installed,
            last_search = ?yt.last_search,
            midi = yt.run_midi,
            "builder produced YoutubeRs"
        );
        yt
    }
    pub fn api(&mut self, music: Option<bool>) -> &mut Self {
        self.api = Some(match music {
            Some(true) => {
                debug!("api: setting Music");
                YoutubeAPI::Music
            }
            _ => {
                debug!("api: setting Video (default)");
                YoutubeAPI::Video
            }
        });

        self
    }
    pub fn midi(&mut self, run_midi: bool) -> &mut Self {
        self.midi = run_midi;
        self
    }
    pub fn embed(&mut self, embed: bool) -> &mut Self {
        self.embed = embed;
        self
    }
    pub fn vo(&mut self, vo: Option<String>) -> &mut Self {
        self.vo = vo;
        self
    }
    pub fn audio_device(&mut self, device: Option<String>) -> &mut Self {
        self.audio_device = device;
        self
    }
    pub fn no_art(&mut self, no_art: bool) -> &mut Self {
        self.no_art = no_art;
        self
    }
    pub fn img_protocol(&mut self, protocol: ImgProtocol) -> &mut Self {
        self.img_protocol = protocol;
        self
    }
    pub fn transcript(&mut self) -> &mut Self {
        self.action = Some(AppAction::Transcript);
        self.api = Some(YoutubeAPI::Video);
        self
    }
    pub fn download(&mut self, format: Format) -> &mut Self {
        self.action = Some(AppAction::Download { format });
        self
    }
    pub fn player(&mut self) -> &mut Self {
        self.action = Some(AppAction::Player {
            format: Default::default(),
        });
        self
    }
    pub fn player_with_format(&mut self, format: Format) -> &mut Self {
        self.action = Some(AppAction::Player { format });
        self
    }
    pub fn audio_player(&mut self) -> &mut Self {
        self.action = Some(AppAction::Player {
            format: Format::Audio {
                format: AudioFormat::MP3,
            },
        });
        self.api = Some(YoutubeAPI::Music);
        self
    }
    pub fn file(&mut self, p: PathBuf) -> &mut Self {
        if let Some(ext) = p.extension() {
            if let Some(i) = AudioFormat::iter()
                .find(|af| af.to_string().to_lowercase() == ext.to_string_lossy().to_lowercase())
                .iter()
                .next()
            {
                if let Some(AppAction::Player { format }) = &mut self.action {
                    *format = Format::Audio { format: *i };
                }
            } else if let Some(i) = VideoFormat::iter()
                .find(|vf| vf.to_string().to_lowercase() == ext.to_string_lossy().to_lowercase())
                && let Some(AppAction::Player { format }) = &mut self.action
            {
                *format = Format::Video { format: i }
            }
        }
        self.last_search = Some(p.to_string_lossy().to_string());
        self
    }
    pub fn url(&mut self, url: impl Into<String>) -> &mut Self {
        let url: String = url.into();
        self.api = Some(match url_is_music(&url) {
            Some(true) => YoutubeAPI::Music,
            _ => YoutubeAPI::Video,
        });
        if url_is_music(&url).is_none() {
            debug!("url: unknown domain, defaulting to Video API");
        }
        self.last_search = Some(url);
        self
    }
    pub fn query(&mut self, query: impl Into<String>) -> &mut Self {
        self.last_search = Some(query.into());
        self
    }
    pub fn do_summarize(&mut self, summarize: bool) -> &mut Self {
        self.summarize = Some(summarize);
        self
    }
}

impl YoutubeRs {
    /// App entry point (called as `app.run()` from `main`):
    /// terminal flows for download/transcript, TUI hub for the player.
    pub async fn run(&mut self) -> Result<()> {
        info!(action = %self.action, api = ?self.api, "run: starting");
        match self.action {
            AppAction::Download { format } => {
                info!(?format, "run: download action");
                crate::download::ensure_libraries(&self.args).await?;
                let search_term = match self.last_search.clone() {
                    Some(s) if !s.trim().is_empty() => s,
                    _ => crate::bootstrap::prompt_text("Youtube Search")?,
                };
                let (video_id, video_name) =
                    crate::search::pick_media(self.api, &self.args, &search_term).await?;
                self.last_search = Some(search_term);
                debug!(?video_id, ?video_name, "run: downloading");
                match format {
                    Format::Audio { format } => {
                        crate::download::download_audio(video_id, &video_name, format, &self.args)
                            .await?;
                    }
                    Format::Video { format } => {
                        crate::download::download_video(&video_id, &video_name, format, &self.args)
                            .await?;
                    }
                }
            }
            AppAction::Transcript => {
                info!("run: transcript action");
                crate::download::ensure_libraries(&self.args).await?;
                let search_term = match self.last_search.clone() {
                    Some(s) if !s.trim().is_empty() => s,
                    _ => crate::bootstrap::prompt_text("Youtube Search")?,
                };
                let (video_id, _) =
                    crate::search::pick_media(self.api, &self.args, &search_term).await?;
                self.last_search = Some(search_term);
                debug!(?video_id, "run: downloading transcript");
                crate::transcript::download_transcript(&video_id, &self.args, self.summarize)
                    .await?;
            }
            AppAction::Player { format } => {
                info!(?format, "run: player action");
                if !self.mpv_installed {
                    self.mpv_installed = Self::check_mpv()?;
                    debug!(mpv_installed = self.mpv_installed, "run: rechecked MPV");
                }
                // URLs resolve straight to a response (no prompt);
                // anything else opens the empty hub and searches from the TUI.
                let response = match self.last_search.clone() {
                    Some(s) if s.starts_with("http") => {
                        crate::search::match_url_response(self.api, &self.args, &s).await?
                    }
                    _ => None,
                };
                debug!(has_response = response.is_some(), "run: launching TUI");
                let opt_thumbnail = if let Some(res) = &response {
                    crate::search::fetch_yt_thumbnail(&res.get_id(), &self.args)
                        .await
                        .ok()
                } else {
                    None
                };
                let launch = LaunchOptions {
                    audio_only: matches!(format, Format::Audio { .. }),
                    vo: self.vo.clone(),
                    embed: self.embed,
                    audio_device: self.audio_device.clone(),
                    midi: self.run_midi,
                    no_art: self.no_art,
                    img_protocol: self.img_protocol,
                };
                crate::player::Player::run(
                    self.api,
                    self.action,
                    self.args.clone(),
                    self.last_search.clone(),
                    response,
                    opt_thumbnail,
                    launch,
                )
                .await;
            }
            AppAction::Quit => return Err(YtrsError::Quit.into()),
        }
        Ok(())
    }
    /// Check that mpv is available on PATH.
    pub fn check_mpv() -> Result<bool> {
        debug!("check_mpv: running mpv --version");
        let output = std::process::Command::new("mpv")
            .args(["--version"])
            .output();
        match output {
            Ok(output) => {
                let success = output.status.success();
                debug!(success, "check_mpv: result");
                Ok(success)
            }
            Err(e) => {
                error!(?e, "check_mpv: mpv not found");
                Err(YtrsError::MpvNotFound.into())
            }
        }
    }
}

impl From<String> for AudioFormat {
    fn from(value: String) -> Self {
        Self::iter()
            .find(|v| v.to_string() == value)
            .unwrap_or_default()
    }
}
impl From<String> for VideoFormat {
    fn from(value: String) -> Self {
        Self::iter()
            .find(|v| v.to_string() == value)
            .unwrap_or_default()
    }
}
impl Default for Format {
    fn default() -> Self {
        Self::Audio {
            format: AudioFormat::MP3,
        }
    }
}
