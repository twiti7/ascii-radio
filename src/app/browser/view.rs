use super::*;
use ratatui::{
    layout::{Constraint::*, Layout},
    style::Style,
    text::{Line, Span},
    widgets::{List, ListItem, Paragraph},
};

impl App {
    pub(in crate::app) fn draw_browser(&self, f: &mut ratatui::Frame<'_>, t: &Theme) {
        let b = &self.browser;
        let area = f.area();
        let normal = Style::default().fg(t.text);
        let active = Style::default().fg(t.highlight_fg).bg(t.highlight_bg);
        let bright = Style::default().fg(t.primary);
        if area.height < 9 || area.width < 32 {
            f.render_widget(Paragraph::new("Radio Browser | Esc back"), area);
            return;
        }
        let [title, name, filters, head, body, status, notice, keys, help] = Layout::vertical([
            Length(1),
            Length(1),
            Length(1),
            Length(1),
            Min(1),
            Length(1),
            Length(1),
            Length(1),
            Length(1),
        ])
        .areas(area);
        let label = if b.recent {
            "Recent previews".to_owned()
        } else {
            format!("Page {}", b.query.page + 1)
        };
        f.render_widget(
            Line::styled(format!(" RADIO BROWSER   {label}"), bright),
            title,
        );
        let field = |i: usize, key: &str, value: &str| {
            let cursor = if b.focus == i && i < 3 { "_" } else { "" };
            Span::styled(
                format!(" {key} {value}{cursor} "),
                if b.focus == i { active } else { normal },
            )
        };
        let [query, country, genre] = &b.query.fields;
        f.render_widget(Line::from(field(0, "Search", query)), name);
        let [left, mid, right] =
            Layout::horizontal([Percentage(34), Percentage(33), Percentage(33)]).areas(filters);
        for (rect, span) in [
            (left, field(1, "Country", country)),
            (mid, field(2, "Genre", genre)),
            (
                right,
                field(
                    3,
                    if area.width >= 48 { "Quality" } else { "HQ" },
                    QUALITY[b.query.quality],
                ),
            ),
        ] {
            f.render_widget(Line::from(span), rect);
        }
        let wide = area.width >= 60;
        let width = area.width as usize - if wide { 24 } else { 4 };
        let suffix = if wide { " CC  CODEC    KBPS" } else { "" };
        f.render_widget(
            Line::styled(
                format!("    {:width$}{suffix}", "STATION"),
                Style::default().fg(t.secondary),
            ),
            head,
        );
        let items = b.rows.iter().enumerate().map(|(i, e)| {
            let saved = e.saved(&self.store);
            let live = if let Some(p) = &b.preview {
                p.row.station.url == e.station.url
            } else {
                saved.is_some()
                    && saved == self.playing_index
                    && self.state != PlaybackState::Stopped
            };
            let mark = match saved {
                Some(idx) if self.store.stations[idx].favorite => "*",
                Some(_) => "+",
                None => " ",
            };
            let info = if wide {
                format!(
                    " {:2.2}  {:7.7}  {:>4}",
                    e.code,
                    e.station.format,
                    if e.rate == 0 {
                        "-".into()
                    } else {
                        e.rate.to_string()
                    }
                )
            } else {
                String::new()
            };
            ListItem::new(format!(
                "{}{}  {:width$.width$}{info}",
                if live { ">" } else { " " },
                mark,
                e.station.name
            ))
            .style(if b.focus == RESULTS && b.selected == i {
                active
            } else if live {
                bright
            } else {
                normal
            })
        });
        let mut state = ListState::default().with_selected(Some(b.selected));
        f.render_stateful_widget(List::new(items), body, &mut state);
        let current = if let Some(p) = &b.preview {
            format!(" Preview | {:?} | {}", self.state, p.row.station.name)
        } else if let Some(i) = self.playing_index {
            format!(" {:?} | {}", self.state, self.store.stations[i].name)
        } else {
            " Ready".into()
        };
        f.render_widget(Line::styled(current, Style::default().fg(t.accent)), status);
        f.render_widget(Line::styled(format!(" {}", b.message), normal), notice);
        let tips = match b.focus {
            RESULTS if wide => " Enter listen  a save  * favorite  / search  PgUp/PgDn pages",
            RESULTS if area.width >= 43 => " Enter play  a save  * fav  / find  PgUp/Dn",
            RESULTS => "Enter play  a save  * fav  /find",
            1 | 2 if wide => " Left/Right explore or type   Enter search",
            1 | 2 => "< > explore or type  Enter find",
            3 if wide => " Left/Right minimum kbps or FLAC   Enter search",
            3 => "< > kbps or FLAC  Enter find",
            _ if wide => " Enter search   Down results   Country code / genre tag",
            _ => "Enter search  Down results",
        };
        f.render_widget(Line::styled(tips, bright), keys);
        f.render_widget(
            Line::styled(
                if wide {
                    " Esc back  F2 recent  Tab focus  + saved  * favorite"
                } else {
                    "Esc back  F2 recent  Tab focus"
                },
                normal,
            ),
            help,
        );
    }
}
