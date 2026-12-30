//! Player TUI widgets, rendered according to [`Screen`] state.
//!
//! Each widget owns exactly what it needs — no `&mut YoutubeRs` —
//! so `draw` in `app.rs` stays a thin state dispatch.

#[cfg(test)]
#[path = "../test/ui_test.rs"]
mod tests;

use std::path::Path;

use chrono::{Timelike, Utc};
use lofty::file::{AudioFile, TaggedFile};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Gauge, List, ListItem, ListState, Paragraph, Tabs};
use ratatui_image::StatefulImage;
use tracing::warn;

use crate::app::{YoutubeAPI, YoutubeResponse};
use crate::config::Theme;
use crate::input::TextInput;
use crate::playlist::Playlist;
use crate::sidebar::Sidebar;
use crate::spectrum::Spectrum;
use crate::utility::format_time;

/// Which screen the player TUI must show.
pub enum Screen {
    /// MPV hasn't started yet.
    Loading,
    /// MPV is running; the bottom panel depends on [`ActiveView`].
    Active(ActiveView),
}

/// Bottom panel shown while MPV is running.
pub enum ActiveView {
    Player,
    Search,
    Transcript,
    Setup,
    Suggestion,
}

impl Screen {
    /// Overlay priority: setup > transcript > suggestion > playlist > sidebar > search > player.
    pub fn from_ctx(ctx: &DrawCtx<'_>) -> Self {
        if !ctx.playback.started {
            Self::Loading
        } else if ctx.setup.open {
            Self::Active(ActiveView::Setup)
        } else if ctx.transcript.open {
            Self::Active(ActiveView::Transcript)
        } else if ctx.suggestion.open {
            Self::Active(ActiveView::Suggestion)
        } else if ctx.search_open {
            Self::Active(ActiveView::Search)
        } else {
            Self::Active(ActiveView::Player)
        }
    }
}

/// Live playback progress + MPV state.
#[derive(Debug, Clone, Copy)]
pub struct Playback {
    pub time: f64,
    pub started: bool,
    pub volume: f64,
}

/// What the player panel must describe.
#[derive(Clone, Copy)]
pub enum Media<'a> {
    /// Streamed Youtube response.
    Stream(&'a YoutubeResponse),
    /// Local file: parsed tags + display path.
    File(&'a TaggedFile, &'a str),
    /// Player opened with no media yet.
    Empty,
    /// Inconsistent state (neither response, file, nor empty flag).
    Missing,
}

impl<'a> Media<'a> {
    pub fn from_parts(
        response: &'a Option<YoutubeResponse>,
        file: &'a Option<(TaggedFile, String)>,
        empty_player: bool,
    ) -> Self {
        if let Some(res) = response {
            Self::Stream(res)
        } else if let Some((tagged, name)) = file {
            Self::File(tagged, name)
        } else if empty_player {
            Self::Empty
        } else {
            Self::Missing
        }
    }
}

/// Loading spinner state for the MPV boot screen.
#[derive(Debug)]
pub struct Loader {
    frames: [&'static str; 4],
    idx: usize,
}

impl Default for Loader {
    fn default() -> Self {
        Self {
            frames: ["/", "|", "\\", "-"],
            idx: 0,
        }
    }
}

impl Loader {
    pub fn tick(&mut self) {
        if Utc::now().second().is_multiple_of(2) {
            self.idx = self.idx.saturating_add(1) % self.frames.len();
        }
    }

    pub fn current(&self) -> &str {
        self.frames[self.idx]
    }
}

/// Focused field in the AI playlist popup.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistAiField {
    #[default]
    Genre,
    Entries,
}

/// AI playlist generation form, shown over the playlist sidebar.
pub struct PlaylistAiState {
    pub open: bool,
    pub genre: TextInput,
    pub entries: TextInput,
    pub field: PlaylistAiField,
    pub loading: bool,
    pub notice: String,
    pub loader: Loader,
    pub entries_fresh: bool,
}

impl Default for PlaylistAiState {
    fn default() -> Self {
        let mut entries = TextInput::default();
        entries.set("5");
        Self {
            open: false,
            genre: TextInput::default(),
            entries,
            field: PlaylistAiField::Genre,
            loading: false,
            notice: String::new(),
            loader: Loader::default(),
            entries_fresh: true,
        }
    }
}

impl PlaylistAiState {
    pub fn open(&mut self) {
        self.open = true;
        self.genre.clear();
        self.entries.set("5");
        self.field = PlaylistAiField::Genre;
        self.loading = false;
        self.notice.clear();
        self.entries_fresh = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.loading = false;
    }

    pub fn render(&mut self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        if self.loading {
            self.loader.tick();
        }
        let width = area.width.saturating_sub(4).clamp(30, 70).min(area.width);
        let height = area.height.saturating_sub(2).clamp(8, 11).min(area.height);
        let popup = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        Clear.render(popup, f.buffer_mut());
        let footer = if self.loading {
            format!(
                "Generating playlist… {} | Esc cancel",
                self.loader.current()
            )
        } else {
            "[(Tab) Switch field | (Enter) Generate | (Esc) Close]".to_string()
        };
        let block = Block::bordered()
            .title_top("AI Playlist")
            .title_alignment(HorizontalAlignment::Center)
            .title_bottom(footer)
            .title_alignment(HorizontalAlignment::Center)
            .style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()));
        let inner = block.inner(popup);
        block.render(popup, f.buffer_mut());
        let chunks = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .split(inner);

        render_ai_field(
            f,
            chunks[0],
            "Genre",
            &self.genre,
            self.field == PlaylistAiField::Genre && !self.loading,
            theme,
        );
        render_ai_field(
            f,
            chunks[1],
            "Entries (1-50)",
            &self.entries,
            self.field == PlaylistAiField::Entries && !self.loading,
            theme,
        );
        let status = if self.loading {
            "Asking AI for search queries, then selecting matching entries…".to_string()
        } else if self.notice.is_empty() {
            "Describe a genre or vibe; AI will build the playlist.".to_string()
        } else {
            self.notice.clone()
        };
        Paragraph::new(status)
            .wrap(ratatui::widgets::Wrap { trim: true })
            .style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()))
            .render(chunks[2], f.buffer_mut());
    }
}

fn render_ai_field(
    f: &mut Frame<'_>,
    area: Rect,
    label: &str,
    value: &TextInput,
    focused: bool,
    theme: &Theme,
) {
    let style = if focused {
        Style::default()
            .fg(theme.sidebar_highlight_fg())
            .bg(theme.sidebar_highlight_bg())
    } else {
        Style::default().fg(theme.player_fg()).bg(theme.player_bg())
    };
    let block = Block::bordered().title_top(label.to_string()).style(style);
    let inner = block.inner(area);
    block.render(area, f.buffer_mut());
    value.render(inner, f.buffer_mut(), focused, style);
}

/// Everything [`draw_screen`] needs for one frame.
pub struct DrawCtx<'a> {
    pub playback: Playback,
    pub loader: &'a mut Loader,
    pub search_open: bool,
    pub search: SearchView<'a>,
    pub transcript: &'a TranscriptState,
    pub setup: &'a SetupState,
    pub suggestion: &'a mut SuggestionState,
    pub playlist: &'a Playlist,
    pub playlist_ai: &'a mut PlaylistAiState,
    pub media: Media<'a>,
    pub artwork: &'a mut Option<ratatui_image::protocol::StatefulProtocol>,
    /// Shown in the artwork slot when a local file has no artwork.
    pub spectrum: Option<&'a mut Spectrum>,
    pub theme: &'a Theme,
    pub sidebar: &'a mut Sidebar,
}

/// Top-level dispatch: exactly one widget tree per [`Screen`] state.
pub fn draw_screen(ctx: &mut DrawCtx<'_>, f: &mut Frame<'_>) {
    match Screen::from_ctx(ctx) {
        Screen::Loading => render_loading(f, ctx.loader),
        Screen::Active(view) => {
            let (main_area, sidebar_area) =
                split_shell(f.area(), ctx.sidebar.open || ctx.playlist.open);
            let [artwork_area, panel_area] = split_player(main_area);
            match &mut ctx.spectrum {
                Some(spectrum) if ctx.artwork.is_none() => {
                    spectrum.render(f, artwork_area, ctx.playback.time, ctx.theme)
                }
                _ => render_artwork(f, artwork_area, ctx.artwork),
            }
            match view {
                ActiveView::Search => ctx.search.render(f, panel_area, ctx.theme),
                ActiveView::Transcript => ctx.transcript.render(f, panel_area, ctx.theme),
                ActiveView::Setup => ctx.setup.render(f, panel_area, ctx.theme),
                ActiveView::Suggestion => ctx.suggestion.render(f, panel_area, ctx.theme),
                ActiveView::Player => PlayerView {
                    media: ctx.media,
                    playback_time: ctx.playback.time,
                    volume: ctx.playback.volume,
                    theme: ctx.theme,
                }
                .render(f, panel_area),
            }
            // Playlist sidebar takes the slot when open, else the download sidebar.
            if ctx.playlist.open {
                if let Some(area) = sidebar_area {
                    ctx.playlist.render(f, area, ctx.theme);
                }
            } else {
                render_sidebar_overlay(f, ctx.sidebar, sidebar_area, ctx.theme);
            }
        }
    }
    if ctx.playlist_ai.open {
        ctx.playlist_ai.render(f, f.area(), ctx.theme);
    }
}

/// Shell layout: main area + optional 25% sidebar strip on the right.
pub fn split_shell(area: Rect, sidebar_open: bool) -> (Rect, Option<Rect>) {
    if sidebar_open {
        let split =
            Layout::horizontal([Constraint::Min(60), Constraint::Percentage(25)]).split(area);
        (split[0], Some(split[1]))
    } else {
        (area, None)
    }
}

/// Player layout: artwork on top (60%), info panel below (40%).
pub fn split_player(area: Rect) -> [Rect; 2] {
    let chunks =
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).split(area);
    [chunks[0], chunks[1]]
}

/// Sidebar overlay rendered on top of the active view, if open.
pub fn render_sidebar_overlay(
    f: &mut Frame<'_>,
    sidebar: &mut Sidebar,
    area: Option<Rect>,
    theme: &Theme,
) {
    if sidebar.open
        && let Some(area) = area
    {
        sidebar.render(f, area, theme);
    }
}

/// Loading spinner shown while MPV boots.
pub fn render_loading(f: &mut Frame<'_>, loader: &mut Loader) {
    loader.tick();
    Block::bordered()
        .title(format!("[Loading MPV {}]", loader.current()))
        .render(f.area(), f.buffer_mut());
}

/// Centered album art / thumbnail shared by the [`ActiveView`] screens.
pub fn render_artwork(
    f: &mut Frame<'_>,
    area: Rect,
    img: &mut Option<ratatui_image::protocol::StatefulProtocol>,
) {
    let mut encoding_failed = false;
    if let Some(protocol) = img.as_mut() {
        // Size of the image once resized to the area to fit
        let img_size = protocol.size_for(
            ratatui_image::Resize::Scale(None),
            Size::new(area.width, area.height),
        );
        // Clamp to layout bounds so image never overflows into info panel
        let img_size = Size::new(
            img_size.width.min(area.width),
            img_size.height.min(area.height),
        );
        let img_place = Rect::new(
            area.x + (area.width.saturating_sub(img_size.width)) / 2,
            area.y + (area.height.saturating_sub(img_size.height)) / 2,
            img_size.width,
            img_size.height,
        );
        f.render_stateful_widget(
            StatefulImage::default().resize(ratatui_image::Resize::Scale(None)),
            img_place,
            protocol,
        );
        if let Some(Err(e)) = protocol.last_encoding_result() {
            warn!(?e, "artwork: encoding failed, dropping image");
            encoding_failed = true;
        }
    }
    if encoding_failed {
        *img = None;
    }
}

/// Bordered one-line input with a fixed prompt in front of the text.
fn render_prompt(
    f: &mut Frame<'_>,
    area: Rect,
    title: &str,
    prompt: &str,
    input: &TextInput,
    focused: bool,
    style: Style,
) {
    let block = Block::bordered()
        .title_top(title.to_string())
        .title_alignment(HorizontalAlignment::Center)
        .style(style);
    let inner = block.inner(area);
    block.render(area, f.buffer_mut());
    let width = prompt.chars().count() as u16;
    let [label, field] =
        Layout::horizontal([Constraint::Length(width), Constraint::Fill(1)]).areas(inner);
    Paragraph::new(prompt).render(label, f.buffer_mut());
    input.render(field, f.buffer_mut(), focused, style);
}

/// Youtube search popup (query input + results list).
pub struct SearchView<'a> {
    pub results: &'a [(String, YoutubeResponse)],
    pub selected: &'a mut ListState,
    pub query: &'a TextInput,
    pub api: Option<YoutubeAPI>,
    /// A background search is running (list area shows a loading status).
    pub searching: bool,
    /// Last search error to display when there are no results.
    pub notice: &'a str,
}

impl SearchView<'_> {
    pub fn render(&mut self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let areas = Layout::vertical([Constraint::Length(3), Constraint::Fill(3)]).split(area);
        let style = Style::default().fg(theme.player_fg()).bg(theme.player_bg());
        render_prompt(f, areas[0], "Search", "YTSearch: ", self.query, true, style);
        if self.results.is_empty() {
            let status = if self.searching {
                "Searching… (Esc to cancel)".to_string()
            } else if !self.notice.is_empty() {
                self.notice.to_string()
            } else {
                "Type a query and press Enter".to_string()
            };
            Paragraph::new(status)
                .block(
                    Block::bordered()
                        .title_bottom(
                            format!("[▼▲ Select | (Enter) Search/Play | (p) +Playlist | (Tab) Source: {} | (Esc) Player]",self.api.unwrap_or_default()),
                        )
                        .style(
                            Style::default()
                                .fg(theme.player_fg())
                                .bg(theme.player_bg()),
                        ),
                )
                .render(areas[1], f.buffer_mut());
            return;
        }
        let list = List::new(
            self.results
                .iter()
                .map(|v| ListItem::from(v.0.clone()))
                .collect::<Vec<ListItem>>(),
        )
        .block(
            Block::bordered()
                .title_bottom(
                    format!("[▼▲ Select | (Enter) Search/Play | (p) +Playlist | (Tab) Source: {} | (Esc) Player]",self.api.unwrap_or_default()),
                )
                .style(
                    Style::default()
                        .fg(theme.player_fg())
                        .bg(theme.player_bg()),
                ),
        )
        .highlight_symbol(">")
        .highlight_style(
            Style::default()
                .fg(theme.sidebar_highlight_fg())
                .bg(theme.sidebar_highlight_bg()),
        )
        .direction(ratatui::widgets::ListDirection::TopToBottom);
        f.render_stateful_widget(list, areas[1], self.selected);
    }
}

/// Columns in the suggestion grid.
pub const SUGGEST_COLS: usize = 2;
/// Card geometry in cells (thumbnail box + 2 title lines + borders).
const SUGGEST_THUMB_H: u16 = 8;
const SUGGEST_TITLE_H: u16 = 2;
const SUGGEST_CARD_H: u16 = SUGGEST_THUMB_H + SUGGEST_TITLE_H + 2;

/// 2D grid movement over a row-major list. Returns the clamped index.
pub fn grid_move(selected: usize, len: usize, dx: i32, dy: i32) -> usize {
    if len == 0 {
        return 0;
    }
    let cols = SUGGEST_COLS;
    let sel = selected.min(len - 1);
    let (mut row, mut col) = (sel / cols, sel % cols);
    if dx != 0 {
        let row_len = if row == (len - 1) / cols {
            (len - 1) % cols + 1
        } else {
            cols
        };
        col = (col as i32 + dx).clamp(0, row_len as i32 - 1) as usize;
    }
    if dy != 0 {
        let max_row = (len - 1) / cols;
        row = (row as i32 + dy).clamp(0, max_row as i32) as usize;
        let row_len = if row == max_row {
            (len - 1) % cols + 1
        } else {
            cols
        };
        col = col.min(row_len - 1);
    }
    row * cols + col
}

/// Suggestion screen state: related videos/tracks for the current item.
#[derive(Default)]
pub struct SuggestionState {
    pub open: bool,
    pub api: Option<YoutubeAPI>,
    pub title: String,
    pub items: Vec<(String, YoutubeResponse)>,
    pub selected: usize,
    /// First visible grid row.
    pub scrolltop: usize,
    /// Thumbnail protocols by video id, filled in the background.
    pub thumbs: std::collections::HashMap<String, ratatui_image::protocol::StatefulProtocol>,
    pub loader: Loader,
    /// A fetch (initial or next page) is in flight.
    pub loading: bool,
    pub notice: String,
}

impl SuggestionState {
    fn card_block(selected: bool, theme: &Theme) -> Block<'static> {
        let block = Block::bordered();
        if selected {
            block.style(
                Style::default()
                    .fg(theme.sidebar_highlight_fg())
                    .bg(theme.sidebar_highlight_bg()),
            )
        } else {
            block.style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()))
        }
    }

    pub fn render(&mut self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        if self.loading {
            self.loader.tick();
        }
        let mut footer = String::from(
            "[(hjkl/arrows) Move | (Enter) Play | (p) +Playlist | (Tab) Music/Video | (s/Esc) Close]",
        );
        if self.loading && !self.items.is_empty() {
            footer = format!("{footer} Loading {}…", self.loader.current());
        }
        let outer = Block::bordered()
            .title_top(format!(
                "Suggestions ({}): {}",
                self.api.unwrap_or_default(),
                self.title
            ))
            .title_alignment(HorizontalAlignment::Center)
            .title_bottom(footer)
            .title_alignment(HorizontalAlignment::Center)
            .style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()));
        let inner = outer.inner(area);
        outer.render(area, f.buffer_mut());

        if self.items.is_empty() {
            let status = if self.loading {
                "Loading… (Esc to cancel)".to_string()
            } else if !self.notice.is_empty() {
                self.notice.clone()
            } else {
                "No suggestions".to_string()
            };
            Paragraph::new(status).render(inner, f.buffer_mut());
            return;
        }

        let card_h = SUGGEST_CARD_H;
        let rows_visible = (inner.height / card_h.max(1)).max(1) as usize;
        let sel_row = self.selected / SUGGEST_COLS;
        if sel_row < self.scrolltop {
            self.scrolltop = sel_row;
        } else if sel_row >= self.scrolltop + rows_visible {
            self.scrolltop = sel_row - rows_visible + 1;
        }
        let col_w = inner.width / SUGGEST_COLS as u16;
        for r in 0..rows_visible {
            let row = self.scrolltop + r;
            for c in 0..SUGGEST_COLS {
                let idx = row * SUGGEST_COLS + c;
                if idx >= self.items.len() {
                    break;
                }
                let x = inner.x + c as u16 * col_w;
                let w = if c + 1 == SUGGEST_COLS {
                    inner.width.saturating_sub(c as u16 * col_w)
                } else {
                    col_w
                };
                let card = Rect::new(x, inner.y + r as u16 * card_h, w, card_h);
                let selected = idx == self.selected;
                Self::card_block(selected, theme).render(card, f.buffer_mut());
                let msgs = card.inner(Margin {
                    horizontal: 1,
                    vertical: 1,
                });
                if msgs.height == 0 || msgs.width == 0 {
                    continue;
                }
                let thumb_h = SUGGEST_THUMB_H.min(msgs.height);
                let thumb_area = Rect::new(msgs.x, msgs.y, msgs.width, thumb_h);
                let id = self.items[idx].1.get_id();
                if let Some(protocol) = self.thumbs.get_mut(&id) {
                    f.render_stateful_widget(
                        StatefulImage::default().resize(ratatui_image::Resize::Scale(None)),
                        thumb_area,
                        protocol,
                    );
                } else {
                    Paragraph::new("…").render(thumb_area, f.buffer_mut());
                }
                let title_y = msgs.y + thumb_h;
                if title_y < msgs.y + msgs.height {
                    let title_area =
                        Rect::new(msgs.x, title_y, msgs.width, msgs.y + msgs.height - title_y);
                    Paragraph::new(self.items[idx].0.clone()).render(title_area, f.buffer_mut());
                }
            }
        }
    }
}

/// Transcript overlay: tabbed reader with the script and an AI summary.
#[derive(Default)]
pub struct TranscriptState {
    pub open: bool,
    pub title: String,
    pub lang: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    pub summary: Vec<String>,
    pub summary_scroll: usize,
    pub summarizing: bool,
    /// Active tab of the reading view (track picking is a separate level).
    pub tab: TranscriptTab,
    // Track picking (shown first).
    pub picking: bool,
    pub tracks: Vec<TranscriptTrack>,
    pub selected: Option<TranscriptTrack>,
    pub filter: TextInput,
    pub filtering: bool,
    pub sel: usize,
    pub list_error: String,
}

/// Tabs of the transcript reading view, switched with `Tab`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptTab {
    #[default]
    Script,
    Summary,
}

impl TranscriptTab {
    fn next(self) -> Self {
        match self {
            Self::Script => Self::Summary,
            Self::Summary => Self::Script,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Script => "Script",
            Self::Summary => "AI Summary",
        }
    }
}

/// One available transcript: manual subtitles or auto-generated captions.
#[derive(Clone, Default)]
pub struct TranscriptTrack {
    pub lang: String,
    pub manual: bool,
}

impl TranscriptTrack {
    pub fn label(&self) -> String {
        format!(
            "{} — {}",
            self.lang,
            if self.manual {
                "subtitles"
            } else {
                "auto-generated"
            }
        )
    }
}

impl TranscriptState {
    /// Tracks matching the `/` filter (case-insensitive).
    pub fn visible_tracks(&self) -> Vec<&TranscriptTrack> {
        let q = self.filter.text().to_lowercase();
        self.tracks
            .iter()
            .filter(|t| q.is_empty() || t.label().to_lowercase().contains(&q))
            .collect()
    }

    pub fn render(&self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        if self.picking {
            self.render_picker(f, area, theme);
        } else {
            self.render_reader(f, area, theme);
        }
    }

    /// Scroll the active tab by `delta` lines (j/k, Up/Down).
    pub fn scroll_active(&mut self, delta: i32) {
        match self.tab {
            TranscriptTab::Script => {
                let max = self.lines.len().saturating_sub(1);
                self.scroll = (self.scroll as i32 + delta).clamp(0, max as i32) as usize;
            }
            TranscriptTab::Summary => {
                let max = self.summary.len().saturating_sub(1);
                self.summary_scroll =
                    (self.summary_scroll as i32 + delta).clamp(0, max as i32) as usize;
            }
        }
    }

    /// Jump to the start/end of the active tab (Home/End).
    pub fn scroll_active_to(&mut self, end: bool) {
        match self.tab {
            TranscriptTab::Script => {
                self.scroll = if end { self.lines.len().saturating_sub(1) } else { 0 };
            }
            TranscriptTab::Summary => {
                self.summary_scroll = if end {
                    self.summary.len().saturating_sub(1)
                } else {
                    0
                };
            }
        }
    }

    pub fn next_tab(&mut self) {
        self.tab = self.tab.next();
    }

    fn render_picker(&self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let areas = Layout::vertical([Constraint::Length(3), Constraint::Fill(3)]).split(area);
        let title = if self.filtering {
            "Filter (typing…)"
        } else {
            "Filter (/ to edit)"
        };
        let style = Style::default().fg(theme.player_fg()).bg(theme.player_bg());
        render_prompt(f, areas[0], title, "/", &self.filter, self.filtering, style);
        let panel = || {
            Block::bordered().style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()))
        };
        if !self.list_error.is_empty() {
            Paragraph::new(self.list_error.clone())
                .block(
                    panel()
                        .title_top(format!("Transcripts: {}", self.title))
                        .title_alignment(HorizontalAlignment::Center)
                        .title_bottom("[(Esc) Close]")
                        .title_alignment(HorizontalAlignment::Center),
                )
                .render(areas[1], f.buffer_mut());
            return;
        }
        let visible = self.visible_tracks();
        if visible.is_empty() {
            Paragraph::new(if self.tracks.is_empty() {
                "No transcripts available for this video".to_string()
            } else {
                "No tracks match the filter".to_string()
            })
            .block(
                panel()
                    .title_top(format!("Transcripts: {}", self.title))
                    .title_alignment(HorizontalAlignment::Center)
                    .title_bottom("[(Esc) Back/Close]")
                    .title_alignment(HorizontalAlignment::Center),
            )
            .render(areas[1], f.buffer_mut());
            return;
        }
        let mut state = ListState::default();
        state.select(Some(self.sel.min(visible.len() - 1)));
        let list = List::new(
            visible
                .iter()
                .map(|t| ListItem::from(t.label()))
                .collect::<Vec<_>>(),
        )
        .block(
            panel()
                .title_top(format!("Transcripts: {} ({})", self.title, visible.len()))
                .title_alignment(HorizontalAlignment::Center)
                .title_bottom("[(▲▼/j/k) Select | (/) Filter | (Enter) Load | (Esc) Back/Close]")
                .title_alignment(HorizontalAlignment::Center),
        )
        .highlight_symbol(">")
        .highlight_style(
            Style::default()
                .fg(theme.sidebar_highlight_fg())
                .bg(theme.sidebar_highlight_bg()),
        );
        f.render_stateful_widget(list, areas[1], &mut state);
    }

    fn render_reader(&self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        // Tabs: [Script] [AI Summary]. The active pane fills the whole area
        // so both the transcript and its summary can be scrolled with j/k.
        let chunks =
            Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).split(area);
        let base = if self.lang.is_empty() {
            format!("Transcript: {}", self.title)
        } else {
            format!("Transcript: {} [{}]", self.title, self.lang)
        };
        let panel = || {
            Block::bordered().style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()))
        };
        let tabs: Vec<_> = [TranscriptTab::Script, TranscriptTab::Summary]
            .into_iter()
            .map(|tab| {
                let label = if tab == self.tab {
                    format!("[{}]", tab.label())
                } else {
                    format!(" {} ", tab.label())
                };
                Line::from(label).style(if tab == self.tab {
                    Style::default()
                        .fg(theme.sidebar_highlight_fg())
                        .bg(theme.sidebar_highlight_bg())
                } else {
                    Style::default()
                })
            })
            .collect();
        Tabs::new(tabs)
            .block(panel().title_top(base).title_alignment(HorizontalAlignment::Center))
            .render(chunks[0], f.buffer_mut());

        let (lines, scroll) = match self.tab {
            TranscriptTab::Script => (&self.lines, self.scroll),
            TranscriptTab::Summary => (&self.summary, self.summary_scroll),
        };
        // Paginated: only the visible window is joined/rendered, so very
        // long transcripts and summaries stay cheap.
        let total = lines.len();
        let page = chunks[1].height.saturating_sub(2).max(1) as usize;
        let start = scroll.min(total.saturating_sub(1));
        let end = (start + page).min(total);
        let window = if total == 0 {
            match self.tab {
                TranscriptTab::Script => "No transcript lines loaded.".to_string(),
                TranscriptTab::Summary => {
                    if self.summarizing {
                        "Summarizing with AI…".to_string()
                    } else {
                        "Press 's' to summarize with AI (see `ai.toml`).".to_string()
                    }
                }
            }
        } else {
            lines[start..end].join("\n")
        };
        let footer = match self.tab {
            TranscriptTab::Script => {
                "[(Tab) AI Summary | (j/k/▲▼) Scroll | (Home/End) | (r) Reload | (s) Summarize | (Esc) List]"
            }
            TranscriptTab::Summary => {
                "[(Tab) Script | (j/k/▲▼) Scroll | (Home/End) | (s) Summarize | (Esc) List]"
            }
        };
        Paragraph::new(window)
            .block(
                panel()
                    .title_top(format!(
                        "{} [{}/{total}]",
                        self.tab.label(),
                        if total == 0 { 0 } else { start + 1 }
                    ))
                    .title_alignment(HorizontalAlignment::Center)
                    .title_bottom(footer)
                    .title_alignment(HorizontalAlignment::Center),
            )
            .render(chunks[1], f.buffer_mut());
    }
}

/// Focused column of the setup menu.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum SetupFocus {
    #[default]
    MidiIn,
    MidiOut,
    Audio,
    Playback,
}

impl SetupFocus {
    fn next(self) -> Self {
        match self {
            Self::MidiIn => Self::MidiOut,
            Self::MidiOut => Self::Audio,
            Self::Audio => Self::Playback,
            Self::Playback => Self::MidiIn,
        }
    }
}

/// Setup overlay: MIDI in/out ports + mpv audio output + playback mode.
#[derive(Default)]
pub struct SetupState {
    pub open: bool,
    pub focus: SetupFocus,
    pub midi_in: Vec<String>,
    pub midi_out: Vec<String>,
    pub midi_in_sel: usize,
    pub midi_out_sel: usize,
    pub audio_devices: Vec<String>,
    pub audio_sel: usize,
    pub play_modes: Vec<String>,
    pub play_sel: usize,
    pub notice: String,
}

impl SetupState {
    fn column(
        title: &str,
        items: &[String],
        selected: usize,
        focused: bool,
        area: Rect,
        f: &mut Frame<'_>,
        theme: &Theme,
    ) {
        let mut state = ListState::default();
        if !items.is_empty() {
            state.select(Some(selected.min(items.len() - 1)));
        }
        let marker = if focused { "▶ " } else { "" };
        let list = List::new(
            items
                .iter()
                .map(|s| ListItem::from(s.as_str()))
                .collect::<Vec<_>>(),
        )
        .block(
            Block::bordered()
                .title_top(format!("{marker}{title}"))
                .title_alignment(HorizontalAlignment::Center)
                .style(if focused {
                    Style::default().fg(theme.player_fg()).bg(theme.player_bg())
                } else {
                    Style::default()
                }),
        )
        .highlight_symbol(">")
        .highlight_style(
            Style::default()
                .fg(theme.sidebar_highlight_fg())
                .bg(theme.sidebar_highlight_bg()),
        );
        f.render_stateful_widget(list, area, &mut state);
    }

    pub fn render(&self, f: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let shell = Layout::vertical([Constraint::Fill(1), Constraint::Min(3)]).split(area);
        let columns = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(shell[0]);
        let left = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(columns[0]);
        let right = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(columns[1]);
        Self::column(
            "MIDI Input",
            &self.midi_in,
            self.midi_in_sel,
            self.focus == SetupFocus::MidiIn,
            left[0],
            f,
            theme,
        );
        Self::column(
            "MIDI Output",
            &self.midi_out,
            self.midi_out_sel,
            self.focus == SetupFocus::MidiOut,
            left[1],
            f,
            theme,
        );
        Self::column(
            "Audio Output",
            &self.audio_devices,
            self.audio_sel,
            self.focus == SetupFocus::Audio,
            right[0],
            f,
            theme,
        );
        Self::column(
            "Playback Mode",
            &self.play_modes,
            self.play_sel,
            self.focus == SetupFocus::Playback,
            right[1],
            f,
            theme,
        );
        Paragraph::new(format!(
            "[(Tab) Focus | (▲▼) Move | (Enter) Apply | (t) Theme | (Esc) Close] {}",
            self.notice
        ))
        .block(
            Block::bordered()
                .title_top("Setup")
                .style(Style::default().fg(theme.player_fg()).bg(theme.player_bg())),
        )
        .render(shell[1], f.buffer_mut());
    }

    pub fn advance_focus(&mut self) {
        self.focus = self.focus.next();
    }

    pub fn move_selection(&mut self, delta: i32) {
        let (len, sel) = match self.focus {
            SetupFocus::MidiIn => (self.midi_in.len(), &mut self.midi_in_sel),
            SetupFocus::MidiOut => (self.midi_out.len(), &mut self.midi_out_sel),
            SetupFocus::Audio => (self.audio_devices.len(), &mut self.audio_sel),
            SetupFocus::Playback => (self.play_modes.len(), &mut self.play_sel),
        };
        if len == 0 {
            return;
        }
        let next = *sel as i32 + delta;
        *sel = next.clamp(0, len as i32 - 1) as usize;
    }

    /// Currently selected playback mode as mpv `audio_only`.
    pub fn play_audio_only(&self) -> bool {
        self.play_sel == 0
    }
}

/// Bottom info panel: current stream, local file, or empty player + progress gauge.
pub struct PlayerView<'a> {
    pub media: Media<'a>,
    pub playback_time: f64,
    pub volume: f64,
    pub theme: &'a Theme,
}

impl PlayerView<'_> {
    pub fn render(self, f: &mut Frame<'_>, area: Rect) {
        let gauge_layout = gauge_rect(area);

        match self.media {
            Media::Stream(res) => {
                let duration = res.get_duration() as f64;
                let ratio = if duration > 0.0 {
                    (self.playback_time / duration).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                player_block(self.theme)
                    .title_top(format!(
                        "{} - {}:{}",
                        res.get_name(),
                        format_time(self.playback_time as u32),
                        format_time(res.get_duration()),
                    ))
                    .title_alignment(HorizontalAlignment::Center)
                    .title_top(format!("[Vol:{}]", self.volume))
                    .title_alignment(HorizontalAlignment::Right)
                    .title_bottom("['q' Quit | ▲▼ Vol | ◀▶ Seek | Home/End | 'y' Yank | 'd' DL | 'o' Search | 't' Script | 'e' Setup | 'P' List | 's' Suggest]")
                    .title_alignment(HorizontalAlignment::Center)
                    .render(area, f.buffer_mut());
                render_gauge(f, gauge_layout, ratio, self.theme);
            }
            Media::File(tagged, name) => {
                let file_name = Path::new(name)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let file_duration = tagged.properties().duration().as_secs();
                let ratio = if file_duration > 0 {
                    self.playback_time / file_duration as f64
                } else {
                    0.0
                };
                player_block(self.theme)
                    .title_top(format!(
                        "{} - {}:{}",
                        file_name,
                        format_time(self.playback_time as u32),
                        format_time(file_duration as u32),
                    ))
                    .title_alignment(HorizontalAlignment::Center)
                    .title_bottom("['q' Quit | ▲▼ Vol | ◀▶ Seek | Home/End | 'o' Search | 't' Script | 'e' Setup | 'P' List | 's' Suggest]")
                    .title_alignment(HorizontalAlignment::Center)
                    .render(area, f.buffer_mut());
                render_gauge(f, gauge_layout, ratio, self.theme);
            }
            Media::Empty => {
                player_block(self.theme)
                    .title_alignment(HorizontalAlignment::Center)
                    .title_bottom(
                        "['q' Quit | 'o' Search | 't' Script | 'e' Setup | 'P' List | 's' Suggest]",
                    )
                    .title_alignment(HorizontalAlignment::Center)
                    .render(area, f.buffer_mut());
                render_gauge(f, gauge_layout, 0.0, self.theme);
            }
            Media::Missing => warn!("Render conditions wrong"),
        }
    }
}

/// Inner layout for the gauge widget, centered vertically within the info panel.
fn gauge_rect(area: Rect) -> Rect {
    area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    })
    .centered_vertically(Constraint::Percentage(50))
}

/// Progress gauge with the given ratio.
fn render_gauge(f: &mut Frame<'_>, area: Rect, ratio: f64, theme: &Theme) {
    Gauge::default()
        .block(
            Block::bordered().style(Style::default().fg(theme.gauge_fill()).bg(theme.gauge_bg())),
        )
        .ratio(ratio)
        .render(area, f.buffer_mut());
}

/// Standard info block with theme colors.
fn player_block(theme: &Theme) -> Block<'static> {
    Block::bordered().style(Style::default().fg(theme.player_fg()).bg(theme.player_bg()))
}
