use crate::app::{AudioFormat, VideoFormat};
use crate::cli::Cli;
use anyhow::{Context, Result};
use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt;
use lofty::picture::Picture;
use lofty::probe::Probe;
use lofty::tag::{Accessor, Tag, TagExt};
use std::path::PathBuf;
use std::time::Duration;
use tracing::{debug, info, warn};
use yt_dlp::VideoSelection;
use yt_dlp::client::Libraries;
use yt_dlp::download::{AudioCodec, PostProcessConfig};
use yt_dlp::executor::Executor;
use yt_dlp::model::{
    AudioCodecPreference, AudioQuality, Video, VideoCodecPreference, VideoQuality,
};
use yt_dlp::{Downloader, install_libraries};

pub(crate) fn video_url(video_id: impl Into<String>) -> String {
    format!("https://www.youtube.com/watch?v={}", video_id.into())
}

pub(crate) fn ytdlp_exist(args: &Cli) -> bool {
    if cfg!(target_os = "windows") {
        PathBuf::from(format!("{}.exe", get_libs(args).youtube.to_string_lossy())).exists()
    } else {
        get_libs(args).youtube.exists()
    }
}

pub(crate) fn ffmpeg_check(args: &Cli) -> bool {
    if cfg!(target_os = "windows") {
        PathBuf::from(format!("{}.exe", get_libs(args).ffmpeg.to_string_lossy())).exists()
    } else {
        get_libs(args).ffmpeg.exists()
    }
}

pub(crate) fn libraries_exist(args: &Cli) -> bool {
    let ytdlp = ytdlp_exist(args);
    let ffmpeg = ffmpeg_check(args);
    if !ytdlp {
        warn!(
            path = %get_libs(args).youtube.to_string_lossy(),
            "libraries_exist: yt-dlp not found"
        );
    }
    if !ffmpeg {
        warn!(
            path = %get_libs(args).ffmpeg.to_string_lossy(),
            "libraries_exist: ffmpeg not found"
        );
    }
    debug!(ytdlp, ffmpeg, "libraries_exist: check result");
    ytdlp && ffmpeg
}

pub(crate) async fn ensure_libraries(args: &Cli) -> Result<()> {
    if !libraries_exist(args) {
        install_lib(args).await?;
    }
    Ok(())
}

pub(crate) async fn install_lib(args: &Cli) -> Result<()> {
    info!("install_lib: installing yt-dlp and ffmpeg");
    let (exec_dir, _) = get_libs_path(args);
    debug!(?exec_dir, "install_lib: target directory");
    install_libraries!(exec_dir)?;
    info!("install_lib: done");
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn get_libs_path(args: &Cli) -> (PathBuf, PathBuf) {
    let base = crate::utility::home_dir().map(|home| home.join(".config").join("ytrs"));
    let exec_dir = if let Some(libs_path) = &args.libs_path {
        libs_path.join("libs")
    } else if let Some(base) = &base {
        base.join("libs")
    } else {
        PathBuf::from("libs")
    };
    let output_dir = if let Some(output) = &args.output_path {
        output.join("output")
    } else if let Some(base) = &base {
        base.join("output")
    } else {
        PathBuf::from("output")
    };
    (exec_dir, output_dir)
}

#[cfg(target_os = "linux")]
pub(crate) fn get_libs_path(args: &Cli) -> (PathBuf, PathBuf) {
    let exec_dir = if let Some(libs_path) = &args.libs_path {
        libs_path.join("libs")
    } else if let Ok(home_path_str) = std::env::var("HOME") {
        PathBuf::from(home_path_str)
            .join(".config")
            .join("ytrs")
            .join("libs")
    } else {
        PathBuf::from("libs")
    };
    let output_dir = if let Some(output) = &args.output_path {
        output.join("output")
    } else if let Ok(home_path_str) = std::env::var("HOME") {
        PathBuf::from(home_path_str)
            .join(".config")
            .join("ytrs")
            .join("output")
    } else {
        PathBuf::from("output")
    };
    (exec_dir, output_dir)
}

#[cfg(target_os = "macos")]
pub(crate) fn get_libs_path(args: &Cli) -> (PathBuf, PathBuf) {
    let exec_dir = if let Some(libs_path) = &args.libs_path {
        libs_path.join("libs")
    } else if let Ok(home_path_str) = std::env::var("HOME") {
        PathBuf::from(home_path_str)
            .join(".config")
            .join("ytrs")
            .join("libs")
    } else {
        PathBuf::from("libs")
    };
    let output_dir = if let Some(output) = &args.output_path {
        output.join("output")
    } else if let Ok(home_path_str) = std::env::var("HOME") {
        PathBuf::from(home_path_str)
            .join(".config")
            .join("ytrs")
            .join("output")
    } else {
        PathBuf::from("output")
    };
    (exec_dir, output_dir)
}

pub(crate) fn get_libs(args: &Cli) -> Libraries {
    let (libs, _) = get_libs_path(args);
    let youtube = libs.join("yt-dlp");
    let ffmpeg = libs.join("ffmpeg");
    Libraries::new(youtube, ffmpeg)
}

fn downloader_builder(args: &Cli) -> yt_dlp::DownloaderBuilder {
    let downloader = Downloader::builder(get_libs(args), get_libs_path(args).1);
    let downloader = match &args.cookies_from_browser {
        Some(browser) => downloader.with_cookies_from_browser(browser.clone()),
        None => downloader,
    };
    let downloader = match &args.cookies {
        Some(path) => downloader.with_cookies(path.clone()),
        None => downloader,
    };
    args.js_runtime.iter().fold(downloader, |builder, runtime| {
        builder.add_arg(format!("--js-runtimes={runtime}"))
    })
}

pub(crate) async fn get_downloader(args: &Cli) -> Result<Downloader> {
    downloader_builder(args)
        .build()
        .await
        .context("Failed to retrieve Youtube Fetcher")
}

pub async fn update_yt_dlp(args: &Cli) -> Result<()> {
    let dl = downloader_builder(args).build().await?;
    dl.update_downloader().await?;
    Ok(())
}

pub(crate) async fn fetch_video_info(args: &Cli, video_id: &str) -> Result<Video> {
    let downloader = downloader_builder(args)
        .build()
        .await
        .context("Failed to initialize yt-dlp")?;
    downloader
        .fetch_video_infos(video_url(video_id))
        .await
        .context("Failed to fetch video info")
}

pub(crate) fn get_stream_url(video: &Video, audio_only: bool) -> Option<String> {
    if audio_only {
        return video
            .select_audio_format(AudioQuality::Best, AudioCodecPreference::Any)
            .and_then(|format| format.url().ok().cloned());
    }

    video
        .formats
        .iter()
        .filter(|format| format.is_audio() && format.is_video())
        .max_by_key(|format| format.video_resolution.height.unwrap_or(0))
        .or_else(|| video.select_video_format(VideoQuality::Best, VideoCodecPreference::AVC1))
        .and_then(|format| format.url().ok().cloned())
}

/// Resolve the best playback URL for a video: try yt-dlp stream URL first, fall back to page URL.
pub(crate) async fn resolve_stream_url(args: &Cli, video_id: &str, audio_only: bool) -> String {
    let stream_url = fetch_video_info(args, video_id)
        .await
        .ok()
        .and_then(|video| get_stream_url(&video, audio_only));
    match stream_url {
        Some(url) => url,
        None => video_url(video_id),
    }
}

pub(crate) async fn download_audio(
    video_id: impl std::fmt::Display,
    video_name: &str,
    format: AudioFormat,
    args: &Cli,
) -> Result<()> {
    info!(video_id = %video_id, video_name = %video_name, ?format, "download_audio: starting");
    let safe_name = video_name.replace(|c: char| !c.is_alphanumeric() && c != ' ' && c != '-', "_");
    let vid_info = fetch_video_info(args, &video_id.to_string())
        .await
        .context("Could not fetch video info")?;
    let fetcher = get_downloader(args).await?;
    let (_, out) = get_libs_path(args);
    let source = fetcher
        .download_audio_stream_with_quality(
            &vid_info,
            format!("{safe_name}.source"),
            AudioQuality::Best,
            AudioCodecPreference::Any,
        )
        .await
        .context("Failed to download audio stream")?;
    let downloaded = match format {
        AudioFormat::MP3 => {
            let config = PostProcessConfig::new().with_audio_codec(AudioCodec::MP3);
            fetcher
                .postprocess_audio_to_path(&source, out.join(format!("{safe_name}.mp3")), config)
                .await
                .context("Failed to convert audio to MP3")?
        }
        AudioFormat::WAV => {
            let output = out.join(format!("{safe_name}.wav"));
            let input_str = source
                .to_str()
                .context("Downloaded audio path is not valid UTF-8")?;
            let output_str = output
                .to_str()
                .context("Output audio path is not valid UTF-8")?;
            let ffmpeg_args = [
                "-y",
                "-i",
                input_str,
                "-vn",
                "-c:a",
                "pcm_s16le",
                output_str,
            ];
            Executor::new(get_libs(args).ffmpeg, ffmpeg_args, Duration::from_secs(600))
                .execute()
                .await
                .context("Failed to convert audio to WAV")?;
            output
        }
    };
    if source != downloaded
        && let Err(e) = tokio::fs::remove_file(&source).await
    {
        warn!(path = ?source, error = %e, "Failed to remove temporary audio file");
    }
    println!("Audio downloaded at '{downloaded:?}'");
    let tagged_file = Probe::open(&downloaded)?;
    let file_type = tagged_file.guess_file_type()?;
    let mut tagged_file = file_type.read()?;
    let tag = match tagged_file.primary_tag_mut() {
        Some(tag) => tag,
        None => {
            if let Some(first_tag) = tagged_file.first_tag_mut() {
                first_tag
            } else {
                let tag_type = tagged_file.primary_tag_type();
                tagged_file.insert_tag(Tag::new(tag_type));
                tagged_file
                    .primary_tag_mut()
                    .context("Could not create audio tag")?
            }
        }
    };
    tag.set_title(vid_info.title);
    if let Some(channel) = vid_info.channel {
        tag.set_artist(channel);
    }
    if !vid_info.tags.is_empty() {
        tag.set_genre(vid_info.tags.iter().cloned().collect());
    }
    if let Some(thumbnail_url) = vid_info.thumbnail {
        let thumbnail = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?
            .get(thumbnail_url)
            .send()
            .await?
            .bytes()
            .await?;
        tag.push_picture(
            Picture::unchecked(thumbnail.to_vec())
                .mime_type(lofty::picture::MimeType::Jpeg)
                .pic_type(lofty::picture::PictureType::CoverFront)
                .build(),
        );
    }
    tag.save_to_path(downloaded, WriteOptions::default())?;

    Ok(())
}

pub(crate) async fn download_video(
    video_id: impl std::fmt::Display,
    video_name: &str,
    format: VideoFormat,
    args: &Cli,
) -> Result<()> {
    info!(video_id = %video_id, video_name = %video_name, ?format, "download_video: starting");
    let fetcher = get_downloader(args).await?;
    let safe_name = video_name.replace(|c: char| !c.is_alphanumeric() && c != ' ' && c != '-', "_");
    let video_info = fetch_video_info(args, &video_id.to_string()).await?;
    let downloaded = fetcher
        .download_video_with_quality(
            &video_info,
            format!("{safe_name}.{}", format.to_string().to_lowercase()),
            VideoQuality::Best,
            VideoCodecPreference::AVC1,
            AudioQuality::Best,
            AudioCodecPreference::AAC,
        )
        .await?;
    println!("Video Downloaded at '{downloaded:?}'");
    Ok(())
}
