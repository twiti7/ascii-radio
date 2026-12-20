use super::*;
use std::sync::mpsc::{self, Receiver};
mod catalog;
#[cfg(test)]
mod tests;
mod view;

const QUALITY: [&str; 5] = ["Any", "128", "192", "320", "FLAC"];
const RESULTS: usize = 4;
const COUNTRIES: &[&str] = &[
    "", "PL", "DE", "GB", "US", "FR", "IT", "ES", "NL", "CH", "CZ", "UA", "JP", "CA", "AU", "BR",
];
const GENRES: &[&str] = &[
    "",
    "jazz",
    "rock",
    "pop",
    "classical",
    "electronic",
    "ambient",
    "chillout",
    "metal",
    "blues",
    "news",
    "talk",
];
#[derive(Clone, Default, PartialEq)]
struct Query {
    fields: [String; 3],
    quality: usize,
    page: usize,
}

#[derive(Clone)]
struct Entry {
    station: Station,
    original: String,
    code: String,
    rate: u32,
}
impl Entry {
    fn saved(&self, store: &StationStore) -> Option<usize> {
        store
            .stations
            .iter()
            .position(|s| s.url == self.station.url || s.url == self.original)
    }
}
struct Preview {
    row: Entry,
    state: PlaybackState,
}
type Reply = Result<Vec<Entry>, String>;
#[derive(Default)]
pub(super) struct Browser {
    pub(super) open: bool,
    query: Query,
    submitted: Query,
    focus: usize,
    selected: usize,
    rows: Vec<Entry>,
    history: Vec<Entry>,
    recent: bool,
    preview: Option<Preview>,
    message: String,
    pending: Option<Receiver<Reply>>,
    queued: Option<Query>,
}
impl Browser {
    pub(super) fn enter(&mut self) {
        self.open = true;
        self.focus = 0;
        self.search(0);
    }
    fn search(&mut self, page: usize) {
        self.query.page = page;
        self.submitted = self.query.clone();
        self.selected = 0;
        self.recent = false;
        self.rows.clear();
        self.message = "Searching...".into();
        if self.pending.is_some() {
            self.queued = Some(self.query.clone())
        } else {
            self.launch(self.query.clone())
        }
    }
    fn launch(&mut self, q: Query) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(catalog::fetch(q));
        });
    }
    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        let reply = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err("Search interrupted".into()),
        };
        self.pending = None;
        if let Some(q) = self.queued.take() {
            self.launch(q);
            return true;
        }
        if !self.open || self.recent {
            return false;
        }
        match reply {
            Ok(rows) => {
                self.rows = rows;
                self.message = if self.rows.is_empty() {
                    "No matches. / to edit search".into()
                } else {
                    String::new()
                };
            }
            Err(e) => self.message = e,
        }
        true
    }
    pub(super) fn paste(&mut self, text: &str) {
        if let Some(field) = self.query.fields.get_mut(self.focus) {
            field.extend(
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(100usize.saturating_sub(field.chars().count())),
            );
        }
    }
    fn history(&mut self) {
        self.queued = None;
        self.focus = RESULTS;
        self.recent = true;
        self.selected = 0;
        self.rows = self.history.clone();
        self.message = if self.rows.is_empty() {
            "No previews yet".into()
        } else {
            String::new()
        };
    }
}
impl App {
    pub(super) fn browser_key(&mut self, key: KeyCode) {
        let b = &mut self.browser;
        match key {
            KeyCode::Esc => {
                b.open = false;
                b.queued = None;
                self.restore_preview();
            }
            KeyCode::Tab => b.focus = (b.focus + 1) % 5,
            KeyCode::BackTab => b.focus = (b.focus + 4) % 5,
            KeyCode::F(2) => {
                if b.recent {
                    b.search(0)
                } else {
                    b.history()
                }
            }
            KeyCode::Enter if b.focus != RESULTS => {
                b.focus = RESULTS;
                b.search(0);
            }
            KeyCode::Backspace if b.focus < 3 => {
                b.query.fields[b.focus].pop();
            }
            KeyCode::Char(c) if b.focus < 3 => b.paste(&c.to_string()),
            KeyCode::Left | KeyCode::Right if matches!(b.focus, 1 | 2) => {
                let choices = if b.focus == 1 { COUNTRIES } else { GENRES };
                let field = &mut b.query.fields[b.focus];
                let index = choices
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(field))
                    .unwrap_or(0);
                let step = if key == KeyCode::Left {
                    choices.len() - 1
                } else {
                    1
                };
                *field = choices[(index + step) % choices.len()].to_owned();
            }
            KeyCode::Right if b.focus == 3 => {
                b.query.quality = (b.query.quality + 1) % QUALITY.len()
            }
            KeyCode::Left if b.focus == 3 => {
                b.query.quality = (b.query.quality + QUALITY.len() - 1) % QUALITY.len()
            }
            KeyCode::Char('/') => b.focus = 0,
            KeyCode::Down | KeyCode::Up if b.focus != RESULTS => {
                if b.query != b.submitted {
                    b.search(0);
                }
                b.focus = RESULTS;
            }
            KeyCode::Down => b.selected = (b.selected + 1).min(b.rows.len().saturating_sub(1)),
            KeyCode::Up => b.selected = b.selected.saturating_sub(1),
            KeyCode::PageDown | KeyCode::PageUp if !b.recent && b.query != b.submitted => {
                b.search(0)
            }
            KeyCode::PageDown if !b.recent && b.rows.len() == 25 => b.search(b.query.page + 1),
            KeyCode::PageUp if !b.recent && b.query.page > 0 => b.search(b.query.page - 1),
            KeyCode::Enter | KeyCode::Char('a' | '*') => {
                let Some(entry) = b.rows.get(b.selected).cloned() else {
                    return;
                };
                if key == KeyCode::Enter {
                    let state = b.preview.as_ref().map_or(self.state, |p| p.state);
                    b.history.retain(|e| e.station.url != entry.station.url);
                    b.history.insert(0, entry.clone());
                    b.history.truncate(50);
                    b.preview = Some(Preview {
                        row: entry.clone(),
                        state,
                    });
                    b.message.clear();
                    self.start_stream(entry.station);
                } else {
                    self.save_entry(entry, key == KeyCode::Char('*'))
                }
            }
            _ => {}
        }
    }
    fn save_entry(&mut self, entry: Entry, favorite: bool) {
        let existing = entry.saved(&self.store);
        let result = if let Some(i) = existing {
            if favorite && !self.store.stations[i].favorite {
                self.store.toggle_favorite(i).map(|_| i)
            } else {
                Ok(i)
            }
        } else {
            let mut station = entry.station.clone();
            station.favorite = favorite;
            self.store.add_station(station)
        };
        match result {
            Err(e) => self.browser.message = format!("Save failed: {e}"),
            Ok(i) => {
                self.rebuild_filter();
                if self
                    .browser
                    .preview
                    .as_ref()
                    .is_some_and(|p| p.row.station.url == entry.station.url)
                {
                    self.browser.preview = None;
                    self.playing_index = Some(i);
                    self.last_station_url = Some(self.store.stations[i].url.clone());
                    self.persist_ui_settings();
                    self.select_actual_index(i);
                }
                self.browser.message = format!("Saved: {}", self.store.stations[i].name);
            }
        }
    }
    fn restore_preview(&mut self) {
        let Some(p) = self.browser.preview.take() else {
            return;
        };
        if let Some(i) = self
            .playing_index
            .filter(|_| !matches!(p.state, PlaybackState::Stopped | PlaybackState::Error))
        {
            self.play_station(i);
            if p.state == PlaybackState::Paused {
                self.player.toggle_pause();
                self.state = PlaybackState::Paused;
            }
        } else {
            self.stop_playback();
        }
    }
    pub(super) fn check_preview(&mut self) {
        if self.browser.preview.is_some() && self.last_error.is_some() {
            self.browser.message = format!("Preview failed: {}", self.last_error.take().unwrap());
            self.restore_preview();
        }
    }
}
