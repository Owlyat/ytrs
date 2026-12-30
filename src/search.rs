use crate::app::{VideoInfo, YoutubeAPI, YoutubeResponse, extract_video_id};
use crate::cli::Cli;
use crate::media::{TrackInfo, TrackMeta, VideoMeta};
use crate::ui;
use anyhow::{Context, Result, anyhow, bail};
use image::DynamicImage;
use rustypipe::model::{TrackItem, VideoItem, paginator::Paginator};
use std::collections::HashSet;
use std::time::Duration;

/// Background YouTube search: resolved results or a displayable error.
pub(crate) type SearchTask =
    tokio::task::JoinHandle<Result<Vec<(String, YoutubeResponse)>, String>>;

/// Source of the next suggestions page.
#[derive(Clone)]
pub(crate) enum SuggestCursor {
    /// YouTube continuation token.
    Video(Paginator<VideoItem>),
    /// YouTube Music has no continuation; use the last track as the next seed.
    Music { seed: String, seen: HashSet<String> },
}

/// One page of suggestions plus the cursor for the next page.
pub(crate) struct SuggestPage {
    pub(crate) rows: Vec<(String, YoutubeResponse)>,
    pub(crate) cursor: Option<SuggestCursor>,
}

/// Background suggestions fetch (initial page or continuation).
pub(crate) type SuggestTask = tokio::task::JoinHandle<Result<SuggestPage, String>>;

/// Background thumbnail bytes fetch: (video id, image bytes).
pub(crate) type ThumbTask = tokio::task::JoinHandle<Vec<(String, image::DynamicImage)>>;

pub(crate) async fn search_tracks(term: &str) -> Result<Vec<TrackItem>> {
    tracing::debug!(?term, "search_tracks: searching YouTube Music");
    let found = crate::youtube::client()
        .map_err(|e| anyhow!(e))?
        .query()
        .unauthenticated()
        .music_search_tracks(term.to_string())
        .await
        .context("Failed to search YouTube Music")?;
    tracing::debug!(
        count = found.items.items.len(),
        "search_tracks: results received"
    );
    Ok(found.items.items)
}

pub(crate) async fn search_videos(term: &str) -> Result<Vec<VideoItem>> {
    tracing::debug!(?term, "search_videos: searching YouTube");
    let found: rustypipe::model::SearchResult<VideoItem> = crate::youtube::client()
        .map_err(|e| anyhow!(e))?
        .query()
        .unauthenticated()
        .search(term.to_string())
        .await
        .context("Failed to search YouTube")?;
    tracing::debug!(
        count = found.items.items.len(),
        "search_videos: results received"
    );
    Ok(found.items.items)
}

/// Resolve a search term (or URL) to `(video_id, display_name)`.
pub(crate) async fn pick_media(
    api: Option<YoutubeAPI>,
    args: &Cli,
    term: &str,
) -> Result<(String, String)> {
    use crate::bootstrap::prompt_select;

    let wanted_id = term
        .contains("youtu")
        .then(|| extract_video_id(term))
        .flatten();
    if let Some(id) = wanted_id {
        match api {
            Some(YoutubeAPI::Music) => {
                let track = fetch_track_meta(&id).await?;
                return Ok((track.id, track.name));
            }
            _ => {
                let video = fetch_video_meta(args, &id).await?;
                return Ok((video.id, video.name));
            }
        }
    }
    match api {
        Some(YoutubeAPI::Music) => {
            let items = search_tracks(term).await?;
            if items.is_empty() {
                bail!("No results for '{term}'");
            }
            if items.len() == 1 {
                let t = &items[0];
                return Ok((t.id.clone(), t.name.clone()));
            }
            let labels: Vec<String> = items.iter().map(|t| TrackInfo::from(t).colored()).collect();
            match prompt_select("Select Music", &labels)? {
                Some(idx) => {
                    let t = &items[idx];
                    Ok((t.id.clone(), t.name.clone()))
                }
                None => bail!("User cancelled"),
            }
        }
        _ => {
            let items = search_videos(term).await?;
            if items.is_empty() {
                bail!("No results for '{term}'");
            }
            if items.len() == 1 {
                let v = &items[0];
                return Ok((v.id.clone(), v.name.clone()));
            }
            let labels: Vec<String> = items.iter().map(|v| VideoInfo::from(v).colored()).collect();
            match prompt_select("Select video", &labels)? {
                Some(idx) => {
                    let v = &items[idx];
                    Ok((v.id.clone(), v.name.clone()))
                }
                None => bail!("User cancelled"),
            }
        }
    }
}

/// Fetch full track metadata for an id (Music URLs).
pub(crate) async fn fetch_track_meta(id: &str) -> Result<TrackMeta> {
    let details = crate::youtube::client()
        .map_err(|e| anyhow!(e))?
        .query()
        .unauthenticated()
        .music_details(id)
        .await
        .context("Failed to fetch track details")?;
    Ok(TrackMeta::from(&details.track))
}

/// Fetch full video metadata for an id (video URLs).
pub(crate) async fn fetch_video_meta(args: &Cli, id: &str) -> Result<VideoMeta> {
    let video = crate::download::fetch_video_info(args, id).await?;
    Ok(VideoMeta::from(&video))
}

/// Resolve a `--url` directly through the details API. `Ok(None)` opens
/// the empty hub for URLs without a recognizable video id.
pub(crate) async fn match_url_response(
    api: Option<YoutubeAPI>,
    args: &Cli,
    url: &str,
) -> Result<Option<YoutubeResponse>> {
    let Some(id) = extract_video_id(url) else {
        tracing::warn!("match_url_response: no video id in URL, opening empty hub");
        return Ok(None);
    };
    tracing::debug!(?id, "match_url_response: resolving URL");
    match api {
        Some(YoutubeAPI::Music) => match fetch_track_meta(&id).await {
            Ok(track) => Ok(Some(track.into())),
            Err(e) => {
                tracing::warn!(?e, "match_url_response: music lookup failed");
                Ok(None)
            }
        },
        _ => match fetch_video_meta(args, &id).await {
            Ok(video) => Ok(Some(video.into())),
            Err(e) => {
                tracing::warn!(?e, "match_url_response: video lookup failed");
                Ok(None)
            }
        },
    }
}

/// Download and decode an image from a URL.
async fn fetch_image(url: &str) -> Result<DynamicImage> {
    let bytes = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(image::load_from_memory(&bytes)?)
}

/// YouTube's well-known fallback thumbnail for a video id.
pub(crate) async fn fetch_yt_thumbnail(video_id: &str) -> Result<DynamicImage> {
    fetch_image(&format!(
        "https://img.youtube.com/vi/{video_id}/hqdefault.jpg"
    ))
    .await
}

/// Thumbnail of a response, using a URL already carried by the search/details
/// data when possible. Playing a result must not re-run yt-dlp just to resolve
/// a thumbnail: a second full fetch on top of the playback future overflows the
/// main thread's stack and kills the TUI.
pub(crate) async fn fetch_response_thumbnail(res: &YoutubeResponse) -> Result<DynamicImage> {
    if let Some((_, url)) = thumb_url_best(res) {
        match fetch_image(&url).await {
            Ok(img) => return Ok(img),
            Err(e) => tracing::warn!(?e, "thumbnail: listed URL failed, trying fallback"),
        }
    }
    fetch_yt_thumbnail(&res.get_id()).await
}

/// Largest known thumbnail `(id, url)` of a response.
pub(crate) fn thumb_url_best(res: &YoutubeResponse) -> Option<(String, String)> {
    let (id, thumbs) = match res {
        YoutubeResponse::Video(v) => (v.id.clone(), &v.thumbnails),
        YoutubeResponse::Track(t) => (t.id.clone(), &t.covers),
    };
    thumbs
        .iter()
        .filter(|t| t.width > 0)
        .max_by_key(|t| t.width)
        .or_else(|| thumbs.first())
        .map(|t| (id, t.url.clone()))
}

/// Load a response thumbnail and convert it to a ratatui-image protocol, or None on failure.
pub(crate) async fn load_thumbnail(
    res: &YoutubeResponse,
    picker: Option<&ratatui_image::picker::Picker>,
) -> Option<ratatui_image::protocol::StatefulProtocol> {
    let dyn_img = fetch_response_thumbnail(res).await.ok()?;
    let picker = picker?;
    Some(picker.new_resize_protocol(dyn_img))
}

/// Run a suggestions fetch off the TUI event loop: related items for
/// the given id, in display-row form. Video paginates, Music is finite.
pub(crate) async fn run_suggestions(api: YoutubeAPI, id: String) -> Result<SuggestPage, String> {
    let client = crate::youtube::client()?;
    match api {
        YoutubeAPI::Video => {
            let details = client
                .query()
                .unauthenticated()
                .video_details(&id)
                .await
                .map_err(|e| format!("Suggestions failed: {e:#}"))?;
            let rows = details
                .recommended
                .items
                .iter()
                .map(|v| (VideoInfo::from(v).to_string(), v.into()))
                .collect();
            Ok(SuggestPage {
                rows,
                cursor: Some(SuggestCursor::Video(details.recommended)),
            })
        }
        YoutubeAPI::Music => {
            let details = client
                .query()
                .unauthenticated()
                .music_details(&id)
                .await
                .map_err(|e| format!("Suggestions failed: {e:#}"))?;
            let Some(related_id) = details.related_id else {
                return Err("No related items for this track".to_string());
            };
            let related = client
                .query()
                .unauthenticated()
                .music_related(&related_id)
                .await
                .map_err(|e| format!("Suggestions failed: {e:#}"))?;
            let rows: Vec<(String, YoutubeResponse)> = related
                .tracks
                .into_iter()
                .chain(related.other_versions)
                .map(|track| (TrackInfo::from(&track).to_string(), track.into()))
                .collect();
            let mut seen: HashSet<String> = rows.iter().map(|(_, res)| res.get_id()).collect();
            seen.insert(id);
            let cursor = rows
                .last()
                .map(|(_, res)| res.get_id())
                .map(|seed| SuggestCursor::Music { seed, seen });
            Ok(SuggestPage { rows, cursor })
        }
    }
}

/// Fetch the next suggestions page: YouTube continuation or the next
/// YouTube Music seed (the last track from the previous page).
pub(crate) async fn run_suggest_more(cursor: SuggestCursor) -> Result<SuggestPage, String> {
    match cursor {
        SuggestCursor::Video(pager) => {
            let query = crate::youtube::client()?.query();
            match pager
                .next(query)
                .await
                .map_err(|e| format!("More suggestions failed: {e:#}"))?
            {
                Some(next) => {
                    let rows = next
                        .items
                        .iter()
                        .map(|v| (VideoInfo::from(v).to_string(), v.into()))
                        .collect();
                    Ok(SuggestPage {
                        rows,
                        cursor: Some(SuggestCursor::Video(next)),
                    })
                }
                None => Ok(SuggestPage {
                    rows: Vec::new(),
                    cursor: None,
                }),
            }
        }
        SuggestCursor::Music { seed, mut seen } => {
            let client = crate::youtube::client()?;
            let details = client
                .query()
                .unauthenticated()
                .music_details(&seed)
                .await
                .map_err(|e| format!("More suggestions failed: {e:#}"))?;
            let Some(related_id) = details.related_id else {
                return Ok(SuggestPage {
                    rows: Vec::new(),
                    cursor: None,
                });
            };
            let related = client
                .query()
                .unauthenticated()
                .music_related(&related_id)
                .await
                .map_err(|e| format!("More suggestions failed: {e:#}"))?;
            let mut rows: Vec<(String, YoutubeResponse)> = Vec::new();
            for track in related.tracks.into_iter().chain(related.other_versions) {
                if !seen.insert(track.id.clone()) {
                    continue;
                }
                rows.push((TrackInfo::from(&track).to_string(), track.into()));
            }
            let cursor = rows
                .last()
                .map(|(_, res)| res.get_id())
                .map(|seed| SuggestCursor::Music { seed, seen });
            Ok(SuggestPage { rows, cursor })
        }
    }
}

/// Smallest thumbnail (id, url) of a response, to keep downloads light.
pub(crate) fn thumb_url(res: &YoutubeResponse) -> Option<(String, String)> {
    let (id, thumbs) = match res {
        YoutubeResponse::Video(v) => (v.id.clone(), &v.thumbnails),
        YoutubeResponse::Track(t) => (t.id.clone(), &t.covers),
    };
    thumbs
        .iter()
        .filter(|t| t.width > 0)
        .min_by_key(|t| t.width)
        .or(thumbs.first())
        .map(|t| (id, t.url.clone()))
}

/// Download + decode thumbnails off the event loop. Failures are skipped.
pub(crate) async fn fetch_thumbs(
    requests: Vec<(String, String)>,
) -> Vec<(String, image::DynamicImage)> {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
    else {
        return Vec::new();
    };
    let mut tasks = tokio::task::JoinSet::new();
    for (id, url) in requests {
        let client = client.clone();
        tasks.spawn(async move {
            let resp = client.get(&url).send().await.ok()?;
            let bytes = resp.bytes().await.ok()?;
            let img = image::load_from_memory(&bytes).ok()?;
            Some((id, img))
        });
    }
    let mut out = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(Some(thumb)) = joined {
            out.push(thumb);
        }
    }
    out
}

/// Spawn a thumbnail fetch for suggestion items missing from the cache.
/// No-op while another thumbnail task runs.
pub(crate) fn spawn_missing_thumbs(
    suggestion: &ui::SuggestionState,
    thumb_task: &mut Option<ThumbTask>,
) {
    if thumb_task.is_some() {
        return;
    }
    let missing: Vec<(String, String)> = suggestion
        .items
        .iter()
        .filter_map(|(_, res)| {
            let (id, url) = thumb_url(res)?;
            (!suggestion.thumbs.contains_key(&id)).then_some((id, url))
        })
        .collect();
    if !missing.is_empty() {
        tracing::debug!(count = missing.len(), "run_tui: fetching thumbnails");
        *thumb_task = Some(tokio::spawn(fetch_thumbs(missing)));
    }
}

/// Run a YouTube/Music search off the TUI event loop.
/// Returns display rows or an error string for the popup status line.
pub(crate) async fn run_search(
    api: YoutubeAPI,
    query: String,
) -> Result<Vec<(String, YoutubeResponse)>, String> {
    let client = crate::youtube::client()?;
    match api {
        YoutubeAPI::Music => {
            let found = client
                .query()
                .unauthenticated()
                .music_search_tracks(query)
                .await
                .map_err(|e| format!("YouTube Music search failed: {e:#}"))?;
            Ok(found
                .items
                .items
                .into_iter()
                .map(|track| (TrackInfo::from(&track).to_string(), track.into()))
                .collect())
        }
        YoutubeAPI::Video => {
            let found: rustypipe::model::SearchResult<VideoItem> = client
                .query()
                .unauthenticated()
                .search(query)
                .await
                .map_err(|e| format!("YouTube search failed: {e:#}"))?;
            Ok(found
                .items
                .items
                .iter()
                .map(|v| (VideoInfo::from(v).to_string(), v.into()))
                .collect())
        }
    }
}
