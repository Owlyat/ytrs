use crate::ai_playlist::AiPlaylistTask;
use crate::app::midi::{
    MidiConfig, MidiRuntime, midi_input_names, midi_input_port_at, midi_output_names,
    midi_output_port_at, port_index_for,
};
use crate::app::{AppAction, LaunchOptions, YoutubeAPI, YoutubeResponse};
use crate::cli::{Cli, ImgProtocol};
use crate::config::Theme;
use crate::input::TextInput;
use crate::mpv::{MpvIpc, MpvSpawnOptions};
use crate::playlist::{Playlist, PlaylistItem};
use crate::search::{SearchTask, SuggestCursor, SuggestTask, ThumbTask};
use crate::sidebar::Sidebar;
use crate::spectrum::Spectrum;
use crate::ui;
use anyhow::Result;
use image::DynamicImage;
use lofty::file::TaggedFile;
use lofty::probe::Probe;
use midir::{MidiInput, MidiOutput};
use ratatui::crossterm::event::read;
use ratatui::widgets::ListState;
use ratatui_image::picker;
use serde_json::json;
use std::ops::ControlFlow;

mod events;
mod setup;
mod view;

use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{debug, error, info, warn};

use setup::SetupOutcome;
use view::{View, ViewFlags};

/// Player/hub configuration and TUI orchestration.
pub(crate) struct Player {
    api: Option<YoutubeAPI>,
    action: AppAction,
    args: Cli,
    start_path: Option<String>,
}

impl Player {
    pub(crate) async fn run(
        api: Option<YoutubeAPI>,
        action: AppAction,
        args: Cli,
        start_path: Option<String>,
        response: Option<YoutubeResponse>,
        thumbnail: Option<DynamicImage>,
        launch: LaunchOptions,
    ) {
        let mut player = Self {
            api,
            action,
            args,
            start_path,
        };
        let mut response = response;
        let mut thumbnail = thumbnail;
        player.run_tui(&mut response, &mut thumbnail, launch).await;
    }
    fn make_picker(pref: ImgProtocol) -> Option<picker::Picker> {
        // A failed query must not disable artwork: half-blocks work anywhere.
        let mut picker = picker::Picker::from_query_stdio().unwrap_or_else(|e| {
            warn!(?e, "picker: terminal query failed, using half-blocks");
            picker::Picker::halfblocks()
        });
        // WezTerm advertises Sixel, which often draws nothing there (notably
        // on Windows), so prefer its iTerm2 support. ratatui-image only does
        // this when WEZTERM_EXECUTABLE is set, which is not always the case.
        let wezterm = std::env::var("TERM_PROGRAM").is_ok_and(|t| t == "WezTerm");
        match pref {
            ImgProtocol::Halfblocks => picker.set_protocol_type(picker::ProtocolType::Halfblocks),
            ImgProtocol::Sixel => picker.set_protocol_type(picker::ProtocolType::Sixel),
            ImgProtocol::Kitty => picker.set_protocol_type(picker::ProtocolType::Kitty),
            ImgProtocol::Iterm2 => picker.set_protocol_type(picker::ProtocolType::Iterm2),
            ImgProtocol::Auto if wezterm => picker.set_protocol_type(picker::ProtocolType::Iterm2),
            ImgProtocol::Auto => {}
        }
        debug!(
            protocol = ?picker.protocol_type(),
            font_size = ?picker.font_size(),
            "picker: graphics protocol selected"
        );
        Some(picker)
    }

    /// Spawn mpv from launch options, apply the audio output device,
    /// and observe volume + playback-time + idle state.
    ///
    /// Video plays in mpv's own window (default vo); only `--embed` and an
    /// explicit `--vo` change the video output.
    async fn spawn_mpv(
        launch: &LaunchOptions,
        audio_only: bool,
        audio_device: Option<String>,
    ) -> Result<(
        MpvIpc,
        tokio::sync::watch::Receiver<f64>,
        tokio::sync::watch::Receiver<f64>,
        tokio::sync::watch::Receiver<bool>,
    )> {
        let mut opts = MpvSpawnOptions {
            ..Default::default()
        };
        // In embed mode, always enable video so a vo is used
        let spawn_audio_only = if launch.embed { false } else { audio_only };
        if spawn_audio_only {
            // Audio stays headless; mpv needs no video output.
        } else if launch.embed {
            // Embed owns the terminal: explicit vo (kitty default).
            opts.vo = Some(launch.vo.clone().unwrap_or_else(|| "kitty".to_string()));
        } else if let Some(vo) = launch.vo.clone() {
            // Plain video mode (own window): only an explicit --vo is passed.
            opts.vo = Some(vo);
        }
        let mut mpv = MpvIpc::spawn(&opts, spawn_audio_only).await?;
        debug!("run_tui: MPV spawned, applying audio output");
        if let Some(dev) = &audio_device
            && let Err(e) = mpv.set_prop("audio-device", dev).await
        {
            warn!(?e, ?dev, "spawn_mpv: could not apply audio-device");
        }
        let mpv_vol = mpv.observe_prop::<f64>("volume", 1.0).await?;
        let time_rx = mpv.observe_prop::<f64>("playback-time", 0.0).await?;
        let idle_rx = mpv.observe_prop::<bool>("idle-active", true).await?;
        Ok((mpv, mpv_vol, time_rx, idle_rx))
    }

    /// Load the current response or local file into a (fresh) mpv instance.
    async fn load_media(
        mpv: &mut MpvIpc,
        response: &Option<YoutubeResponse>,
        file: &Option<(TaggedFile, String)>,
        audio_only: bool,
        args: &Cli,
    ) {
        if let Some(res) = response {
            let video_id = res.get_id();
            let url = crate::download::resolve_stream_url(args, &video_id, audio_only).await;
            debug!(url = %url[..url.len().min(80)], "load_media: resolved stream URL");
            match mpv.send_command(json!(["loadfile", url])).await {
                Ok(val) => debug!(?val, "load_media: loadfile command succeeded"),
                Err(e) => error!(?e, "load_media: loadfile command FAILED"),
            }
        } else if let Some(file) = file {
            debug!(path = %file.1, "load_media: loading local file into MPV");
            if let Err(e) = mpv.send_command(json!(["loadfile", file.1])).await {
                error!(?e, "load_media: failed to load local file");
            }
        } else {
            debug!("load_media: empty player mode, no media to load");
        }
    }

    async fn run_tui(
        &mut self,
        response: &mut Option<YoutubeResponse>,
        opt_thumbnail: &mut Option<DynamicImage>,
        launch: LaunchOptions,
    ) {
        info!(
            ?launch,
            has_response = response.is_some(),
            "run_tui: starting"
        );
        // TUI first: launch options drive MPV, audio output and MIDI below.
        debug!("run_tui: initializing ratatui terminal");
        let mut term = ratatui::init();
        debug!(
            size = ?ratatui::crossterm::terminal::size(),
            "run_tui: terminal size"
        );
        // Single graphics-protocol query for this session (honors --img-protocol).
        let picker = Self::make_picker(launch.img_protocol);
        // Thumbnail / Album cover
        debug!("run_tui: setting up thumbnail");
        let mut img = if let Some(dyn_thumbnail) = &opt_thumbnail
            && let Some(picker) = picker.as_ref()
        {
            let protocol = picker.new_resize_protocol(dyn_thumbnail.clone());
            Some(protocol)
        } else {
            None
        };
        // MPV
        debug!("run_tui: checking for local file");
        let mut empty_player = false;
        let mut audio_file_error = None;
        let mut file: Option<(TaggedFile, String)> = self.get_file(
            &mut img,
            &mut empty_player,
            &mut audio_file_error,
            picker.as_ref(),
        );
        if file.is_none() && response.is_none() && !empty_player {
            // Opened for in-TUI search: don't crash, search from the player.
            warn!(
                ?audio_file_error,
                "run_tui: no media yet, opening empty player"
            );
            empty_player = true;
        }
        debug!(
            has_file = file.is_some(),
            empty_player,
            ?audio_file_error,
            "run_tui: file check result"
        );
        debug!("run_tui: spawning MPV");
        let mut audio_only = launch.audio_only;
        let mut current_audio_device = launch.audio_device.clone();
        let (mut mpv, mut mpv_vol, mut time_rx, mut idle_rx) =
            match Self::spawn_mpv(&launch, audio_only, current_audio_device.clone()).await {
                Ok(started) => started,
                Err(e) => {
                    error!(?e, "run_tui: could not spawn MPV");
                    ratatui::restore();
                    return;
                }
            };
        Self::load_media(&mut mpv, response, &file, audio_only, &self.args).await;
        // Embed mode: skip TUI, just wait for mpv to exit
        if launch.embed && !audio_only {
            debug!("run_tui: embed mode active, skipping TUI");
            println!("Playing in terminal... Press Ctrl+C to exit");
            while mpv.running().await {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            mpv.quit().await;
            ratatui::restore();
            return;
        }
        // MIDI runtime: ports saved in midi.toml are always opened. With `-m`,
        // a never-configured side also takes the first available port.
        // Reconfigurable at runtime in the setup menu (`e`), which persists.
        debug!("run_tui: initializing MIDI runtime");
        let mut midi = MidiRuntime::new();
        let saved = MidiConfig::load();
        if launch.midi || !saved.input.is_empty() || !saved.output.is_empty() {
            let in_names = midi_input_names();
            let out_names = midi_output_names();
            let in_sel = port_index_for(&in_names, &saved.input, 0);
            let out_sel = port_index_for(&out_names, &saved.output, 0);
            debug!(?saved, in_sel, out_sel, "run_tui: restored MIDI port config");
            // Empty = never configured: auto-connect only when asked with `-m`.
            let in_port = if saved.input.is_empty() && launch.midi {
                MidiInput::new("ytrs-midi-in")
                    .ok()
                    .and_then(|m| m.ports().first().cloned())
            } else {
                midi_input_port_at(in_sel)
            };
            let out_port = if saved.output.is_empty() && launch.midi {
                MidiOutput::new("ytrs-midi-out")
                    .ok()
                    .and_then(|m| m.ports().first().cloned())
            } else {
                midi_output_port_at(out_sel)
            };
            midi.connect_input(in_port);
            midi.connect_output(out_port);
            // The setup menu preselects saved ports via `refresh_setup`;
            // with no saved choice it keeps its default selection.
        }
        // App Setup
        debug!("run_tui: entering TUI main loop");
        let mut playback_time = 0.0;
        let mut vid_started = false;
        let mut loader = ui::Loader::default();
        let mut pause_state = false;
        let mut open_popup = false;
        let mut videos_list: Vec<(String, YoutubeResponse)> = Vec::new();
        let mut selected_list_item = ListState::default();
        let mut popup_query = TextInput::default();
        let mut search_task: Option<SearchTask> = None;
        let mut search_error: Option<String> = None;
        let mut suggestion = ui::SuggestionState::default();
        let mut sugg_task: Option<SuggestTask> = None;
        let mut sugg_error: Option<String> = None;
        let mut sugg_cursor: Option<SuggestCursor> = None;
        let mut sugg_append = false;
        let mut thumb_task: Option<ThumbTask> = None;
        let mut transcript = ui::TranscriptState::default();
        let mut summary_task: Option<crate::transcript::SummaryTask> = None;
        let mut setup = ui::SetupState::default();
        let mut playlist = Playlist::default();
        let mut playlist_ai = ui::PlaylistAiState::default();
        let mut ai_playlist_task: Option<AiPlaylistTask> = None;
        let mut audio_device_names: Vec<String> = Vec::new();
        // Last seen mpv idle state, for playlist auto-advance on track end.
        let mut was_idle = true;

        // Theme and sidebar
        let mut theme = Theme::load();
        let (_, output_dir) = crate::download::get_libs_path(&self.args);
        let mut sidebar = Sidebar::new();
        let mut spectrum = Spectrum::new(crate::download::get_libs(&self.args).ffmpeg);

        // TUI Main Loop
        debug!("player: entering TUI main loop");
        // With --no-art the artwork stays empty.
        let mut no_art_img: Option<ratatui_image::protocol::StatefulProtocol> = None;
        loop {
            if let Some(v) = midi.volume_rx.try_iter().last() {
                // v is from 0 to 130
                if let Err(e) = mpv.send_command(json!(["set_property", "volume", v])).await {
                    warn!(?e, "midi: could not set volume");
                }
            }
            if let Ok(()) = midi.pause_rx.try_recv() {
                pause_state = !pause_state;
                if let Err(e) = mpv.set_prop("pause", pause_state).await {
                    warn!(?e, "midi: could not toggle pause");
                }
            }
            if !mpv.running().await {
                break;
            }
            match time_rx.has_changed() {
                Ok(true) => playback_time = *time_rx.borrow(),
                Ok(false) => {}
                Err(_) => break,
            }
            if playback_time == 0.0 && !vid_started {
                vid_started = true;
            }
            // Track ended (mpv went idle): advance in the playlist with
            // wraparound, forever. Only when playing a queued entry.
            if idle_rx.has_changed().is_err() {
                break;
            }
            let idle_now = *idle_rx.borrow();
            if !was_idle
                && idle_now
                && Self::play_next_queued(
                    response,
                    &mut file,
                    &mut mpv,
                    &mut img,
                    &self.args,
                    &mut playlist,
                    audio_only,
                    picker.as_ref(),
                )
                .await
            {
                debug!("playlist: track ended, advancing");
            }
            was_idle = idle_now;

            // Background search finished: collect without blocking.
            // `await` on a finished JoinHandle returns immediately.
            if search_task.as_ref().is_some_and(|task| task.is_finished())
                && let Some(task) = search_task.take()
            {
                match task.await {
                    Ok(Ok(items)) => {
                        debug!(count = items.len(), "run_tui: background search done");
                        videos_list = items;
                        selected_list_item.select(videos_list.first().map(|_| 0));
                        popup_query.clear();
                        search_error = None;
                    }
                    Ok(Err(e)) => {
                        warn!(?e, "run_tui: background search failed");
                        search_error = Some(e);
                    }
                    Err(e) => {
                        debug!(?e, "run_tui: background search cancelled");
                        search_error = None;
                    }
                }
            }

            // Background suggestions finished: collect without blocking.
            if sugg_task.as_ref().is_some_and(|task| task.is_finished())
                && let Some(task) = sugg_task.take()
            {
                match task.await {
                    Ok(Ok(page)) => {
                        debug!(count = page.rows.len(), "run_tui: suggestions done");
                        if sugg_append {
                            suggestion.items.extend(page.rows);
                        } else {
                            suggestion.items = page.rows;
                            suggestion.selected = 0;
                            suggestion.scrolltop = 0;
                            suggestion.thumbs.clear();
                        }
                        sugg_append = false;
                        sugg_cursor = page.cursor;
                        sugg_error = None;
                        suggestion.loading = false;
                        crate::search::spawn_missing_thumbs(&suggestion, &mut thumb_task);
                    }
                    Ok(Err(e)) => {
                        warn!(?e, "run_tui: suggestions failed");
                        sugg_error = Some(e);
                        suggestion.loading = false;
                    }
                    Err(e) => {
                        debug!(?e, "run_tui: suggestions cancelled");
                        sugg_error = None;
                        suggestion.loading = false;
                    }
                }
            }

            // Background thumbnails finished: build protocols on this thread.
            if thumb_task.as_ref().is_some_and(|task| task.is_finished())
                && let Some(task) = thumb_task.take()
                && let Ok(done) = task.await
            {
                if let Some(picker) = picker.as_ref() {
                    for (id, img) in done {
                        suggestion
                            .thumbs
                            .insert(id, picker.new_resize_protocol(img));
                    }
                }
                if suggestion.thumbs.len() > 150 {
                    let live: std::collections::HashSet<&String> = suggestion
                        .items
                        .iter()
                        .map(|(_, res)| match res {
                            YoutubeResponse::Video(v) => &v.id,
                            YoutubeResponse::Track(t) => &t.id,
                        })
                        .collect();
                    suggestion.thumbs.retain(|id, _| live.contains(id));
                }
            }

            // AI playlist generation finished: append entries, then collect
            // the result without blocking the event loop.
            if ai_playlist_task
                .as_ref()
                .is_some_and(|task| task.is_finished())
                && let Some(task) = ai_playlist_task.take()
            {
                match task.await {
                    Ok(Ok(result)) => {
                        let was_empty = playlist.is_empty();
                        let start = playlist.len();
                        let count = result.entries.len();
                        let requested =
                            playlist_ai.entries.text().trim().parse::<usize>().unwrap_or(count);
                        for entry in result.entries {
                            playlist.add(PlaylistItem::Stream(Box::new(entry)));
                        }
                        playlist_ai.loading = false;
                        if let Some(warning) = result.warning {
                            playlist_ai.notice = warning;
                            let remaining = requested.saturating_sub(count);
                            if remaining > 0 {
                                playlist_ai.entries.set(remaining.to_string());
                                playlist_ai.entries_fresh = true;
                            }
                        } else {
                            playlist_ai.close();
                        }
                        if was_empty && let Some(item) = playlist.get(start).cloned() {
                            playlist.set_position(start);
                            Self::play_item(
                                response,
                                &mut file,
                                &mut mpv,
                                &mut img,
                                &self.args,
                                item,
                                audio_only,
                                picker.as_ref(),
                            )
                            .await;
                        }
                        debug!(count, "run_tui: AI playlist generated");
                    }
                    Ok(Err(e)) => {
                        warn!(?e, "run_tui: AI playlist generation failed");
                        playlist_ai.loading = false;
                        playlist_ai.notice = e;
                    }
                    Err(e) => {
                        warn!(?e, "run_tui: AI playlist task failed");
                        playlist_ai.loading = false;
                        playlist_ai.notice = "AI playlist generation failed.".to_string();
                    }
                }
            }

            // Background AI summary finished: show it in the dedicated tab.
            if summary_task
                .as_ref()
                .is_some_and(|task| task.is_finished())
                && let Some(task) = summary_task.take()
            {
                transcript.summarizing = false;
                match task.await {
                    Ok(Ok((model, text))) => {
                        let mut out = vec![format!("Model: {model}")];
                        out.extend(text.lines().map(str::to_string));
                        transcript.summary = out;
                    }
                    Ok(Err(e)) => {
                        transcript.summary = vec![format!("Summarize failed: {e}")];
                    }
                    Err(e) => {
                        debug!(?e, "run_tui: summary task cancelled");
                        transcript.summary = vec!["Summarize cancelled".to_string()];
                    }
                }
                transcript.summary_scroll = 0;
                debug!(lines = transcript.summary.len(), "run_tui: summary done");
            }

            // Local file without artwork: analyse it for the spectrum bars.
            let bars_for = match (&response, &file) {
                (None, Some((_, path))) if img.is_none() || launch.no_art => Some(path.as_str()),
                _ => None,
            };
            spectrum.update(bars_for).await;

            if let Err(e) = term.draw(|f| {
                let mut ctx = ui::DrawCtx {
                    playback: ui::Playback {
                        time: playback_time,
                        started: vid_started,
                        volume: *mpv_vol.borrow(),
                    },
                    loader: &mut loader,
                    search_open: open_popup,
                    search: ui::SearchView {
                        results: &videos_list,
                        selected: &mut selected_list_item,
                        query: &popup_query,
                        api: self.api,
                        searching: search_task.is_some(),
                        notice: search_error.as_deref().unwrap_or(""),
                    },
                    transcript: &transcript,
                    setup: &setup,
                    suggestion: &mut suggestion,
                    playlist: &playlist,
                    playlist_ai: &mut playlist_ai,
                    media: ui::Media::from_parts(response, &file, empty_player),
                    artwork: if launch.no_art {
                        &mut no_art_img
                    } else {
                        &mut img
                    },
                    spectrum: bars_for.is_some().then_some(&mut spectrum),
                    theme: &theme,
                    sidebar: &mut sidebar,
                };
                ui::draw_screen(&mut ctx, f);
            }) {
                error!(?e, "run_tui: terminal draw failed");
                break;
            }
            let event_happened = ratatui::crossterm::event::poll(Duration::from_millis(50))
                .is_ok_and(|event_happened| event_happened);
            if event_happened {
                let event = match read() {
                    Ok(event) => event,
                    Err(e) => {
                        warn!(?e, "run_tui: terminal read failed");
                        continue;
                    }
                };
                let view = View::from_flags(ViewFlags {
                    setup: setup.open,
                    transcript: transcript.open,
                    suggestion: suggestion.open,
                    playlist: playlist.open,
                    sidebar: sidebar.open,
                    search: open_popup,
                });
                if playlist_ai.open {
                    Self::handle_playlist_ai_event(
                        &mut playlist_ai,
                        self.api,
                        &playlist,
                        &mut ai_playlist_task,
                        &event,
                    );
                    continue;
                }
                match view {
                    View::Setup => {
                        match Self::handle_setup_event(
                            &mut setup,
                            &mut mpv,
                            &mut midi,
                            &mut audio_device_names,
                            &mut current_audio_device,
                            &mut theme,
                            &event,
                        )
                        .await
                        {
                            SetupOutcome::Continue => {}
                            SetupOutcome::Respawn {
                                audio_only: new_mode,
                            } => {
                                audio_only = new_mode;
                                debug!(audio_only, "run_tui: respawning mpv from setup");
                                mpv.quit().await;
                                match Self::spawn_mpv(
                                    &launch,
                                    audio_only,
                                    current_audio_device.clone(),
                                )
                                .await
                                {
                                    Ok(started) => {
                                        (mpv, mpv_vol, time_rx, idle_rx) = started;
                                    }
                                    Err(e) => {
                                        error!(?e, "run_tui: could not respawn MPV");
                                        break;
                                    }
                                }
                                playback_time = 0.0;
                                vid_started = false;
                                pause_state = false;
                                was_idle = true;
                                Self::load_media(&mut mpv, response, &file, audio_only, &self.args)
                                    .await;
                            }
                        }
                    }
                    View::Transcript => {
                        Self::handle_transcript_event(
                            &mut transcript,
                            response,
                            &self.args,
                            &mut summary_task,
                            &event,
                        )
                        .await;
                    }
                    View::Suggestion => {
                        Self::handle_suggestion_event(
                            &mut suggestion,
                            response,
                            &mut file,
                            &mut mpv,
                            &mut img,
                            audio_only,
                            picker.as_ref(),
                            &mut playlist,
                            &self.args,
                            &mut sugg_task,
                            &mut sugg_error,
                            &mut sugg_cursor,
                            &mut sugg_append,
                            &mut thumb_task,
                            &event,
                        )
                        .await;
                    }
                    View::Playlist => {
                        Self::handle_playlist_event(
                            &mut playlist,
                            &mut playlist_ai,
                            response,
                            &mut file,
                            &mut mpv,
                            &mut img,
                            audio_only,
                            picker.as_ref(),
                            &self.args,
                            &event,
                        )
                        .await;
                    }
                    View::Sidebar => {
                        self.handle_sidebar_event(
                            &mut sidebar,
                            &mut mpv,
                            &output_dir,
                            response,
                            &mut file,
                            &mut img,
                            picker.as_ref(),
                            &mut playlist,
                            &mut transcript,
                            &event,
                        )
                        .await;
                    }
                    View::Search => {
                        self.handle_popup_event(
                            response,
                            &mut mpv,
                            &mut open_popup,
                            &mut videos_list,
                            &mut selected_list_item,
                            &mut popup_query,
                            &mut img,
                            audio_only,
                            picker.as_ref(),
                            &mut playlist,
                            &mut search_task,
                            &mut search_error,
                            &event,
                        )
                        .await;
                    }
                    View::Player => {
                        match self
                            .handle_playback_event(
                                response,
                                &mut file,
                                &mut mpv,
                                &mut pause_state,
                                &mut open_popup,
                                event,
                                empty_player,
                                &mut midi,
                                &mpv_vol.borrow(),
                                &mut sidebar,
                                &output_dir,
                                &mut transcript,
                                &mut setup,
                                &mut audio_device_names,
                                &mut playlist,
                                &mut img,
                                audio_only,
                                picker.as_ref(),
                                &mut suggestion,
                                &mut sugg_task,
                                &mut sugg_error,
                            )
                            .await
                        {
                            ControlFlow::Break(_) => {
                                if let Some(task) = search_task.take() {
                                    task.abort();
                                }
                                if let Some(task) = sugg_task.take() {
                                    task.abort();
                                }
                                if let Some(task) = thumb_task.take() {
                                    task.abort();
                                }
                                if let Some(task) = ai_playlist_task.take() {
                                    task.abort();
                                }
                                if let Some(task) = summary_task.take() {
                                    task.abort();
                                }
                                break;
                            }
                            ControlFlow::Continue(()) => {}
                        }
                    }
                }
            }
        }
        if let Some(task) = ai_playlist_task.take() {
            task.abort();
        }
        if let Some(task) = summary_task.take() {
            task.abort();
        }
        mpv.quit().await;
        ratatui::restore();
    }

    fn get_file(
        &mut self,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        empty_player: &mut bool,
        audio_file_error: &mut Option<String>,
        picker: Option<&picker::Picker>,
    ) -> Option<(TaggedFile, String)> {
        if let Some(s) = &self.start_path
            && !s.is_empty()
        {
            debug!(path = %s, "get_file: checking path");
            let f = PathBuf::from(s);
            if f.exists() && f.is_file() {
                debug!(path = %f.display(), "get_file: file exists, probing");
                if let Ok(file) = Probe::open(&f) {
                    match file.guess_file_type() {
                        Ok(file) => match file.read() {
                            Ok(tagged_file) => {
                                debug!("get_file: file read successfully");
                                *img = Self::album_art(&tagged_file, &f, picker);
                                Some((tagged_file, f.to_string_lossy().to_string()))
                            }
                            Err(e) => {
                                error!(?e, "get_file: could not read file");
                                *audio_file_error = Some(format!("Could not read file {e}"));
                                None
                            }
                        },
                        Err(e) => {
                            error!(?e, "get_file: could not guess file type");
                            *audio_file_error = Some(format!("Could not guess file type: {e}"));
                            None
                        }
                    }
                } else {
                    error!("get_file: could not open file");
                    *audio_file_error = Some("Could not open file".to_string());
                    None
                }
            } else {
                warn!(path = %f.display(), "get_file: file does not exist");
                *audio_file_error = Some(format!("File '{}' does not exist", f.to_string_lossy()));
                None
            }
        } else {
            debug!("get_file: no path in last_search, setting empty_player=true");
            *empty_player = true;
            None
        }
    }

    /// Probe a path into tagged audio + display path. No UI side effects.
    fn probe_file(path: &Path) -> Option<(TaggedFile, String)> {
        let probed = Probe::open(path).ok()?;
        let tagged = probed.guess_file_type().ok()?.read().ok()?;
        Some((tagged, path.to_string_lossy().to_string()))
    }

    /// Artwork of a local file (embedded or next to it) as an image protocol.
    fn album_art(
        tagged: &TaggedFile,
        path: &Path,
        picker: Option<&picker::Picker>,
    ) -> Option<ratatui_image::protocol::StatefulProtocol> {
        let picker = picker?;
        let dyn_img = crate::artwork::load(tagged, path)?;
        Some(picker.new_resize_protocol(dyn_img))
    }

    /// Load a stream response into mpv (thumbnail + stream) and remember it.
    #[allow(clippy::too_many_arguments)]
    async fn play_stream(
        response: &mut Option<YoutubeResponse>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        args: &Cli,
        vid: YoutubeResponse,
        audio_only: bool,
        picker: Option<&picker::Picker>,
    ) {
        let video_id = vid.get_id();
        debug!(?video_id, "play_item: loading stream into mpv");
        let url = crate::download::resolve_stream_url(args, &video_id, audio_only).await;
        match mpv.send_command(json!(["loadfile", url])).await {
            Ok(_) => debug!("play_item: loadfile command succeeded"),
            Err(e) => error!(?e, "play_item: loadfile command FAILED"),
        }
        *img = crate::search::load_thumbnail(&vid, picker).await;
        *response = Some(vid);
    }

    /// Load a local file into mpv and remember it (tags + cover refreshed).
    #[allow(clippy::too_many_arguments)]
    async fn play_file(
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        path: String,
        picker: Option<&picker::Picker>,
    ) {
        debug!(?path, "play_item: loading local file into mpv");
        *response = None;
        match Self::probe_file(Path::new(&path)) {
            Some((tagged, name)) => {
                match mpv.send_command(json!(["loadfile", name])).await {
                    Ok(_) => debug!("play_item: loadfile command succeeded"),
                    Err(e) => error!(?e, "play_item: loadfile command FAILED"),
                }
                // Replace even when empty, so the previous cover doesn't linger.
                *img = Self::album_art(&tagged, Path::new(&path), picker);
                *file = Some((tagged, name));
            }
            None => error!(?path, "play_item: could not read local file"),
        }
    }

    /// Load a queue entry into mpv and remember it: streams resolve to a URL,
    /// local files play directly with refreshed tags + cover art.
    #[allow(clippy::too_many_arguments)]
    async fn play_item(
        response: &mut Option<YoutubeResponse>,
        file: &mut Option<(TaggedFile, String)>,
        mpv: &mut MpvIpc,
        img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
        args: &Cli,
        item: PlaylistItem,
        audio_only: bool,
        picker: Option<&picker::Picker>,
    ) {
        match item {
            PlaylistItem::Stream(vid) => {
                Self::play_stream(response, mpv, img, args, *vid, audio_only, picker).await;
            }
            PlaylistItem::File(path) => {
                Self::play_file(response, file, mpv, img, path, picker).await;
            }
        }
    }
}
