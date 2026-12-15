//! AI-assisted playlist generation.
//!
//! The agent asks the configured model for search queries, runs those searches
//! on YouTube/YouTube Music, then asks the model to pick candidate IDs. The
//! loop repeats with fresh queries until the requested number is reached.

#[cfg(test)]
#[path = "../test/ai_playlist_test.rs"]
mod tests;

use crate::ai;
use crate::app::{YoutubeAPI, YoutubeResponse};
use crate::search;
use serde_json::{Value, json};
use std::collections::HashSet;
use tracing::{debug, warn};

const MAX_ROUNDS: usize = 6;
const MAX_QUERIES_PER_ROUND: usize = 3;
const MAX_RESULTS_PER_QUERY: usize = 12;
const MAX_CANDIDATES: usize = 48;
const MAX_PROMPT_CANDIDATES: usize = 36;

pub(crate) type AiPlaylistTask = tokio::task::JoinHandle<Result<AiPlaylistResult, String>>;

pub(crate) struct AiPlaylistResult {
    pub(crate) entries: Vec<YoutubeResponse>,
    pub(crate) warning: Option<String>,
}

/// Build a playlist for `genre`, avoiding `existing_ids` already queued.
pub(crate) async fn generate(
    genre: String,
    target: usize,
    api: YoutubeAPI,
    existing_ids: Vec<String>,
) -> Result<AiPlaylistResult, String> {
    let genre = genre.trim().to_string();
    if genre.is_empty() {
        return Err("Genre cannot be empty".to_string());
    }
    let target = target.clamp(1, 50);
    let mut known: HashSet<String> = existing_ids.into_iter().collect();
    let mut selected: Vec<YoutubeResponse> = Vec::new();
    let mut selected_ids: HashSet<String> = HashSet::new();
    let mut candidates: Vec<YoutubeResponse> = Vec::new();
    let mut tried: HashSet<String> = HashSet::new();
    let mut used_ai_fallback = false;
    let mut queries = ai_queries(&genre, target, &tried).await?;

    for round in 0..MAX_ROUNDS {
        if selected.len() >= target {
            break;
        }
        if !tried.contains(&genre.to_lowercase()) {
            queries.insert(0, genre.clone());
        }
        debug!(round, ?queries, "ai_playlist: searching");

        for query in queries.iter().take(MAX_QUERIES_PER_ROUND) {
            let key = query.trim().to_lowercase();
            if key.is_empty() || !tried.insert(key) {
                continue;
            }
            match search::run_search(api, query.clone()).await {
                Ok(rows) => {
                    for (_, response) in rows.into_iter().take(MAX_RESULTS_PER_QUERY) {
                        let id = response.get_id();
                        if known.insert(id) {
                            candidates.push(response);
                            if candidates.len() >= MAX_CANDIDATES {
                                break;
                            }
                        }
                    }
                }
                Err(e) => warn!(query, error = %e, "ai_playlist: search failed"),
            }
        }

        if candidates.is_empty() {
            queries = ai_queries(&genre, target - selected.len(), &tried).await?;
            continue;
        }

        let (ids, next_queries, fallback) = ai_pick(
            &genre,
            target - selected.len(),
            &candidates,
            &selected,
            &tried,
        )
        .await?;
        used_ai_fallback |= fallback;
        for id in ids {
            if selected.len() >= target {
                break;
            }
            if selected_ids.contains(&id) {
                continue;
            }
            if let Some(response) = candidates
                .iter()
                .find(|response| response.get_id() == id)
                .cloned()
            {
                selected_ids.insert(id);
                selected.push(response);
            }
        }

        if selected.len() >= target {
            break;
        }
        candidates.clear();
        let next_queries = sanitize_queries(next_queries, &tried);
        queries = if next_queries.is_empty() {
            ai_queries(&genre, target - selected.len(), &tried).await?
        } else {
            next_queries
        };
    }

    if selected.is_empty() {
        return Err(format!(
            "AI could not find any playlist entries for '{genre}'"
        ));
    }
    let mut warnings = Vec::new();
    if used_ai_fallback {
        warnings.push("AI could not rank candidates; added search results directly.".to_string());
    }
    if selected.len() < target {
        warnings.push(format!(
            "Added {} of {} requested entries; press Enter to add the rest.",
            selected.len(),
            target
        ));
    }
    let warning = (!warnings.is_empty()).then(|| warnings.join(" "));
    Ok(AiPlaylistResult {
        entries: selected,
        warning,
    })
}

async fn ai_queries(
    genre: &str,
    remaining: usize,
    tried: &HashSet<String>,
) -> Result<Vec<String>, String> {
    let tried_text = tried.iter().cloned().collect::<Vec<_>>().join("\n");
    let prompt = format!(
        "You are curating a YouTube playlist.\n\
         Genre/theme: {genre}\n\
         Entries still needed: {remaining}\n\
         Already searched queries:\n{tried_text}\n\n\
         Return ONLY JSON with 2-4 new, concise YouTube search queries:\n\
         {{\"queries\":[\"query one\",\"query two\"]}}\n\
         Do not repeat the already searched queries. No commentary."
    );
    let (_, text) = ai::complete(&prompt)
        .await
        .map_err(|e| format!("AI request failed: {e:#}"))?;
    let queries = extract_json(&text)
        .and_then(|value| value["queries"].as_array().cloned())
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let queries = sanitize_queries(queries, tried);
    if queries.is_empty() {
        Ok(fallback_queries(genre, tried))
    } else {
        Ok(queries)
    }
}

async fn ai_pick(
    genre: &str,
    remaining: usize,
    candidates: &[YoutubeResponse],
    selected: &[YoutubeResponse],
    tried: &HashSet<String>,
) -> Result<(Vec<String>, Vec<String>, bool), String> {
    let candidate_payload: Vec<Value> = candidates
        .iter()
        .take(MAX_PROMPT_CANDIDATES)
        .map(candidate_json)
        .collect();
    let selected_titles: Vec<String> = selected.iter().map(YoutubeResponse::get_name).collect();
    let tried = tried.iter().cloned().collect::<Vec<_>>().join("\n");
    let candidate_payload = serde_json::to_string_pretty(&candidate_payload)
        .map_err(|e| format!("Could not format candidates: {e}"))?;
    let selected_titles = selected_titles.join("\n");
    let prompt = format!(
        "You are curating a YouTube playlist.\n\
         Genre/theme: {genre}\n\
         Entries still needed: {remaining}\n\
         Already selected:\n{selected_titles}\n\
         Already searched queries:\n{tried}\n\n\
         Candidates:\n{candidate_payload}\n\n\
         Pick up to {remaining} IDs that fit the genre and are not already selected.\n\
         Use only IDs from the candidates.\n\
         Return ONLY JSON with this shape:\n\
         {{\"ids\":[\"candidate id\"]}}\n\
         No commentary."
    );
    let (_, text) = ai::complete(&prompt)
        .await
        .map_err(|e| format!("AI request failed: {e:#}"))?;
    let Some(value) = extract_json(&text) else {
        warn!(
            response = %response_preview(&text),
            "ai_playlist: model did not return valid JSON; using search results directly"
        );
        return Ok((pick_first(candidates, remaining), Vec::new(), true));
    };
    let ids: Vec<String> = value["ids"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let candidate_ids: HashSet<String> = candidates.iter().map(YoutubeResponse::get_id).collect();
    if !ids.iter().any(|id| candidate_ids.contains(id)) {
        warn!(
            ?ids,
            response = %response_preview(&text),
            "ai_playlist: model returned no usable candidate IDs; using search results directly"
        );
        return Ok((pick_first(candidates, remaining), Vec::new(), true));
    }
    let queries = value["queries"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok((ids, queries, false))
}

fn pick_first(candidates: &[YoutubeResponse], remaining: usize) -> Vec<String> {
    candidates
        .iter()
        .take(remaining)
        .map(YoutubeResponse::get_id)
        .collect()
}

fn candidate_json(response: &YoutubeResponse) -> Value {
    match response {
        YoutubeResponse::Video(video) => json!({
            "id": video.id,
            "title": video.name,
            "channel": video.channel,
            "duration_secs": video.duration,
        }),
        YoutubeResponse::Track(track) => json!({
            "id": track.id,
            "title": track.name,
            "artists": track.artists,
            "duration_secs": track.duration,
        }),
    }
}

fn sanitize_queries(queries: Vec<String>, tried: &HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for query in queries {
        let query = query.trim().to_string();
        let key = query.to_lowercase();
        if query.is_empty() || query.len() > 120 || tried.contains(&key) || !seen.insert(key) {
            continue;
        }
        out.push(query);
        if out.len() >= 4 {
            break;
        }
    }
    out
}

fn fallback_queries(genre: &str, tried: &HashSet<String>) -> Vec<String> {
    sanitize_queries(
        vec![
            genre.to_string(),
            format!("{genre} mix"),
            format!("{genre} playlist"),
            format!("{genre} best songs"),
        ],
        tried,
    )
}

fn response_preview(text: &str) -> String {
    const LIMIT: usize = 500;
    let text = text.trim();
    let mut preview: String = text.chars().take(LIMIT).collect();
    if text.chars().count() > LIMIT {
        preview.push_str("...");
    }
    preview
}

fn extract_json(text: &str) -> Option<Value> {
    let text = text.trim();
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        for (start, _) in text.match_indices(open) {
            if let Some(end) = matching_delimiter(text, start, open, close)
                && let Ok(value) = serde_json::from_str(&text[start..=end])
            {
                return Some(value);
            }
        }
    }
    None
}

fn matching_delimiter(text: &str, start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in text[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(start + offset);
            }
        }
    }
    None
}
