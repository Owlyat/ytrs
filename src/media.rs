//! Media metadata owned by ytrs.
//!
//! rustypipe model types are `#[non_exhaustive]`, so keeping our own metadata
//! lets us build entries from yt-dlp, URL details, or search results without
//! tying the UI to a single source.

use ratatui::style::Stylize;
use rustypipe::model::{TrackItem, VideoItem};
use yt_dlp::model::Video;

use crate::utility::format_time;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub url: String,
    pub width: u32,
}

#[derive(Clone, Debug, Default)]
pub struct VideoMeta {
    pub id: String,
    pub name: String,
    pub duration: Option<u32>,
    pub thumbnails: Vec<Thumb>,
    pub channel: Option<String>,
    pub view_count: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct TrackMeta {
    pub id: String,
    pub name: String,
    pub duration: Option<u32>,
    pub covers: Vec<Thumb>,
    pub artists: Vec<String>,
    pub view_count: Option<u64>,
}

#[derive(Clone)]
pub enum YoutubeResponse {
    Video(VideoMeta),
    Track(TrackMeta),
}

impl YoutubeResponse {
    pub fn get_id(&self) -> String {
        match self {
            Self::Video(video) => video.id.clone(),
            Self::Track(track) => track.id.clone(),
        }
    }

    pub fn get_name(&self) -> String {
        match self {
            Self::Video(video) => video.name.clone(),
            Self::Track(track) => track.name.clone(),
        }
    }

    pub fn get_duration(&self) -> u32 {
        match self {
            Self::Video(video) => video.duration.unwrap_or_default(),
            Self::Track(track) => track.duration.unwrap_or_default(),
        }
    }
}

pub struct VideoInfo {
    channel: Option<String>,
    name: String,
    _view_count: Option<u64>,
    duration: Option<u32>,
}

pub struct TrackInfo {
    artists: String,
    track_name: String,
    _id: String,
    duration: Option<u32>,
    view_count: Option<u64>,
}

impl From<&rustypipe::model::Thumbnail> for Thumb {
    fn from(value: &rustypipe::model::Thumbnail) -> Self {
        Self {
            url: value.url.clone(),
            width: value.width,
        }
    }
}

impl From<&VideoItem> for VideoMeta {
    fn from(value: &VideoItem) -> Self {
        Self {
            id: value.id.clone(),
            name: value.name.clone(),
            duration: value.duration,
            thumbnails: value.thumbnail.iter().map(Thumb::from).collect(),
            channel: value.channel.as_ref().map(|c| c.name.clone()),
            view_count: value.view_count,
        }
    }
}

impl From<&TrackItem> for TrackMeta {
    fn from(value: &TrackItem) -> Self {
        Self {
            id: value.id.clone(),
            name: value.name.clone(),
            duration: value.duration,
            covers: value.cover.iter().map(Thumb::from).collect(),
            artists: value.artists.iter().map(|a| a.name.clone()).collect(),
            view_count: value.view_count,
        }
    }
}

impl From<&Video> for VideoMeta {
    fn from(value: &Video) -> Self {
        let mut thumbnails: Vec<Thumb> = value
            .thumbnails
            .iter()
            .filter(|t| !t.url.trim().is_empty())
            .map(|t| Thumb {
                url: t.url.clone(),
                width: t
                    .width
                    .and_then(|w| u32::try_from(w).ok())
                    .unwrap_or_default(),
            })
            .collect();
        if let Some(url) = value.thumbnail.clone() {
            thumbnails.push(Thumb { url, width: 0 });
        }
        Self {
            id: value.id.clone(),
            name: value.title.clone(),
            duration: value.duration.and_then(|d| u32::try_from(d).ok()),
            thumbnails,
            channel: value.channel.clone(),
            view_count: value.view_count.and_then(|v| u64::try_from(v).ok()),
        }
    }
}

impl From<&VideoItem> for YoutubeResponse {
    fn from(value: &VideoItem) -> Self {
        Self::Video(value.into())
    }
}

impl From<&TrackItem> for YoutubeResponse {
    fn from(value: &TrackItem) -> Self {
        Self::Track(value.into())
    }
}

impl From<TrackItem> for YoutubeResponse {
    fn from(value: TrackItem) -> Self {
        Self::Track((&value).into())
    }
}

impl From<VideoMeta> for YoutubeResponse {
    fn from(value: VideoMeta) -> Self {
        Self::Video(value)
    }
}

impl From<TrackMeta> for YoutubeResponse {
    fn from(value: TrackMeta) -> Self {
        Self::Track(value)
    }
}

impl From<&VideoMeta> for VideoInfo {
    fn from(value: &VideoMeta) -> Self {
        Self {
            channel: value.channel.clone(),
            name: value.name.clone(),
            _view_count: value.view_count,
            duration: value.duration,
        }
    }
}

impl From<&VideoItem> for VideoInfo {
    fn from(value: &VideoItem) -> Self {
        Self::from(&VideoMeta::from(value))
    }
}

impl From<&TrackMeta> for TrackInfo {
    fn from(value: &TrackMeta) -> Self {
        Self {
            artists: value.artists.join(", "),
            track_name: value.name.clone(),
            _id: value.id.clone(),
            duration: value.duration,
            view_count: value.view_count,
        }
    }
}

impl From<&TrackItem> for TrackInfo {
    fn from(value: &TrackItem) -> Self {
        Self::from(&TrackMeta::from(value))
    }
}

impl VideoInfo {
    pub fn colored(&self) -> String {
        format!(
            "Video name: [{}]{}{}",
            self.name.clone().green(),
            self.duration
                .map(|d| format!(" {}", format_time(d)))
                .unwrap_or_default(),
            self.channel
                .as_ref()
                .map(|chan| format!("\n\tBy: {chan}").blue())
                .unwrap_or_else(|| "".to_owned().blue())
        )
    }
}

impl std::fmt::Display for VideoInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Video name: [{}]{}{}",
            self.name,
            self.duration
                .map(|d| format!(" {}", format_time(d)))
                .unwrap_or_default(),
            self.channel
                .as_ref()
                .map(|chan| format!("\n\tBy: {chan}"))
                .unwrap_or_default()
        )
    }
}

impl std::fmt::Display for TrackInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Track name: '{}'{}{}\n\tArtist(s): [{}]",
            self.track_name,
            self.duration
                .map(|d| format!(" {}", format_time(d)))
                .unwrap_or_default(),
            self.view_count
                .map(|views| format!(" Views: {views}"))
                .unwrap_or_default(),
            self.artists
        )
    }
}

impl TrackInfo {
    pub fn colored(&self) -> String {
        format!(
            "Track name: '{}'{}{}\n\tArtist(s): [{}]",
            self.track_name.clone().green(),
            self.duration
                .map(|d| format!(" {}", format_time(d)))
                .unwrap_or_default(),
            self.view_count
                .map(|views| {
                    ratatui::crossterm::style::Stylize::dark_blue(format!(" Views: {views}"))
                })
                .unwrap_or_else(|| ratatui::crossterm::style::Stylize::dark_blue("".to_owned())),
            self.artists.clone().blue()
        )
    }
}
