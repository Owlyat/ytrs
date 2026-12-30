use super::*;
use ratatui::{Terminal, backend::TestBackend};

fn typed(text: &str) -> TextInput {
    let mut input = TextInput::default();
    input.set(text);
    input
}

fn draw_frame(width: u16, height: u16, started: bool) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(width, height);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let mut loader = Loader::default();
        let theme = Theme::default();
        let mut sidebar = Sidebar::new();
        let mut list_state = ListState::default();
        let search = SearchView {
            results: &[],
            selected: &mut list_state,
            query: &TextInput::default(),
            api: None,
            searching: false,
            notice: "",
        };
        let transcript = TranscriptState::default();
        let setup = SetupState::default();
        let playlist = Playlist::default();
        let mut playlist_ai = PlaylistAiState::default();
        let mut suggestion = SuggestionState::default();
        let mut ctx = DrawCtx {
            playback: Playback {
                time: 10.0,
                started,
                volume: 50.0,
            },
            loader: &mut loader,
            search_open: false,
            search,
            transcript: &transcript,
            setup: &setup,
            suggestion: &mut suggestion,
            playlist: &playlist,
            playlist_ai: &mut playlist_ai,
            media: Media::Empty,
            artwork: &mut None,
            spectrum: None,
            theme: &theme,
            sidebar: &mut sidebar,
        };
        draw_screen(&mut ctx, f);
    })
    .unwrap();
    term.backend().buffer().clone()
}

fn panel_rows(buf: &ratatui::buffer::Buffer, from_row: u16) -> String {
    let area = buf.area;
    let mut out = String::new();
    for y in from_row..area.height {
        for x in 0..area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn ai_playlist_popup_renders_form() {
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let theme = Theme::default();
        let mut state = PlaylistAiState::default();
        state.open();
        state.genre.set("synthwave");
        state.entries.set("7");
        state.notice = "Asking AI…".to_string();
        state.render(f, f.area(), &theme);
    })
    .unwrap();
    let all = panel_rows(&term.backend().buffer().clone(), 0);
    for expected in ["AI Playlist", "Genre", "synthwave", "Entries (1-50)", "7"] {
        assert!(all.contains(expected), "missing {expected:?}:\n{all}");
    }
}

#[test]
fn player_panel_renders_below_artwork() {
    let buf = draw_frame(80, 24, true);
    // Artwork zone (top 60% ≈ rows 0..14) must stay empty without image…
    let top = panel_rows(&buf, 0);
    // …and the bottom panel (rows 14..24) must contain the bordered block.
    let bottom = panel_rows(&buf, 14);
    assert!(
        bottom.contains('╭') || bottom.contains('┌') || bottom.contains('+'),
        "bottom panel has no visible block borders:\n{bottom}\n--- top:\n{top}"
    );
}

#[test]
fn loading_screen_renders() {
    let buf = draw_frame(80, 24, false);
    let all = panel_rows(&buf, 0);
    assert!(
        all.contains("Loading MPV"),
        "loading screen missing:\n{all}"
    );
}

#[test]
fn artwork_does_not_cover_panel() {
    use ratatui_image::picker::Picker;

    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    // Solid 160x160 test image encoded through the real pipeline.
    let dyn_img = image::DynamicImage::new_rgb8(160, 160);
    term.draw(|f| {
        let mut loader = Loader::default();
        let theme = Theme::default();
        let mut sidebar = Sidebar::new();
        let mut list_state = ListState::default();
        // NOTE: encodes through the real pipeline (halfblocks write cells).
        let picker = Picker::halfblocks();
        let mut art = Some(picker.new_resize_protocol(dyn_img.clone()));
        let search = SearchView {
            results: &[],
            selected: &mut list_state,
            query: &TextInput::default(),
            api: None,
            searching: false,
            notice: "",
        };
        let transcript = TranscriptState::default();
        let setup = SetupState::default();
        let playlist = Playlist::default();
        let mut playlist_ai = PlaylistAiState::default();
        let mut suggestion = SuggestionState::default();
        let mut ctx = DrawCtx {
            playback: Playback {
                time: 10.0,
                started: true,
                volume: 50.0,
            },
            loader: &mut loader,
            search_open: false,
            search,
            transcript: &transcript,
            setup: &setup,
            suggestion: &mut suggestion,
            playlist: &playlist,
            playlist_ai: &mut playlist_ai,
            media: Media::Empty,
            artwork: &mut art,
            spectrum: None,
            theme: &theme,
            sidebar: &mut sidebar,
        };
        draw_screen(&mut ctx, f);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let bottom = panel_rows(&buf, 14);
    assert!(
        bottom.contains('╭') || bottom.contains('┌') || bottom.contains('+'),
        "artwork covered the bottom panel:\n{bottom}"
    );
}

#[test]
fn search_shows_loading_status() {
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let mut list_state = ListState::default();
        let mut search = SearchView {
            results: &[],
            selected: &mut list_state,
            query: &typed("strange"),
            api: None,
            searching: true,
            notice: "",
        };
        let area = f.area();
        let chunks =
            Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);
        search.render(f, chunks[1], &Theme::default());
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(
        all.contains("Searching"),
        "search loading status missing:\n{all}"
    );
    // Input box border follows the theme fg (default preset: yellow).
    assert_eq!(
        buf[(0, 14)].fg,
        ratatui::style::Color::Yellow,
        "search box does not use the theme"
    );
}

#[test]
fn search_shows_error_notice() {
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let mut list_state = ListState::default();
        let mut search = SearchView {
            results: &[],
            selected: &mut list_state,
            query: &typed("strange"),
            api: None,
            searching: false,
            notice: "YouTube search failed: offline",
        };
        let area = f.area();
        let chunks =
            Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);
        search.render(f, chunks[1], &Theme::default());
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(
        all.contains("offline"),
        "search error notice missing:\n{all}"
    );
}

#[test]
fn setup_reflects_theme() {
    use ratatui::style::Color;

    let render_fg = |theme: &Theme| {
        let backend = TestBackend::new(80, 24);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| {
            let setup = SetupState {
                midi_in: vec!["None".to_string()],
                ..Default::default()
            };
            setup.render(f, f.area(), theme);
        })
        .unwrap();
        let buf = term.backend().buffer().clone();
        // Focused "MIDI Input" column (top-left) border takes the theme fg.
        buf[(0, 0)].fg
    };

    assert_eq!(render_fg(&Theme::preset("default")), Color::Yellow);
    assert_eq!(
        render_fg(&Theme::preset("groovebox")),
        Color::Rgb(235, 219, 178)
    );
}

#[test]
fn transcript_picker_lists_and_filters_tracks() {
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let theme = Theme::default();
        let mut state = TranscriptState {
            open: true,
            title: "Song".to_string(),
            picking: true,
            tracks: vec![
                TranscriptTrack {
                    lang: "en".to_string(),
                    manual: true,
                },
                TranscriptTrack {
                    lang: "fr".to_string(),
                    manual: false,
                },
            ],
            ..Default::default()
        };
        state.render(f, f.area(), &theme);
        // Filter down to French only.
        state.filter.set("fr");
        assert_eq!(state.visible_tracks().len(), 1);
        assert_eq!(state.visible_tracks()[0].lang, "fr");
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(all.contains("auto-generated"), "track list missing:\n{all}");
}

#[test]
fn transcript_reader_paginates_long_scripts() {
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    let lines: Vec<String> = (0..50_000).map(|i| format!("line {i}")).collect();
    term.draw(|f| {
        let theme = Theme::default();
        let state = TranscriptState {
            open: true,
            title: "Long".to_string(),
            lines,
            scroll: 100,
            ..Default::default()
        };
        state.render(f, f.area(), &theme);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    // Window around scroll=100 is visible…
    assert!(all.contains("line 100"), "window start missing:\n{all}");
    assert!(
        all.contains("[101/50000]"),
        "position indicator missing:\n{all}"
    );
    // …but far-away lines are not rendered.
    assert!(
        !all.contains("line 49999"),
        "rendering escaped the window:\n{all}"
    );
}

#[test]
fn stream_panel_renders_for_music_track() {
    let response = YoutubeResponse::Track(crate::media::TrackMeta {
        id: "AnBBinewQcQ".to_string(),
        name: "Strange World".to_string(),
        duration: Some(194),
        ..Default::default()
    });
    let backend = TestBackend::new(80, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let mut loader = Loader::default();
        let theme = Theme::default();
        let mut sidebar = Sidebar::new();
        let mut list_state = ListState::default();
        let search = SearchView {
            results: &[],
            selected: &mut list_state,
            query: &TextInput::default(),
            api: None,
            searching: false,
            notice: "",
        };
        let transcript = TranscriptState::default();
        let setup = SetupState::default();
        let playlist = Playlist::default();
        let mut playlist_ai = PlaylistAiState::default();
        let mut suggestion = SuggestionState::default();
        let mut ctx = DrawCtx {
            playback: Playback {
                time: 10.0,
                started: true,
                volume: 50.0,
            },
            loader: &mut loader,
            search_open: false,
            search,
            transcript: &transcript,
            setup: &setup,
            suggestion: &mut suggestion,
            playlist: &playlist,
            playlist_ai: &mut playlist_ai,
            media: Media::Stream(&response),
            artwork: &mut None,
            spectrum: None,
            theme: &theme,
            sidebar: &mut sidebar,
        };
        draw_screen(&mut ctx, f);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let bottom = panel_rows(&buf, 14);
    assert!(
        bottom.contains("Strange World"),
        "stream title missing from panel:\n{bottom}"
    );
    assert!(
        bottom.contains('╭') || bottom.contains('┌') || bottom.contains('+'),
        "stream panel has no visible block:\n{bottom}"
    );
}

#[test]
fn grid_move_navigates_two_columns() {
    // 5 items: rows [0,1] [2,3] [4]
    assert_eq!(grid_move(0, 5, 1, 0), 1); // l
    assert_eq!(grid_move(1, 5, 1, 0), 1); // clamp row end
    assert_eq!(grid_move(1, 5, 0, 1), 3); // j
    assert_eq!(grid_move(3, 5, 0, 1), 4); // j into short row, col clamped
    assert_eq!(grid_move(4, 5, 0, 1), 4); // clamp bottom
    assert_eq!(grid_move(4, 5, 0, -1), 2); // k keeps col
    assert_eq!(grid_move(0, 5, -1, 0), 0); // clamp left
    assert_eq!(grid_move(0, 5, 0, -1), 0); // clamp top
    assert_eq!(grid_move(0, 0, 1, 1), 0); // empty
    assert_eq!(grid_move(9, 5, 0, 0), 4); // out of range clamps
}

#[test]
fn suggestion_grid_renders_titles_and_thumbs() {
    use ratatui_image::picker::Picker;

    let track = crate::media::TrackMeta {
        id: "track1".to_string(),
        name: "First Song".to_string(),
        duration: Some(200),
        ..Default::default()
    };
    let video = crate::media::VideoMeta {
        id: "vid2".to_string(),
        name: "Second Video".to_string(),
        ..Default::default()
    };
    let backend = TestBackend::new(120, 40);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let theme = Theme::default();
        let picker = Picker::halfblocks();
        let mut state = SuggestionState {
            open: true,
            api: Some(YoutubeAPI::Music),
            title: "Seed".to_string(),
            items: vec![
                ("First Song".to_string(), YoutubeResponse::Track(track)),
                ("Second Video".to_string(), YoutubeResponse::Video(video)),
                (
                    "Third Song".to_string(),
                    YoutubeResponse::Track(crate::media::TrackMeta {
                        id: "track3".to_string(),
                        name: "Third Song".to_string(),
                        duration: Some(180),
                        ..Default::default()
                    }),
                ),
            ],
            selected: 1,
            ..Default::default()
        };
        // One cached thumb: first card shows image, others placeholder.
        let tiny = image::DynamicImage::new_rgb8(8, 8);
        state
            .thumbs
            .insert("track1".to_string(), picker.new_resize_protocol(tiny));
        state.render(f, f.area(), &theme);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(
        all.contains("Suggestions (Music): Seed"),
        "header missing:\n{all}"
    );
    assert!(all.contains("First Song"), "title 1 missing:\n{all}");
    assert!(all.contains("Second Video"), "title 2 missing:\n{all}");
    // Two uncached cards show the placeholder.
    assert!(all.contains('…'), "placeholder missing:\n{all}");
}

#[test]
fn suggestion_loading_spinner_shows() {
    let backend = TestBackend::new(120, 40);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let theme = Theme::default();
        let mut state = SuggestionState {
            open: true,
            loading: true,
            ..Default::default()
        };
        state.render(f, f.area(), &theme);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(all.contains("Loading"), "loading status missing:\n{all}");
}

#[test]
fn transcript_tabs_scroll_independently() {
    let mut state = TranscriptState {
        lines: (0..50).map(|i| format!("line {i}")).collect(),
        summary: (0..20).map(|i| format!("point {i}")).collect(),
        ..Default::default()
    };
    assert_eq!(state.tab, TranscriptTab::Script);

    // j/k scrolls the script tab only.
    state.scroll_active(1);
    assert_eq!(state.scroll, 1);
    assert_eq!(state.summary_scroll, 0);
    state.scroll_active(-1);
    assert_eq!(state.scroll, 0);
    // Clamped at the top.
    state.scroll_active(-1);
    assert_eq!(state.scroll, 0);
    // End/Home apply to the active tab.
    state.scroll_active_to(true);
    assert_eq!(state.scroll, 49);

    state.next_tab();
    assert_eq!(state.tab, TranscriptTab::Summary);
    state.scroll_active(1);
    assert_eq!(state.summary_scroll, 1);
    assert_eq!(state.scroll, 49); // script scroll untouched
    state.scroll_active_to(false);
    assert_eq!(state.summary_scroll, 0);
    state.next_tab();
    assert_eq!(state.tab, TranscriptTab::Script);
}

#[test]
fn transcript_summary_tab_renders_scrollable_window() {
    let backend = TestBackend::new(80, 20);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| {
        let theme = Theme::default();
        let state = TranscriptState {
            open: true,
            picking: false,
            title: "Talk".to_string(),
            tab: TranscriptTab::Summary,
            summary: (0..100).map(|i| format!("bullet {i}")).collect(),
            summary_scroll: 40,
            ..Default::default()
        };
        state.render(f, f.area(), &theme);
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    let all = panel_rows(&buf, 0);
    assert!(
        all.contains("AI Summary [41/100]"),
        "summary position missing:\n{all}"
    );
    assert!(all.contains("bullet 40"), "summary window missing:\n{all}");
    assert!(
        all.contains("(Tab) Script"),
        "tab switch hint missing:\n{all}"
    );
}
