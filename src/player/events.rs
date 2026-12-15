use crate::ai_playlist::AiPlaylistTask;
use crate::app::midi::{MidiRuntime, u32_to_midi};
use crate::app::{AppAction, AudioFormat, Format, YoutubeAPI, YoutubeResponse};
use crate::cli::Cli;
use crate::mpv::MpvIpc;
use crate::playlist::{Playlist, PlaylistItem};
use crate::search::{SearchTask, SuggestCursor, SuggestTask, ThumbTask};
use crate::sidebar::Sidebar;
use crate::ui;
use anyhow::Result;
use lofty::file::TaggedFile;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::widgets::ListState;
use ratatui_image::picker;
use serde_json::json;
use std::ops::ControlFlow;

use std::path::Path;
use tracing::{debug, error, info, warn};

use super::Player;

impl Player {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_popup_event(
        &mut self,
        response: &mut Option<YoutubeResponse>,
        mpv: &mut MpvIpc,
        open_popup: &mut bool,
        videos_list: &mut Vec<(String, YoutubeResponse)>,
        selected_list_item: &mut ListState,
        popup_query: &mut String,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        audio_only: bool,
        picker: Option<&picker::Picker>,
        playlist: &mut Playlist,
        search_task: &mut Option<SearchTask>,
        search_error: &mut Option<String>,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        // Item under the cursor when the input is empty: `p` appends it to
        // the playlist instead of being typed. Otherwise `p` types normally.
        let picked = if popup_query.is_empty() {
            selected_list_item
                .selected()
                .and_then(|i| videos_list.get(i))
                .map(|v| v.1.clone())
        } else {
            None
        };
        // NOTE: `p` with a picked item is the playlist shortcut below, not text.
        if let KeyCode::Char(ch) = key.code
            && (ch != 'p' || picked.is_none())
        {
            popup_query.push(ch);
        }
        if key.code == KeyCode::Backspace {
            if key.modifiers == KeyModifiers::CONTROL {
                popup_query.clear();
            } else {
                popup_query.pop();
            }
        }
        if key.code == KeyCode::Tab {
            // Switch the search source only: mpv keeps playing untouched.
            // Audio-only vs video is controlled from the setup menu.
            match self.api {
                Some(YoutubeAPI::Music) => self.api = Some(YoutubeAPI::Video),
                Some(YoutubeAPI::Video) => self.api = Some(YoutubeAPI::Music),
                None => self.api = Some(YoutubeAPI::Video),
            }
            // Drop results from the other source, but keep the query text
            // so Enter re-runs it right away.
            videos_list.clear();
            selected_list_item.select(None);
            search_error.take();
            if let Some(task) = search_task.take() {
                task.abort();
            }
        }
        if key.code == KeyCode::Up {
            selected_list_item.select_previous();
        }
        if key.code == KeyCode::Down {
            selected_list_item.select_next();
        }
        if key.code == KeyCode::Esc {
            if let Some(task) = search_task.take() {
                task.abort();
            }
            *open_popup = false;
            selected_list_item.select(None);
        }
        if key.code == KeyCode::Enter {
            if let Some(selected) = selected_list_item.selected()
                && popup_query.is_empty()
            {
                if let Some(vid) = videos_list.get(selected).map(|v| v.1.clone()) {
                    popup_query.clear();
                    Self::play_stream(response, mpv, img, &self.args, vid, audio_only, picker)
                        .await;
                    // Back to the Player view (gauge + info panel).
                    videos_list.clear();
                    selected_list_item.select(None);
                    *open_popup = false;
                }
            } else if !popup_query.is_empty() {
                // Search in the background: the TUI keeps rendering and
                // stays responsive while rustypipe works.
                if search_task.is_none()
                    && let Some(api) = self.api
                {
                    debug!(query = %popup_query, ?api, "popup: spawning background search");
                    videos_list.clear();
                    selected_list_item.select(None);
                    search_error.take();
                    let query = popup_query.clone();
                    *search_task = Some(tokio::spawn(crate::search::run_search(api, query)));
                }
            }
        }
        // `p` appends the picked result to the playlist (a typed `p`
        // still goes to the query above when nothing is picked).
        // The first entry starts playing right away.
        if key.code == KeyCode::Char('p')
            && let Some(vid) = picked
        {
            let first = playlist.is_empty();
            playlist.add(PlaylistItem::Stream(Box::new(vid.clone())));
            debug!(first, "popup: added entry to playlist");
            if first {
                playlist.set_position(playlist.len() - 1);
                Self::play_stream(response, mpv, img, &self.args, vid, audio_only, picker).await;
                videos_list.clear();
                selected_list_item.select(None);
                *open_popup = false;
            }
        }
    }

    fn clipboard(text: &str) -> Result<()> {
        terminal_clipboard::set_string(text)
            .map_err(|e| anyhow::anyhow!("Clipboard error: {:?}", e))?;
        Ok(())
    }
    fn get_video_url(video_id: impl Into<String>) -> String {
        format!("https://www.youtube.com/watch?v={}", video_id.into())
    }
    /// Play the entry queued after what's currently playing (wraparound,
    /// forever). Only when the current track/ file is itself queued.
    /// Returns true when something was loaded.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn play_next_queued(
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        args: &Cli,
        playlist: &mut Playlist,
        audio_only: bool,
        picker: Option<&picker::Picker>,
    ) -> bool {
        let current_key: Option<String> = response
            .as_ref()
            .map(|r| r.get_id())
            .or_else(|| file.as_ref().map(|f| PlaylistItem::file_id(&f.1)));
        if let Some(key) = current_key
            && let Some(pos) = playlist.next_index(&key)
            && let Some(item) = playlist.get(pos).cloned()
        {
            Self::play_item(response, file, mpv, img, args, item, audio_only, picker).await;
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_playback_event(
        &mut self,
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        pause_state: &mut bool,
        open_popup: &mut bool,
        event: ratatui::crossterm::event::Event,
        empty_player: bool,
        midi: &mut MidiRuntime,
        mpv_vol: &f64,
        sidebar: &mut Sidebar,
        output_dir: &Path,
        transcript: &mut ui::TranscriptState,
        setup: &mut ui::SetupState,
        audio_device_names: &mut Vec<String>,
        playlist: &mut Playlist,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        audio_only: bool,
        picker: Option<&picker::Picker>,
        suggestion: &mut ui::SuggestionState,
        sugg_task: &mut Option<SuggestTask>,
        sugg_error: &mut Option<String>,
    ) -> ControlFlow<()> {
        let Some(key) = event.as_key_press_event() else {
            return ControlFlow::Continue(());
        };
        if key.code == KeyCode::Char('q') {
            return ControlFlow::Break(());
        }
        if key.code == KeyCode::Char('y')
            && let Some(res) = response
        {
            let current_url = Self::get_video_url(res.get_id());
            if let Err(e) = Self::clipboard(&current_url) {
                warn!(error = %e, "player: clipboard copy failed");
            }
        }
        // Download the current stream in the background (player format).
        // The file shows up in the download sidebar once finished.
        if key.code == KeyCode::Char('d')
            && let Some(res) = response
        {
            let video_id = res.get_id();
            let video_name = res.get_name();
            let format = match self.action {
                AppAction::Player { format } | AppAction::Download { format } => format,
                _ => Format::Audio {
                    format: AudioFormat::MP3,
                },
            };
            let args = self.args.clone();
            info!(?video_id, ?format, "player: background download started");
            tokio::spawn(async move {
                if !crate::download::libraries_exist(&args)
                    && let Err(e) = crate::download::install_lib(&args).await
                {
                    error!(?e, "player: background download lib install failed");
                    return;
                }
                let outcome = match format {
                    Format::Audio { format } => {
                        crate::download::download_audio(video_id, &video_name, format, &args).await
                    }
                    Format::Video { format } => {
                        crate::download::download_video(&video_id, &video_name, format, &args).await
                    }
                };
                match outcome {
                    Ok(()) => info!("player: background download finished"),
                    Err(e) => error!(?e, "player: background download failed"),
                }
            });
        }
        // Suggestion screen for the current stream (same-type related
        // items). Fetched in the background, like search.
        if key.code == KeyCode::Char('s') {
            if suggestion.open {
                if let Some(task) = sugg_task.take() {
                    task.abort();
                }
                suggestion.open = false;
                suggestion.loading = false;
            } else {
                *open_popup = false;
                suggestion.open = true;
                suggestion.selected = 0;
                suggestion.scrolltop = 0;
                suggestion.items.clear();
                suggestion.thumbs.clear();
                sugg_error.take();
                if let Some(res) = response {
                    let api = match res {
                        YoutubeResponse::Video(_) => YoutubeAPI::Video,
                        YoutubeResponse::Track(_) => YoutubeAPI::Music,
                    };
                    suggestion.api = Some(api);
                    suggestion.title = res.get_name();
                    suggestion.notice.clear();
                    suggestion.loading = true;
                    let id = res.get_id();
                    debug!(?api, ?id, "player: spawning suggestions fetch");
                    *sugg_task = Some(tokio::spawn(crate::search::run_suggestions(api, id)));
                } else {
                    suggestion.api = None;
                    suggestion.title.clear();
                    suggestion.notice = "Play a stream first".to_string();
                    suggestion.loading = false;
                }
            }
        }
        if key.code == KeyCode::Char(' ') {
            *pause_state = !*pause_state;
            if let Err(e) = mpv.set_prop("pause", pause_state).await {
                warn!(error = %e, "player: failed to toggle pause");
            }
        }
        if key.code == KeyCode::Right
            && let Err(e) = mpv.send_command(json!(["seek", "5", "relative"])).await
        {
            warn!(error = %e, "player: seek forward failed");
        }
        if key.code == KeyCode::Left
            && let Err(e) = mpv.send_command(json!(["seek", "-5", "relative"])).await
        {
            warn!(error = %e, "player: seek backward failed");
        }
        if key.code == KeyCode::Home
            && let Err(e) = mpv.send_command(json!(["seek", 0, "absolute"])).await
        {
            warn!(error = %e, "player: seek to start failed");
        }
        if key.code == KeyCode::End
            && !Self::play_next_queued(
                response, file, mpv, img, &self.args, playlist, audio_only, picker,
            )
            .await
        {
            // Nothing queued after this track: stop playback.
            if let Err(e) = mpv.send_command(json!(["stop"])).await {
                warn!(error = %e, "player: failed to stop playback");
            }
        }
        if key.code == KeyCode::Up {
            if let Err(e) = mpv.send_command(json!(["add", "volume", "5"])).await {
                warn!(error = %e, "player: volume up failed");
            }
            if let Some(out_midi_connection) = &mut midi.conn_out
                && let Err(e) = out_midi_connection.send(&[224, 0, u32_to_midi(*mpv_vol as u32)])
            {
                warn!(error = %e, "player: MIDI volume sync failed");
            }
        }
        if key.code == KeyCode::Down {
            if let Err(e) = mpv.send_command(json!(["add", "volume", "-5"])).await {
                warn!(error = %e, "player: volume down failed");
            }
            if let Some(out_midi_connection) = &mut midi.conn_out
                && let Err(e) = out_midi_connection.send(&[224, 0, u32_to_midi(*mpv_vol as u32)])
            {
                warn!(error = %e, "player: MIDI volume sync failed");
            }
        }
        if key.code == KeyCode::Char('D') {
            sidebar.toggle(output_dir);
        }
        if (response.is_some() | empty_player) && key.code == KeyCode::Char('o') {
            if self.api.is_none() {
                self.api = Some(YoutubeAPI::Video);
            }
            *open_popup = !*open_popup;
        }
        // Playlist sidebar (play queue).
        if key.code == KeyCode::Char('P') {
            playlist.toggle();
        }
        // Transcript menu for the current stream: pick a track first.
        if key.code == KeyCode::Char('t')
            && let Some(res) = response
        {
            let video_id = res.get_id();
            transcript.open = true;
            transcript.title = res.get_name();
            transcript.picking = true;
            transcript.filter.clear();
            transcript.filtering = false;
            transcript.sel = 0;
            transcript.lines.clear();
            transcript.summary.clear();
            transcript.summary_scroll = 0;
            transcript.summarizing = false;
            transcript.tab = ui::TranscriptTab::Script;
            transcript.selected = None;
            transcript.list_error.clear();
            match crate::transcript::list_transcript_tracks(&video_id, &self.args).await {
                Ok(tracks) => {
                    if tracks.is_empty() {
                        transcript.list_error =
                            "No transcripts available for this video".to_string();
                    } else {
                        transcript.tracks = tracks;
                    }
                }
                Err(e) => {
                    transcript.list_error = format!("Transcript list failed: {e:#}");
                }
            }
        }
        // Setup menu: MIDI ports + mpv audio output + playback mode.
        if key.code == KeyCode::Char('e') {
            setup.open = true;
            Self::refresh_setup(setup, mpv, audio_device_names, audio_only).await;
        }
        ControlFlow::Continue(())
    }

    /// Handle key events when the playlist sidebar is open.
    /// `j/k` select, `d` removes, `Shift+J/K` reorders, `Enter` plays, `Esc` closes.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_playlist_event(
        playlist: &mut Playlist,
        playlist_ai: &mut ui::PlaylistAiState,
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        audio_only: bool,
        picker: Option<&picker::Picker>,
        args: &Cli,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('P') => {
                playlist.toggle();
            }
            KeyCode::Char('a') => playlist_ai.open(),
            KeyCode::Up | KeyCode::Char('k') => playlist.select_prev(),
            KeyCode::Down | KeyCode::Char('j') => playlist.select_next(),
            KeyCode::Char('K') => playlist.move_selected(-1),
            KeyCode::Char('J') => playlist.move_selected(1),
            KeyCode::Char('d') => playlist.remove_selected(),
            KeyCode::Enter => {
                if let Some(item) = playlist.current().cloned() {
                    playlist.set_position(playlist.selected_index());
                    Self::play_item(response, file, mpv, img, args, item, audio_only, picker).await;
                }
            }
            _ => {}
        }
    }

    /// Handle the AI playlist form: edit Genre/Entries, submit, or cancel.
    pub(super) fn handle_playlist_ai_event(
        state: &mut ui::PlaylistAiState,
        api: Option<YoutubeAPI>,
        playlist: &Playlist,
        task: &mut Option<AiPlaylistTask>,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        if state.loading {
            if key.code == KeyCode::Esc {
                if let Some(task) = task.take() {
                    task.abort();
                }
                state.loading = false;
                state.notice = "Cancelled".to_string();
            }
            return;
        }
        match key.code {
            KeyCode::Esc => state.close(),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                let focus_entries = state.field == ui::PlaylistAiField::Genre;
                state.field = match state.field {
                    ui::PlaylistAiField::Genre => ui::PlaylistAiField::Entries,
                    ui::PlaylistAiField::Entries => ui::PlaylistAiField::Genre,
                };
                if focus_entries {
                    state.entries_fresh = true;
                }
            }
            KeyCode::Backspace => {
                let field = match state.field {
                    ui::PlaylistAiField::Genre => &mut state.genre,
                    ui::PlaylistAiField::Entries => {
                        state.entries_fresh = false;
                        &mut state.entries
                    }
                };
                field.pop();
            }
            KeyCode::Char(c) => match state.field {
                ui::PlaylistAiField::Genre => state.genre.push(c),
                ui::PlaylistAiField::Entries if c.is_ascii_digit() && state.entries.len() < 2 => {
                    if state.entries_fresh {
                        state.entries.clear();
                        state.entries_fresh = false;
                    }
                    state.entries.push(c);
                }
                ui::PlaylistAiField::Entries => {}
            },
            KeyCode::Enter => {
                let genre = state.genre.trim().to_string();
                if genre.is_empty() {
                    state.notice = "Enter a genre or vibe first.".to_string();
                    return;
                }
                let Some(count) = state
                    .entries
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|count| (1..=50).contains(count))
                else {
                    state.notice = "Entries must be a number from 1 to 50.".to_string();
                    return;
                };
                state.loading = true;
                state.notice.clear();
                debug!(genre, count, "ai_playlist: starting generation");
                *task = Some(tokio::spawn(crate::ai_playlist::generate(
                    genre,
                    count,
                    api.unwrap_or_default(),
                    playlist.ids(),
                )));
            }
            _ => {}
        }
    }

    /// (Re)fetch suggestions for `id`, replacing the list.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_suggest_fetch(
        suggestion: &mut ui::SuggestionState,
        sugg_task: &mut Option<SuggestTask>,
        sugg_error: &mut Option<String>,
        sugg_cursor: &mut Option<SuggestCursor>,
        sugg_append: &mut bool,
        thumb_task: &mut Option<ThumbTask>,
        api: YoutubeAPI,
        id: String,
    ) {
        if let Some(task) = sugg_task.take() {
            task.abort();
        }
        if let Some(task) = thumb_task.take() {
            task.abort();
        }
        sugg_error.take();
        suggestion.api = Some(api);
        suggestion.items.clear();
        suggestion.thumbs.clear();
        suggestion.selected = 0;
        suggestion.scrolltop = 0;
        suggestion.loading = true;
        *sugg_cursor = None;
        *sugg_append = false;
        debug!(?api, ?id, "suggestion: spawning fetch");
        *sugg_task = Some(tokio::spawn(crate::search::run_suggestions(api, id)));
    }

    /// Fetch the next page when the selection nears the bottom.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn maybe_fetch_more_suggestions(
        suggestion: &mut ui::SuggestionState,
        sugg_task: &mut Option<SuggestTask>,
        sugg_cursor: &mut Option<SuggestCursor>,
        sugg_append: &mut bool,
    ) {
        if sugg_task.is_some() || suggestion.items.is_empty() {
            return;
        }
        if suggestion.selected + 2 < suggestion.items.len() {
            return;
        }
        if let Some(cursor) = sugg_cursor.clone() {
            debug!("suggestion: fetching next page");
            *sugg_append = true;
            suggestion.loading = true;
            *sugg_task = Some(tokio::spawn(crate::search::run_suggest_more(cursor)));
        }
    }

    /// Handle key events when the suggestion screen is open: 2D grid nav,
    /// Enter plays, p queues, Tab switches Music/Video + refetch.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_suggestion_event(
        suggestion: &mut ui::SuggestionState,
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        audio_only: bool,
        picker: Option<&picker::Picker>,
        playlist: &mut Playlist,
        args: &Cli,
        sugg_task: &mut Option<SuggestTask>,
        sugg_error: &mut Option<String>,
        sugg_cursor: &mut Option<SuggestCursor>,
        sugg_append: &mut bool,
        thumb_task: &mut Option<ThumbTask>,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('s') => {
                if let Some(task) = sugg_task.take() {
                    task.abort();
                }
                if let Some(task) = thumb_task.take() {
                    task.abort();
                }
                suggestion.open = false;
                suggestion.loading = false;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                suggestion.selected =
                    ui::grid_move(suggestion.selected, suggestion.items.len(), 0, -1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                suggestion.selected =
                    ui::grid_move(suggestion.selected, suggestion.items.len(), 0, 1);
                Self::maybe_fetch_more_suggestions(suggestion, sugg_task, sugg_cursor, sugg_append);
            }
            KeyCode::Left | KeyCode::Char('h') => {
                suggestion.selected =
                    ui::grid_move(suggestion.selected, suggestion.items.len(), -1, 0);
            }
            KeyCode::Right | KeyCode::Char('l') => {
                suggestion.selected =
                    ui::grid_move(suggestion.selected, suggestion.items.len(), 1, 0);
                Self::maybe_fetch_more_suggestions(suggestion, sugg_task, sugg_cursor, sugg_append);
            }
            KeyCode::Enter => {
                if let Some((_, vid)) = suggestion.items.get(suggestion.selected).cloned() {
                    Self::play_item(
                        response,
                        file,
                        mpv,
                        img,
                        args,
                        PlaylistItem::Stream(Box::new(vid)),
                        audio_only,
                        picker,
                    )
                    .await;
                }
            }
            KeyCode::Char('p') => {
                if let Some((_, vid)) = suggestion.items.get(suggestion.selected).cloned() {
                    let first = playlist.is_empty();
                    playlist.add(PlaylistItem::Stream(Box::new(vid.clone())));
                    debug!(first, "suggestion: added entry to playlist");
                    if first {
                        playlist.set_position(playlist.len() - 1);
                        Self::play_stream(response, mpv, img, args, vid, audio_only, picker).await;
                    }
                }
            }
            KeyCode::Tab => {
                if let Some(res) = response {
                    let api = match suggestion.api {
                        Some(YoutubeAPI::Music) => YoutubeAPI::Video,
                        _ => YoutubeAPI::Music,
                    };
                    Self::start_suggest_fetch(
                        suggestion,
                        sugg_task,
                        sugg_error,
                        sugg_cursor,
                        sugg_append,
                        thumb_task,
                        api,
                        res.get_id(),
                    );
                } else {
                    suggestion.notice = "Play a stream first".to_string();
                }
            }
            _ => {}
        }
    }

    /// Handle key events when the sidebar is open.
    /// `Enter` loads the selected file into the player, `p` appends it to
    /// the playlist (autoplay when first). Transcript files open in the
    /// transcript view instead of playing.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn handle_sidebar_event(
        &mut self,
        sidebar: &mut Sidebar,
        mpv: &mut MpvIpc,
        output_dir: &Path,
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        picker: Option<&picker::Picker>,
        playlist: &mut Playlist,
        transcript: &mut ui::TranscriptState,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('D') => {
                if sidebar.confirm_delete {
                    sidebar.confirm_delete = false;
                } else {
                    sidebar.open = false;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                sidebar.up();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                sidebar.down();
            }
            KeyCode::Enter => {
                if let Some(path) = sidebar.selected() {
                    if crate::transcript::is_transcript_file(path) {
                        crate::transcript::open_transcript_file(transcript, path);
                        sidebar.open = false;
                    } else {
                        let path_str = path.to_string_lossy().to_string();
                        self.start_path = Some(path_str.clone());
                        Self::play_file(response, file, mpv, img, path_str, picker).await;
                        sidebar.open = false;
                    }
                }
            }
            KeyCode::Char('p') => {
                if let Some(path) = sidebar.selected() {
                    let path_str = path.to_string_lossy().to_string();
                    if Self::probe_file(Path::new(&path_str)).is_some() {
                        let first = playlist.is_empty();
                        playlist.add(PlaylistItem::File(path_str.clone()));
                        debug!(path = %path_str, first, "sidebar: added file to playlist");
                        if first {
                            playlist.set_position(playlist.len() - 1);
                            self.start_path = Some(path_str.clone());
                            Self::play_file(response, file, mpv, img, path_str, picker).await;
                            sidebar.open = false;
                        }
                    } else {
                        warn!(path = %path_str, "sidebar: unreadable file, not queued");
                    }
                }
            }
            KeyCode::Char('r') => {
                sidebar.refresh(output_dir);
            }
            KeyCode::Char('d') => {
                if sidebar.selected().is_some() {
                    sidebar.confirm_delete = true;
                }
            }
            KeyCode::Char('y') => {
                if sidebar.confirm_delete {
                    sidebar.confirm_delete = false;
                    if let Some(path) = sidebar.selected() {
                        let path_str = path.to_string_lossy().to_string();
                        match std::fs::remove_file(path) {
                            Ok(()) => {
                                debug!(path = %path_str, "sidebar: deleted file");
                                sidebar.refresh(output_dir);
                            }
                            Err(e) => error!(?e, path = %path_str, "sidebar: delete failed"),
                        }
                    }
                }
            }
            KeyCode::Char('n') => {
                sidebar.confirm_delete = false;
            }
            _ => {}
        }
    }

    /// Handle key events when the transcript menu is open.
    /// Picking level: choose a track (`/` filters). Reading level: switch
    /// between the Script and AI Summary tabs with `Tab`, scroll the active
    /// tab with `j/k`, reload with `r`, and start a summary with `s`.
    /// `Esc` goes back a level.
    pub(super) async fn handle_transcript_event(
        transcript: &mut ui::TranscriptState,
        response: &Option<YoutubeResponse>,
        args: &Cli,
        summary_task: &mut Option<crate::transcript::SummaryTask>,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        if transcript.picking {
            Self::handle_transcript_pick(transcript, response, args, event).await;
            return;
        }
        match key.code {
            KeyCode::Esc => {
                transcript.picking = true;
            }
            KeyCode::Tab => transcript.next_tab(),
            KeyCode::Up | KeyCode::Char('k') => transcript.scroll_active(-1),
            KeyCode::Down | KeyCode::Char('j') => transcript.scroll_active(1),
            KeyCode::Home => transcript.scroll_active_to(false),
            KeyCode::End => transcript.scroll_active_to(true),
            // Retry loading the selected track.
            KeyCode::Char('r') => {
                if let Some(track) = transcript.selected.clone()
                    && let Some(res) = response
                {
                    Self::load_transcript_track(transcript, &res.get_id(), args, &track).await;
                }
            }
            // Summarize the loaded script with the configured AI provider
            // in the background so the TUI stays responsive.
            KeyCode::Char('s') if !transcript.summarizing && !transcript.lines.is_empty() => {
                if let Some(task) = summary_task.take() {
                    task.abort();
                }
                transcript.summarizing = true;
                transcript.summary.clear();
                transcript.summary_scroll = 0;
                transcript.tab = ui::TranscriptTab::Summary;
                *summary_task = Some(crate::transcript::spawn_summarize(transcript.lines.clone()));
                debug!("transcript: background summarize started");
            }
            _ => {}
        }
    }

    /// Picking level of the transcript menu: navigate, `/`-filter, load.
    pub(super) async fn handle_transcript_pick(
        transcript: &mut ui::TranscriptState,
        response: &Option<YoutubeResponse>,
        args: &Cli,
        event: &ratatui::crossterm::event::Event,
    ) {
        let Some(key) = event.as_key_press_event() else {
            return;
        };
        let visible_len = transcript.visible_tracks().len();
        let max_sel = visible_len.saturating_sub(1);
        transcript.sel = transcript.sel.min(max_sel);
        match key.code {
            KeyCode::Esc => {
                if transcript.filtering {
                    transcript.filtering = false;
                } else {
                    transcript.open = false;
                }
            }
            KeyCode::Char('/') => {
                transcript.filtering = !transcript.filtering;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                transcript.sel = transcript.sel.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                transcript.sel = (transcript.sel + 1).min(max_sel);
            }
            KeyCode::Backspace => {
                if transcript.filtering {
                    if key.modifiers.contains(KeyModifiers::CONTROL) {
                        transcript.filter.clear();
                    } else {
                        transcript.filter.pop();
                    }
                    transcript.sel = 0;
                }
            }
            KeyCode::Enter => {
                if let Some(track) = transcript
                    .visible_tracks()
                    .get(transcript.sel)
                    .map(|t| (*t).clone())
                    && let Some(res) = response
                {
                    Self::load_transcript_track(transcript, &res.get_id(), args, &track).await;
                }
            }
            _ => {}
        }
        // Typing while filtering narrows the list (handled after match so
        // that `/`, Esc and navigation above keep working).
        if transcript.filtering
            && let KeyCode::Char(ch) = key.code
            && ch != '/'
        {
            transcript.filter.push(ch);
            transcript.sel = 0;
        }
    }

    /// Fetch one picked track into the reading view.
    pub(super) async fn load_transcript_track(
        transcript: &mut ui::TranscriptState,
        video_id: &str,
        args: &Cli,
        track: &ui::TranscriptTrack,
    ) {
        transcript.lines = vec!["Loading transcript…".to_string()];
        transcript.summary.clear();
        transcript.summary_scroll = 0;
        transcript.summarizing = false;
        transcript.tab = ui::TranscriptTab::Script;
        transcript.scroll = 0;
        match crate::transcript::fetch_transcript_for(video_id, args, &track.lang).await {
            Ok((lang, lines)) => {
                debug!(count = lines.len(), "load_transcript_track: loaded");
                transcript.lang = lang;
                transcript.lines = lines;
                transcript.selected = Some(track.clone());
                transcript.picking = false;
            }
            Err(e) => {
                debug!(?e, "load_transcript_track: failed");
                transcript.list_error = format!("Transcript unavailable: {e:#}");
                transcript.picking = true;
            }
        }
    }
}
