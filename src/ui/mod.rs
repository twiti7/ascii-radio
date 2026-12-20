pub mod font;
pub mod theme;
pub mod visualizer;

use crate::audio::analyzer::AudioAnalyzer;
use crate::audio::engine::PlaybackState;
use crate::audio::eq::{EqConfig, EqPreset, EQ_BAND_COUNT, EQ_BAND_LABELS, EQ_MAX_DB, EQ_MIN_DB};
use crate::stations::{normalized_country, Station};
use crate::ui::font::{marquee_slice, render_big_text, FontStyle};
use crate::ui::theme::Theme;
use crate::ui::visualizer::{render_visualizer, VisualizerMode};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StationListRow {
    Header { country: String, count: usize },
    Station(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputField {
    Url,
    Name,
    Country,
    Genre,
}

impl InputField {
    pub fn next(self) -> Self {
        match self {
            Self::Url => Self::Name,
            Self::Name => Self::Country,
            Self::Country => Self::Genre,
            Self::Genre => Self::Url,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Url => Self::Genre,
            Self::Name => Self::Url,
            Self::Country => Self::Name,
            Self::Genre => Self::Country,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TextFieldState {
    pub text: String,
    pub cursor_char: usize,
}

impl TextFieldState {
    pub fn new(initial: &str) -> Self {
        let len = initial.chars().count();
        Self {
            text: initial.to_string(),
            cursor_char: len,
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|&c| c != '\r' && c != '\n').collect();
        if clean.is_empty() {
            return;
        }
        let byte_idx = self.byte_index(self.cursor_char);
        self.text.insert_str(byte_idx, &clean);
        self.cursor_char += clean.chars().count();
    }

    pub fn insert_char(&mut self, ch: char) {
        let byte_idx = self.byte_index(self.cursor_char);
        self.text.insert(byte_idx, ch);
        self.cursor_char += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor_char == 0 {
            return;
        }
        let end_byte = self.byte_index(self.cursor_char);
        let start_byte = self.byte_index(self.cursor_char - 1);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor_char -= 1;
    }

    pub fn delete(&mut self) {
        let total = self.text.chars().count();
        if self.cursor_char >= total {
            return;
        }
        let start_byte = self.byte_index(self.cursor_char);
        let end_byte = self.byte_index(self.cursor_char + 1);
        self.text.replace_range(start_byte..end_byte, "");
    }

    pub fn move_left(&mut self) {
        self.cursor_char = self.cursor_char.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let total = self.text.chars().count();
        if self.cursor_char < total {
            self.cursor_char += 1;
        }
    }

    pub fn home(&mut self) {
        self.cursor_char = 0;
    }

    pub fn end(&mut self) {
        self.cursor_char = self.text.chars().count();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor_char = 0;
    }

    fn byte_index(&self, char_idx: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_idx)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }
}

#[derive(Debug, Clone)]
pub struct StationFormState {
    pub editing_index: Option<usize>,
    pub active_field: InputField,
    pub url: TextFieldState,
    pub name: TextFieldState,
    pub country: TextFieldState,
    pub genre: TextFieldState,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    None,
    StationForm(StationFormState),
    ConfirmDelete { index: usize, name: String },
    Equalizer { selected_band: usize },
    Help,
}

pub struct UiSnapshot<'a> {
    pub stations: &'a [Station],
    pub filtered_indices: &'a [usize],
    pub list_rows: &'a [StationListRow],
    pub selected_row_index: Option<usize>,
    pub country_filter: Option<&'a str>,
    pub playing_index: Option<usize>,
    pub state: PlaybackState,
    pub track_title: &'a str,
    pub icy_genre: &'a str,
    pub codec_info: &'a str,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_kbps: Option<u32>,
    pub output_format_label: &'a str,
    pub elapsed_secs: u64,
    pub volume: f32,
    pub muted: bool,
    pub search_active: bool,
    pub search_query: &'a str,
    pub vis_mode: VisualizerMode,
    pub font_style: FontStyle,
    pub eq_config: EqConfig,
    pub theme: Theme,
    pub analyzer: &'a AudioAnalyzer,
    pub tick: usize,
    pub modal: &'a ActiveModal,
    pub diagnostics: Option<crate::audio::output::AudioDiagnostics>,
    pub save_error: Option<&'a str>,
    pub status_toast: Option<&'a str>,
    pub last_error: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UiGeometry {
    pub station_list_inner: Rect,
    pub visualizer_inner: Rect,
}

pub fn render_app(
    frame: &mut Frame<'_>,
    snap: &UiSnapshot<'_>,
    list_state: &mut ListState,
) -> UiGeometry {
    let area = frame.area();
    let mut geo = UiGeometry::default();

    let header_h = if area.height >= 22 { 5 } else { 3 };
    let shortcuts = footer_shortcuts(area, snap.search_active);
    let footer_h =
        if snap.save_error.is_some() || (snap.diagnostics.is_some() && !snap.search_active) {
            1
        } else {
            shortcuts.len().max(1) as u16
        };
    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Min(8),
            Constraint::Length(footer_h),
        ])
        .split(area);

    render_header(frame, root_chunks[0], snap);

    let body_chunks = if area.width >= 76 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(37), Constraint::Percentage(63)])
            .split(root_chunks[1])
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
            .split(root_chunks[1])
    };

    geo.station_list_inner = render_station_pane(frame, body_chunks[0], snap, list_state);
    geo.visualizer_inner = render_right_pane(frame, body_chunks[1], snap);

    render_footer(frame, root_chunks[2], snap, &shortcuts);

    match snap.modal {
        ActiveModal::None => {}
        ActiveModal::StationForm(form) => render_station_form_modal(frame, area, form, &snap.theme),
        ActiveModal::ConfirmDelete { name, .. } => {
            render_delete_modal(frame, area, name, &snap.theme)
        }
        ActiveModal::Equalizer { selected_band } => {
            render_eq_modal(frame, area, *selected_band, snap.eq_config, &snap.theme)
        }
        ActiveModal::Help => render_help_modal(frame, area, &snap.theme),
    }

    geo
}

fn render_header(frame: &mut Frame<'_>, area: Rect, snap: &UiSnapshot<'_>) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(snap.theme.border_type())
        .border_style(Style::default().fg(snap.theme.primary));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 12 || inner.height == 0 {
        return;
    }

    let (status_label, status_color) = match snap.state {
        PlaybackState::Stopped => (
            if snap.theme.ascii_only {
                "[STOPPED]"
            } else {
                "■ STOPPED"
            },
            snap.theme.muted,
        ),
        PlaybackState::Buffering => {
            let spinner = if snap.theme.ascii_only {
                ["|", "/", "-", "\\"][snap.tick % 4]
            } else {
                ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"][snap.tick % 8]
            };
            (
                match spinner {
                    _ if snap.theme.ascii_only => "CONNECTING",
                    _ => "◌ BUFFERING",
                },
                snap.theme.warn_badge,
            )
        }
        PlaybackState::Playing => (
            if snap.theme.ascii_only {
                "* LIVE"
            } else {
                "● LIVE"
            },
            snap.theme.live_badge,
        ),
        PlaybackState::Paused => (
            if snap.theme.ascii_only {
                "|| PAUSED"
            } else {
                "⏸ PAUSED"
            },
            snap.theme.warn_badge,
        ),
        PlaybackState::Reconnecting => (
            if snap.theme.ascii_only {
                "~ RETRY"
            } else {
                "↻ RECONNECT"
            },
            snap.theme.warn_badge,
        ),
        PlaybackState::Error => (
            if snap.theme.ascii_only {
                "! ERROR"
            } else {
                "✖ ERROR"
            },
            snap.theme.err_badge,
        ),
    };

    let vol_pct = (snap.volume * 100.0).round() as u32;
    let vol_bar_w = 10usize;
    let filled = ((snap.volume.min(1.0) * vol_bar_w as f32).round() as usize).min(vol_bar_w);
    let fill_ch = if snap.theme.ascii_only { '#' } else { '█' };
    let empty_ch = if snap.theme.ascii_only { '-' } else { '░' };
    let vol_bar: String = std::iter::repeat_n(fill_ch, filled)
        .chain(std::iter::repeat_n(empty_ch, vol_bar_w - filled))
        .collect();
    let mute_tag = if snap.muted { " [MUTE]" } else { "" };

    let right_col_w = 34usize.min((inner.width as usize) / 2);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(10), Constraint::Length(right_col_w as u16)])
        .split(inner);

    // Left: Big logo if height >= 3, else compact logo
    if inner.height >= 3 && cols[0].width >= 28 {
        let logo_style = if snap.theme.ascii_only {
            FontStyle::ClassicAscii
        } else {
            FontStyle::Block
        };
        let logo_lines = render_big_text("ASCII RADIO", logo_style, cols[0].width as usize, 0);
        let lines: Vec<Line<'static>> = logo_lines
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let c = if i == 0 {
                    snap.theme.accent
                } else {
                    snap.theme.primary
                };
                Line::from(Span::styled(
                    s,
                    Style::default().fg(c).add_modifier(Modifier::BOLD),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), cols[0]);
    } else {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "ASCII RADIO ",
                    Style::default()
                        .fg(snap.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    concat!("v", env!("CARGO_PKG_VERSION")),
                    Style::default().fg(snap.theme.muted),
                ),
            ])),
            cols[0],
        );
    }

    // Right: Status, Volume, Theme/Font
    let mut right_lines = Vec::new();
    right_lines.push(Line::from(vec![
        Span::styled(
            status_label,
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("{} ", snap.theme.kind.name()),
            Style::default().fg(snap.theme.secondary),
        ),
    ]));

    if inner.height >= 2 {
        right_lines.push(Line::from(vec![
            Span::styled("VOL ", Style::default().fg(snap.theme.muted)),
            Span::styled(
                vol_bar,
                Style::default().fg(if snap.muted {
                    snap.theme.muted
                } else {
                    snap.theme.primary
                }),
            ),
            Span::styled(
                format!(" {:>3}%{}", vol_pct, mute_tag),
                Style::default().fg(if snap.muted {
                    snap.theme.warn_badge
                } else {
                    snap.theme.text
                }),
            ),
        ]));
    }

    if inner.height >= 3 {
        let tech = if snap.codec_info.is_empty() {
            format!("OUT: {}  [t] Theme", snap.output_format_label)
        } else {
            let sr_khz = snap.sample_rate as f32 / 1000.0;
            let br = snap
                .bitrate_kbps
                .map(|b| format!(" {}k", b))
                .unwrap_or_default();
            let arrow = if snap.theme.ascii_only { "->" } else { "→" };
            format!(
                "{} {:.1}kHz{} {} {}",
                snap.codec_info, sr_khz, br, arrow, snap.output_format_label
            )
        };
        right_lines.push(Line::from(Span::styled(
            truncate_chars(&tech, cols[1].width as usize),
            Style::default().fg(snap.theme.muted),
        )));
    }

    frame.render_widget(
        Paragraph::new(right_lines).alignment(Alignment::Right),
        cols[1],
    );
}

fn render_station_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    snap: &UiSnapshot<'_>,
    list_state: &mut ListState,
) -> Rect {
    let country_tag = snap.country_filter.unwrap_or("ALL");
    let title = format!(
        " STATIONS [c: {}] ({}/{}) ",
        country_tag,
        snap.filtered_indices.len(),
        snap.stations.len()
    );
    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(snap.theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(snap.theme.border_type())
        .border_style(Style::default().fg(snap.theme.primary));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 6 || inner.height < 2 {
        return inner;
    }

    let (search_rect, list_rect) = if snap.search_active || !snap.search_query.is_empty() {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(inner);
        (Some(chunks[0]), chunks[1])
    } else {
        (None, inner)
    };

    if let Some(sr) = search_rect {
        let prefix = if snap.search_active {
            "Filter> "
        } else {
            "Filter: "
        };
        let cursor = if snap.search_active && (snap.tick / 10).is_multiple_of(2) {
            "_"
        } else {
            ""
        };
        let line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(snap.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}{}", snap.search_query, cursor),
                Style::default().fg(snap.theme.text),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), sr);
    }

    if snap.filtered_indices.is_empty() {
        frame.render_widget(
            Paragraph::new("No matching stations. Press [a] to add or [Esc] to clear filter.")
                .style(Style::default().fg(snap.theme.muted))
                .wrap(Wrap { trim: true }),
            list_rect,
        );
        return list_rect;
    }

    let max_w = list_rect.width as usize;
    let items: Vec<ListItem<'static>> = snap
        .list_rows
        .iter()
        .map(|row| match row {
            StationListRow::Header { country, count } => {
                let label = format!(" {} ({}) ", country.to_ascii_uppercase(), count);
                let label_chars = label.chars().count();
                let left_bar = if snap.theme.ascii_only {
                    "--"
                } else {
                    "──"
                };
                let right_len = max_w.saturating_sub(2 + label_chars);
                let right_ch = if snap.theme.ascii_only { '-' } else { '─' };
                let right_bar: String = std::iter::repeat_n(right_ch, right_len).collect();
                ListItem::new(Line::from(vec![
                    Span::styled(left_bar, Style::default().fg(snap.theme.muted)),
                    Span::styled(
                        label,
                        Style::default()
                            .fg(snap.theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(right_bar, Style::default().fg(snap.theme.muted)),
                ]))
            }
            StationListRow::Station(idx) => {
                let st = &snap.stations[*idx];
                let is_playing = snap.playing_index == Some(*idx)
                    && matches!(
                        snap.state,
                        PlaybackState::Playing
                            | PlaybackState::Buffering
                            | PlaybackState::Reconnecting
                            | PlaybackState::Paused
                    );

                let play_glyph = if is_playing {
                    if snap.theme.ascii_only {
                        "> "
                    } else if snap.state == PlaybackState::Playing
                        && (snap.tick / 8).is_multiple_of(2)
                    {
                        "▶ "
                    } else {
                        "♪ "
                    }
                } else {
                    "  "
                };

                let fav_glyph = if st.favorite {
                    if snap.theme.ascii_only {
                        "* "
                    } else {
                        "★ "
                    }
                } else {
                    "  "
                };

                let fmt_tag = format!("[{}]", st.format);
                let reserved = 4 + fmt_tag.len() + 1;
                let name_budget = max_w.saturating_sub(reserved).max(4);
                let name_display = truncate_chars(&st.name, name_budget);
                let pad = max_w.saturating_sub(4 + name_display.chars().count() + fmt_tag.len());

                let line1 = Line::from(vec![
                    Span::styled(
                        play_glyph,
                        Style::default()
                            .fg(if is_playing {
                                snap.theme.live_badge
                            } else {
                                snap.theme.muted
                            })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(fav_glyph, Style::default().fg(snap.theme.warn_badge)),
                    Span::styled(
                        name_display,
                        Style::default()
                            .fg(if is_playing {
                                snap.theme.accent
                            } else {
                                snap.theme.text
                            })
                            .add_modifier(if is_playing {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    ),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(fmt_tag, Style::default().fg(snap.theme.secondary)),
                ]);

                if st.genre.is_empty() {
                    ListItem::new(line1)
                } else {
                    let genre_line = Line::from(vec![
                        Span::raw("    "),
                        Span::styled(
                            truncate_chars(&st.genre, max_w.saturating_sub(4)),
                            Style::default().fg(snap.theme.muted),
                        ),
                    ]);
                    ListItem::new(vec![line1, genre_line])
                }
            }
        })
        .collect();

    list_state.select(snap.selected_row_index);

    let list = List::new(items).highlight_style(
        Style::default()
            .bg(snap.theme.highlight_bg)
            .fg(snap.theme.highlight_fg)
            .add_modifier(Modifier::BOLD),
    );

    frame.render_stateful_widget(list, list_rect, list_state);
    list_rect
}

fn render_right_pane(frame: &mut Frame<'_>, area: Rect, snap: &UiSnapshot<'_>) -> Rect {
    let top_h = if area.height >= 16 { 9 } else { 6 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(top_h), Constraint::Min(5)])
        .split(area);

    render_now_playing(frame, chunks[0], snap);
    render_visualizer_pane(frame, chunks[1], snap)
}

fn render_now_playing(frame: &mut Frame<'_>, area: Rect, snap: &UiSnapshot<'_>) {
    let block = Block::default()
        .title(Span::styled(
            " NOW PLAYING ",
            Style::default()
                .fg(snap.theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(snap.theme.border_type())
        .border_style(Style::default().fg(snap.theme.secondary));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height == 0 {
        return;
    }

    let station_opt = snap.playing_index.and_then(|i| snap.stations.get(i));
    let station_name = station_opt
        .map(|s| s.name.as_str())
        .unwrap_or("READY TO PLAY");

    let mut lines = Vec::new();
    let w = inner.width as usize;

    // Big ASCII/Block station title when height >= 6
    if inner.height >= 6 && snap.font_style != FontStyle::Compact {
        let effective_style = if snap.theme.ascii_only && snap.font_style == FontStyle::Block {
            FontStyle::ClassicAscii
        } else {
            snap.font_style
        };
        let big = render_big_text(station_name, effective_style, w, snap.tick);
        for (i, row) in big.into_iter().enumerate() {
            let color = if i == 0 {
                snap.theme.accent
            } else {
                snap.theme.primary
            };
            lines.push(Line::from(Span::styled(
                row,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            marquee_slice(station_name, w, snap.tick),
            Style::default()
                .fg(snap.theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
    }

    // Track title / stream metadata
    let track_display = if !snap.track_title.is_empty() {
        snap.track_title.to_string()
    } else if let Some(err) = snap.last_error {
        format!("! {err}")
    } else if station_opt.is_some() {
        match snap.state {
            PlaybackState::Buffering => "Connecting to stream...".to_string(),
            PlaybackState::Reconnecting => "Connection lost, reconnecting...".to_string(),
            _ => "Live Broadcast (no ICY track title)".to_string(),
        }
    } else {
        "Press [Enter] to play, [a] to add URL, or paste stream URL!".to_string()
    };

    let track_prefix = if snap.theme.ascii_only { "> " } else { "♫ " };
    let track_budget = w.saturating_sub(2);
    lines.push(Line::from(vec![
        Span::styled(
            track_prefix,
            Style::default()
                .fg(snap.theme.secondary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            marquee_slice(&track_display, track_budget, snap.tick),
            Style::default().fg(
                if snap.last_error.is_some() && snap.track_title.is_empty() {
                    snap.theme.err_badge
                } else {
                    snap.theme.text
                },
            ),
        ),
    ]));

    // Elapsed time + country + genre + URL line
    if inner.height >= 5 {
        let hh = snap.elapsed_secs / 3600;
        let mm = (snap.elapsed_secs % 3600) / 60;
        let ss = snap.elapsed_secs % 60;
        let time_str = format!("{:02}:{:02}:{:02}", hh, mm, ss);
        let genre = if !snap.icy_genre.is_empty() {
            snap.icy_genre
        } else {
            station_opt.map(|s| s.genre.as_str()).unwrap_or("")
        };
        let country = station_opt.map(normalized_country).unwrap_or("");
        let sep = if snap.theme.ascii_only {
            " - "
        } else {
            " • "
        };
        let meta_desc = match (country.is_empty(), genre.is_empty()) {
            (false, false) => format!("{country}{sep}{genre}"),
            (false, true) => country.to_string(),
            (true, false) => genre.to_string(),
            (true, true) => String::new(),
        };
        let url_str = station_opt.map(|s| s.url.as_str()).unwrap_or("");
        let info_str = if meta_desc.is_empty() {
            format!("TIME {}   {}", time_str, url_str)
        } else {
            format!("TIME {}   {}   {}", time_str, meta_desc, url_str)
        };
        lines.push(Line::from(Span::styled(
            truncate_chars(&info_str, w),
            Style::default().fg(snap.theme.muted),
        )));
    }

    if let Some(toast) = snap.status_toast {
        lines.push(Line::from(Span::styled(
            truncate_chars(toast, w),
            Style::default()
                .fg(snap.theme.live_badge)
                .add_modifier(Modifier::BOLD),
        )));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_visualizer_pane(frame: &mut Frame<'_>, area: Rect, snap: &UiSnapshot<'_>) -> Rect {
    let eq_label = if snap.eq_config.is_flat() && snap.eq_config.preset == EqPreset::Flat {
        "Flat".to_string()
    } else {
        snap.eq_config.preset.label().to_string()
    };
    let eq_color = if snap.eq_config.is_flat() {
        snap.theme.muted
    } else {
        snap.theme.accent
    };
    let loud_label = if snap.eq_config.loudness {
        " [l] LOUD: ON "
    } else {
        " [l] LOUD: OFF "
    };
    let loud_color = if snap.eq_config.loudness {
        snap.theme.live_badge
    } else {
        snap.theme.muted
    };
    let block = Block::default()
        .title(Line::from(vec![
            Span::styled(
                format!(" AUDIO METER [v] {} ", snap.vis_mode.label()),
                Style::default()
                    .fg(snap.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" [g] EQ: {} ", eq_label),
                Style::default().fg(eq_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                loud_label,
                Style::default().fg(loud_color).add_modifier(Modifier::BOLD),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(snap.theme.border_type())
        .border_style(Style::default().fg(snap.theme.primary));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    render_visualizer(frame, inner, snap.vis_mode, snap.analyzer, &snap.theme);
    inner
}

fn footer_shortcuts(area: Rect, search: bool) -> Vec<&'static str> {
    let width = usize::from(area.width);
    let max_rows = match area.height {
        0..=13 => 1,
        14..=19 => 2,
        _ => 3,
    };
    let menus: &[&str] = if search {
        &[
            "[Type]Filter [Up/Down]Select [Enter]Play [Esc]Cancel",
            "[Enter]Play [Esc]Cancel",
            "[Esc]Cancel",
            "Esc",
        ]
    } else {
        &[
            "[Enter]Play [Space]Pause [s]Stop [+/-]Vol [m]Mute [c]Country [a]Add [p]Paste [e]Edit [d]Del [*]Fav [/]Find [b]Browser [v]VU [i]Stats [g]EQ [l]Loud [t]Theme [f]Font [?]Help [q]Quit",
            "[Enter]Play [Space]Pause [s]Stop [+/-]Vol [m]Mute [/]Find [b]Browser [a]Add [*]Fav [v]VU [g]EQ [?]Help [q]Quit",
            "[Enter]Play [Space]Pause [+/-]Vol [b]Browser [v]VU [?]Help [q]Quit",
            "[Enter]Play [b]Browser [?]Help [q]Quit",
            "[b]Browser [?]Help [q]Quit",
            "[?]Help [q]Quit",
            "[?]Help",
            "?"
        ]
    };
    for &menu in menus {
        let mut lines = Vec::with_capacity(max_rows);
        // Find the narrowest balanced layout for the fewest possible rows.
        // Each ASCII key/action pair stays on one line.
        for rows in 1..=max_rows {
            for limit in (menu.len() + 1).div_ceil(rows).saturating_sub(1)..=width {
                lines.clear();
                let mut rest = menu;
                while lines.len() < rows {
                    if rest.len() <= limit {
                        lines.push(rest);
                        return lines;
                    }
                    let Some(end) = rest[..=limit].rfind(' ') else {
                        break;
                    };
                    lines.push(&rest[..end]);
                    rest = &rest[end + 1..];
                }
            }
        }
    }
    Vec::new()
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, snap: &UiSnapshot<'_>, shortcuts: &[&str]) {
    if let Some(error) = snap.save_error {
        frame.render_widget(
            Paragraph::new(error).style(Style::default().fg(snap.theme.err_badge)),
            area,
        );
        return;
    }
    if let Some(stats) = snap.diagnostics.filter(|_| !snap.search_active) {
        let fill = stats
            .buffered_percent
            .map(|percent| format!("{percent}%"))
            .unwrap_or_else(|| "--".into());
        let line = format!(
            " Buffer {fill:>4} | Underruns {} | Reconnects {} | HLS retries {} skipped {} | [i] Hide",
            stats.underruns, stats.reconnects,stats.hls_retries,stats.hls_skipped
        );
        frame.render_widget(
            Paragraph::new(line).style(Style::default().fg(snap.theme.primary)),
            area,
        );
        return;
    }
    for (row, line) in shortcuts.iter().take(area.height as usize).enumerate() {
        let mut x = area.x + area.width.saturating_sub(line.len() as u16) / 2;
        for item in line.split_whitespace() {
            let (key, label) = item.split_at(item.find(']').map_or(item.len(), |i| i + 1));
            let y = area.y + row as u16;
            frame
                .buffer_mut()
                .set_string(x, y, key, Style::default().fg(snap.theme.primary));
            x += key.len() as u16;
            frame
                .buffer_mut()
                .set_string(x, y, label, Style::default().fg(snap.theme.text));
            x += label.len() as u16 + 1;
        }
    }
}

fn render_station_form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &StationFormState,
    theme: &Theme,
) {
    let modal_w = area.width.clamp(36, 74);
    let modal_h = 17u16.min(area.height);
    let rect = centered_rect(modal_w, modal_h, area);

    frame.render_widget(Clear, rect);
    let title = if form.editing_index.is_some() {
        " EDIT STATION "
    } else {
        " ADD STREAM STATION (PASTE URL) "
    };
    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(Style::default().fg(theme.accent));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let field_line = |label: &str, field: &TextFieldState, active: bool, placeholder: &str| {
        let mut spans = vec![Span::styled(
            format!("{label:<8}"),
            Style::default()
                .fg(if active { theme.accent } else { theme.muted })
                .add_modifier(Modifier::BOLD),
        )];
        let max_chars = inner.width.saturating_sub(10) as usize;
        if field.text.is_empty() && !active {
            spans.push(Span::styled(
                truncate_chars(placeholder, max_chars),
                Style::default().fg(theme.muted),
            ));
        } else {
            let display = if active {
                format_with_cursor(field, max_chars)
            } else {
                truncate_chars(&field.text, max_chars)
            };
            spans.push(Span::styled(
                display,
                Style::default().fg(theme.text).bg(if active {
                    theme.highlight_bg
                } else {
                    ratatui::style::Color::Reset
                }),
            ));
        }
        Line::from(spans)
    };

    let mut lines = vec![
        Line::from(Span::styled(
            "Paste stream URL (Ctrl+V / right-click / Ctrl+P from clipboard):",
            Style::default().fg(theme.muted),
        )),
        Line::raw(""),
        field_line(
            "URL*:",
            &form.url,
            form.active_field == InputField::Url,
            "https://stream.example.com/radio.aac",
        ),
        Line::raw(""),
        field_line(
            "Name:",
            &form.name,
            form.active_field == InputField::Name,
            "(optional - auto from ICY / URL)",
        ),
        Line::raw(""),
        field_line(
            "Country:",
            &form.country,
            form.active_field == InputField::Country,
            "(optional - e.g. Poland, United Kingdom, USA)",
        ),
        Line::raw(""),
        field_line(
            "Genre:",
            &form.genre,
            form.active_field == InputField::Genre,
            "(optional - e.g. Rock, Ambient)",
        ),
        Line::raw(""),
    ];

    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(
            truncate_chars(err, inner.width as usize),
            Style::default()
                .fg(theme.err_badge)
                .add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "[Tab] Next field   [Ctrl+P] Paste clipboard   [Enter] Save & Play   [Esc] Cancel",
            Style::default().fg(theme.secondary),
        )));
    }

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn render_delete_modal(frame: &mut Frame<'_>, area: Rect, name: &str, theme: &Theme) {
    let rect = centered_rect(area.width.clamp(34, 56), 7u16.min(area.height), area);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Span::styled(
            " DELETE STATION ",
            Style::default()
                .fg(theme.err_badge)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(Style::default().fg(theme.err_badge));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let lines = vec![
        Line::raw(""),
        Line::from(vec![
            Span::styled("Remove ", Style::default().fg(theme.text)),
            Span::styled(
                truncate_chars(name, inner.width.saturating_sub(10) as usize),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("?", Style::default().fg(theme.text)),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "[y / Enter] Confirm Delete    [n / Esc] Cancel",
            Style::default().fg(theme.secondary),
        )),
    ];

    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
}

fn render_eq_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    selected_band: usize,
    eq_config: EqConfig,
    theme: &Theme,
) {
    let rect = centered_rect(area.width.clamp(46, 66), area.height.clamp(14, 21), area);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Span::styled(
            " 7-BAND GRAPHIC EQUALIZER (-12..+12 dB) ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(Style::default().fg(theme.accent));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width < 24 || inner.height < 8 {
        return;
    }

    let bands = eq_config.active_bands();
    let bypass_note = if eq_config.is_bypass() {
        " (Bypass)"
    } else {
        ""
    };
    let (loud_badge, loud_style) = if eq_config.loudness {
        (
            "[ON]",
            Style::default()
                .fg(theme.live_badge)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("[OFF]", Style::default().fg(theme.muted))
    };
    let preset_line = Line::from(vec![
        Span::styled("Preset: ", Style::default().fg(theme.muted)),
        Span::styled(
            format!("< {} >{}", eq_config.preset.label(), bypass_note),
            Style::default()
                .fg(if eq_config.is_flat() {
                    theme.text
                } else {
                    theme.accent
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("    Loudness: ", Style::default().fg(theme.muted)),
        Span::styled(loud_badge, loud_style),
    ]);

    let col_w = ((inner.width as usize).saturating_sub(2) / EQ_BAND_COUNT).clamp(5, 8);
    let total_w = col_w * EQ_BAND_COUNT;
    let left_pad = (inner.width as usize).saturating_sub(total_w) / 2;

    let mut lines = vec![preset_line, Line::raw("")];

    // Signed dB values row
    let mut val_spans = vec![Span::raw(" ".repeat(left_pad))];
    for (i, &db) in bands.iter().enumerate() {
        let txt = if db.abs() < 0.05 {
            "  0".to_string()
        } else if (db - db.round()).abs() < 0.05 {
            format!("{:+3}", db.round() as i32)
        } else {
            format!("{db:+.1}")
        };
        let cell = format!("{txt:^width$}", width = col_w);
        let style = if i == selected_band {
            Style::default()
                .fg(theme.highlight_fg)
                .bg(theme.highlight_bg)
                .add_modifier(Modifier::BOLD)
        } else if db > 0.05 {
            Style::default().fg(theme.vu_low)
        } else if db < -0.05 {
            Style::default().fg(theme.secondary)
        } else {
            Style::default().fg(theme.muted)
        };
        val_spans.push(Span::styled(cell, style));
    }
    lines.push(Line::from(val_spans));

    // Vertical faders
    let track_rows = (inner.height as usize).saturating_sub(6).clamp(5, 9);
    let mid_row = track_rows / 2;
    let thumb_glyph = if theme.ascii_only { "###" } else { "███" };
    let fill_glyph = if theme.ascii_only { " # " } else { " █ " };
    let zero_glyph = if theme.ascii_only { "-+-" } else { "─┼─" };
    let rail_glyph = if theme.ascii_only { " | " } else { " │ " };

    for r in 0..track_rows {
        let mut row_spans = vec![Span::raw(" ".repeat(left_pad))];
        for (i, &db) in bands.iter().enumerate() {
            let norm = ((EQ_MAX_DB - db) / (EQ_MAX_DB - EQ_MIN_DB)).clamp(0.0, 1.0);
            let thumb_row = (norm * (track_rows - 1) as f32).round() as usize;
            let in_fill = (r < mid_row && r > thumb_row) || (r > mid_row && r < thumb_row);
            let (glyph, color) = if r == thumb_row {
                let c = if i == selected_band {
                    theme.accent
                } else {
                    theme.primary
                };
                (thumb_glyph, c)
            } else if in_fill {
                let c = if db > 6.0 {
                    theme.vu_high
                } else if db > 0.05 {
                    theme.vu_mid
                } else {
                    theme.secondary
                };
                (fill_glyph, c)
            } else if r == mid_row {
                (zero_glyph, theme.muted)
            } else {
                (rail_glyph, theme.muted)
            };
            let cell = format!("{glyph:^width$}", width = col_w);
            let mut style = Style::default().fg(color);
            if i == selected_band {
                style = style.bg(theme.highlight_bg);
            }
            row_spans.push(Span::styled(cell, style));
        }
        lines.push(Line::from(row_spans));
    }

    // Frequency labels row
    let mut lbl_spans = vec![Span::raw(" ".repeat(left_pad))];
    for (i, &label) in EQ_BAND_LABELS.iter().enumerate() {
        let cell = format!("{label:^width$}", width = col_w);
        let style = if i == selected_band {
            Style::default()
                .fg(theme.accent)
                .bg(theme.highlight_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        lbl_spans.push(Span::styled(cell, style));
    }
    lines.push(Line::from(lbl_spans));
    lines.push(Line::raw(""));

    let help_text = if theme.ascii_only {
        "[<-/->]Band [Up/Dn]+/-1dB [p]Preset [l]Loud [0]Zero [r]Flat"
    } else {
        "[←/→]Band [↑/↓]±1dB [p]Preset [l]Loud [0]Zero [r]Flat [Esc]"
    };
    lines.push(Line::from(Span::styled(
        truncate_chars(help_text, inner.width as usize),
        Style::default().fg(theme.secondary),
    )));

    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_help_modal(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    let rect = centered_rect(area.width.clamp(42, 68), area.height.clamp(12, 24), area);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .title(Span::styled(
            " ASCII RADIO - KEYBOARD & MOUSE HELP ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(theme.border_type())
        .border_style(Style::default().fg(theme.accent));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let rows = vec![
        ("Up/Down, j/k, Click", "Select station"),
        ("Enter / Double-Click", "Play selected station"),
        ("Space / s", "Pause-Resume / Stop"),
        ("+/- or Left/Right", "Volume up / down (m = Mute)"),
        ("a / e / d", "Add URL / Edit / Delete station"),
        ("p or Ctrl+V on main", "Quick paste stream URL & add"),
        ("* (asterisk)", "Toggle favorite station"),
        ("c", "Cycle country filter"),
        ("/ or b", "Local search / Radio Browser"),
        ("i", "Toggle audio diagnostics"),
        ("v", "Cycle 7 VU meter / spectrum modes"),
        ("g", "7-band Graphic Equalizer & presets"),
        ("l", "Toggle Loudness contour (dynamic bass/treble)"),
        ("t / f", "Cycle 5 themes / 3 ASCII fonts"),
        ("q / Ctrl+C", "Quit"),
    ];

    let mut lines: Vec<Line<'static>> = rows
        .into_iter()
        .map(|(k, d)| {
            Line::from(vec![
                Span::styled(
                    format!("{k:<22}"),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(d, Style::default().fg(theme.text)),
            ])
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Supports MP3, AAC/ADTS, Shoutcast/ICY, HLS (.m3u8), Ogg/Vorbis, FLAC, PLS, M3U",
        Style::default().fg(theme.muted),
    )));
    lines.push(Line::from(Span::styled(
        "Press [Esc], [?], or [Enter] to close",
        Style::default().fg(theme.secondary),
    )));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars <= 3 {
        s.chars().take(max_chars).collect()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

fn format_with_cursor(field: &TextFieldState, max_chars: usize) -> String {
    let chars: Vec<char> = field.text.chars().collect();
    let cur = field.cursor_char.min(chars.len());
    let mut with_cur = String::with_capacity(field.text.len() + 1);
    for (i, &c) in chars.iter().enumerate() {
        if i == cur {
            with_cur.push('|');
        }
        with_cur.push(c);
    }
    if cur == chars.len() {
        with_cur.push('|');
    }

    let total = with_cur.chars().count();
    if total <= max_chars || max_chars == 0 {
        return with_cur;
    }

    // Keep cursor visible inside viewport
    let half = max_chars / 2;
    let start = cur
        .saturating_sub(half)
        .min(total.saturating_sub(max_chars));
    with_cur.chars().skip(start).take(max_chars).collect()
}
