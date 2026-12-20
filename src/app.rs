use crate::audio::analyzer::AudioAnalyzer;
use crate::audio::engine::{PlaybackState, PlayerEvent, PlayerHandle};
use crate::audio::eq::{EqConfig, EQ_BAND_COUNT};
use crate::stations::{
    derive_name_from_url, guess_format_from_url, normalized_country, AppSettings, Station,
    StationStore,
};
use crate::ui::font::FontStyle;
use crate::ui::theme::{Theme, ThemeKind};
use crate::ui::visualizer::{desired_bar_count, VisualizerMode};
use crate::ui::{
    render_app, ActiveModal, InputField, StationFormState, StationListRow, TextFieldState,
    UiGeometry, UiSnapshot,
};
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::backend::CrosstermBackend;
use ratatui::widgets::ListState;
use ratatui::Terminal;
use std::io;
use std::time::{Duration, Instant};

pub struct AppConfig {
    pub ascii_only: bool,
    pub eco_mode: bool,
    pub initial_url: Option<String>,
}

pub struct App {
    browser: browser::Browser,
    store: StationStore,
    player: PlayerHandle,
    analyzer: AudioAnalyzer,

    filtered_indices: Vec<usize>,
    list_rows: Vec<StationListRow>,
    list_state: ListState,
    selected_filtered_pos: usize,
    country_filter: Option<String>,
    playing_index: Option<usize>,
    state: PlaybackState,

    track_title: String,
    icy_genre: String,
    codec_info: String,
    sample_rate: u32,
    channels: u16,
    bitrate_kbps: Option<u32>,
    output_format_label: String,
    play_started_at: Option<Instant>,
    accumulated_secs: u64,
    last_error: Option<String>,

    search_active: bool,
    search_query: String,

    vis_mode: VisualizerMode,
    font_style: FontStyle,
    theme_kind: ThemeKind,
    eq_config: EqConfig,
    ascii_only: bool,

    modal: ActiveModal,
    toast: Option<(String, Instant)>,
    save_error: Option<(String, Instant)>,
    show_diagnostics: bool,

    tick: usize,
    last_geo: UiGeometry,
    last_click: Option<(usize, Instant)>,
    last_station_url: Option<String>,
    settings_dirty_at: Option<Instant>,
    settings_error: Option<String>,
    auto_named_urls: Vec<String>,
    should_quit: bool,
}

impl App {
    pub fn new(store: StationStore, cfg: AppConfig) -> Self {
        Self::with_player(store, cfg, PlayerHandle::new())
    }

    fn with_player(mut store: StationStore, cfg: AppConfig, player: PlayerHandle) -> Self {
        player.set_volume(store.settings.volume);
        player.set_muted(store.settings.muted);
        let analyzer = AudioAnalyzer::new(player.device_sample_rate());

        let mut save_error = None;
        let mut initial_play_idx: Option<usize> = None;
        if let Some(url) = cfg.initial_url {
            let trimmed = url.trim().to_string();
            if !trimmed.is_empty() {
                if let Some(existing) = store.stations.iter().position(|s| s.url == trimmed) {
                    initial_play_idx = Some(existing);
                } else {
                    let st = Station {
                        name: derive_name_from_url(&trimmed),
                        url: trimmed.clone(),
                        country: String::new(),
                        genre: "CLI Stream".to_string(),
                        format: guess_format_from_url(&trimmed),
                        favorite: false,
                    };
                    match store.add_station(st) {
                        Ok(idx) => initial_play_idx = Some(idx),
                        Err(e) => save_error = Some((e, Instant::now())),
                    }
                }
            }
        } else if let Some(last_url) = store.settings.last_station_url.as_deref() {
            initial_play_idx = store.stations.iter().position(|s| s.url == last_url);
        }

        let vis_mode = if cfg.eco_mode {
            VisualizerMode::EcoMinimal
        } else {
            store.settings.visualizer
        };

        let font_style = if cfg.ascii_only {
            FontStyle::ClassicAscii
        } else {
            store.settings.font
        };

        let theme_kind = store.settings.theme;
        let eq_config = store.settings.eq.sanitized();
        player.set_eq(eq_config);
        let last_station_url = store.settings.last_station_url.clone();
        let output_format_label = player.output_format_label();

        let mut app = Self {
            browser: Default::default(),
            store,
            player,
            analyzer,
            filtered_indices: Vec::new(),
            list_rows: Vec::new(),
            list_state: ListState::default(),
            selected_filtered_pos: 0,
            country_filter: None,
            playing_index: None,
            state: PlaybackState::Stopped,
            track_title: String::new(),
            icy_genre: String::new(),
            codec_info: String::new(),
            sample_rate: 44_100,
            channels: 2,
            bitrate_kbps: None,
            output_format_label,
            play_started_at: None,
            accumulated_secs: 0,
            last_error: None,
            search_active: false,
            search_query: String::new(),
            vis_mode,
            font_style,
            theme_kind,
            eq_config,
            ascii_only: cfg.ascii_only,
            modal: ActiveModal::None,
            toast: None,
            save_error,
            show_diagnostics: false,
            settings_error: None,
            tick: 0,
            last_geo: UiGeometry::default(),
            last_click: None,
            last_station_url,
            settings_dirty_at: None,
            auto_named_urls: Vec::new(),
            should_quit: false,
        };

        app.rebuild_filter();

        if let Some(idx) = initial_play_idx {
            app.select_actual_index(idx);
            app.play_station(idx);
        }

        app
    }

    pub fn run(&mut self, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
        let mut last_frame = Instant::now();
        let mut needs_redraw = true;

        while !self.should_quit {
            let now = Instant::now();
            let frame_timeout = self.update_frame(
                terminal,
                now.duration_since(last_frame).as_secs_f32(),
                needs_redraw,
            )?;
            last_frame = now;
            needs_redraw = false;
            if event::poll(frame_timeout)? {
                needs_redraw = true;
                self.handle_event(event::read()?);
                while !self.should_quit && event::poll(Duration::ZERO)? {
                    self.handle_event(event::read()?);
                }
            }
        }

        if self.settings_dirty_at.is_some() {
            self.persist_ui_settings();
        }
        self.player.shutdown();
        if let Some(error) = &self.settings_error {
            return Err(io::Error::other(error.clone()));
        }
        Ok(())
    }

    fn update_frame<B: ratatui::backend::Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        dt: f32,
        mut needs_redraw: bool,
    ) -> io::Result<Duration> {
        needs_redraw |= self.browser.poll();
        if self.drain_player_events() {
            needs_redraw = true;
            self.check_preview();
        }
        if self.expire_toast() {
            needs_redraw = true;
        }
        needs_redraw |= self.flush_due_settings(Instant::now());

        let active_audio = self.state == PlaybackState::Playing;
        let animating = active_audio
            || matches!(
                self.state,
                PlaybackState::Buffering | PlaybackState::Reconnecting
            )
            || !self.analyzer.is_idle();

        if animating || needs_redraw {
            let compute_fft = self.vis_mode.needs_fft();
            let n_bars = desired_bar_count(self.last_geo.visualizer_inner);
            self.analyzer.update(
                self.player.vis_ring(),
                active_audio,
                compute_fft,
                n_bars,
                dt,
            );

            terminal.draw(|frame| self.draw(frame))?;
            self.tick = self.tick.wrapping_add(1);
        }

        Ok(if active_audio {
            if self.vis_mode == VisualizerMode::EcoMinimal {
                Duration::from_millis(140)
            } else {
                Duration::from_millis(33)
            }
        } else if animating {
            Duration::from_millis(60)
        } else {
            Duration::from_millis(250)
        })
    }

    fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        let elapsed_secs = self.current_elapsed_secs();
        let theme = Theme::from_kind(self.theme_kind, self.ascii_only);
        if self.browser.open {
            self.draw_browser(frame, &theme);
            return;
        }
        let toast_str = self.toast.as_ref().map(|(s, _)| s.as_str());

        let selected_row_index = self.selected_row_index();
        let country_filter = self.country_filter.as_deref();

        let snap = UiSnapshot {
            stations: &self.store.stations,
            filtered_indices: &self.filtered_indices,
            list_rows: &self.list_rows,
            selected_row_index,
            country_filter,
            playing_index: self.playing_index,
            state: self.state,
            track_title: &self.track_title,
            icy_genre: &self.icy_genre,
            codec_info: &self.codec_info,
            sample_rate: self.sample_rate,
            channels: self.channels,
            bitrate_kbps: self.bitrate_kbps,
            output_format_label: &self.output_format_label,
            elapsed_secs,
            volume: self.player.volume(),
            muted: self.player.is_muted(),
            search_active: self.search_active,
            search_query: &self.search_query,
            vis_mode: self.vis_mode,
            font_style: self.font_style,
            eq_config: self.eq_config,
            theme,
            analyzer: &self.analyzer,
            tick: self.tick,
            modal: &self.modal,
            status_toast: toast_str,
            save_error: self
                .save_error
                .as_ref()
                .map(|(e, _)| e.as_str())
                .or(self.settings_error.as_deref()),
            diagnostics: self.show_diagnostics.then(|| self.player.diagnostics()),
            last_error: self.last_error.as_deref(),
        };
        self.last_geo = render_app(frame, &snap, &mut self.list_state);
    }

    fn drain_player_events(&mut self) -> bool {
        let mut changed = false;
        while let Some(ev) = self.player.try_recv_event() {
            changed = true;
            match ev {
                PlayerEvent::StateChanged(new_state) => {
                    if self.state == PlaybackState::Playing && new_state != PlaybackState::Playing {
                        if let Some(started) = self.play_started_at.take() {
                            self.accumulated_secs += started.elapsed().as_secs();
                        }
                    } else if new_state == PlaybackState::Playing && self.play_started_at.is_none()
                    {
                        self.play_started_at = Some(Instant::now());
                        self.last_error = None;
                    }
                    if new_state == PlaybackState::Paused {
                        self.last_error = None;
                    } else if self.state == PlaybackState::Paused
                        && new_state == PlaybackState::Buffering
                    {
                        self.track_title.clear();
                        self.last_error = None;
                    }
                    self.state = new_state;
                }
                PlayerEvent::Metadata { icy_genre, icy_br } => {
                    if let Some(g) = icy_genre {
                        self.icy_genre = g;
                    }
                    if let Some(br) = icy_br {
                        self.bitrate_kbps = Some(br);
                    }
                }
                PlayerEvent::TrackTitle(title) => {
                    self.track_title = title;
                    self.last_error = None;
                }
                PlayerEvent::AudioInfo {
                    codec,
                    sample_rate,
                    channels,
                } => {
                    self.codec_info = codec;
                    self.sample_rate = sample_rate;
                    self.channels = channels;
                }
                PlayerEvent::BitrateUpdate(kbps) => {
                    self.bitrate_kbps = Some(kbps);
                }
                PlayerEvent::StationNameDiscovered { url, name } => {
                    if self.auto_named_urls.iter().any(|u| u == &url) {
                        if let Some(idx) = self.store.stations.iter().position(|s| s.url == url) {
                            let mut updated = self.store.stations[idx].clone();
                            updated.name = name;
                            match self.store.update_station(idx, updated) {
                                Ok(()) => {
                                    self.auto_named_urls.retain(|u| u != &url);
                                    self.rebuild_filter();
                                }
                                Err(e) => self.save_error = Some((e, Instant::now())),
                            }
                        }
                    }
                }
                PlayerEvent::OutputDeviceChanged {
                    sample_rate,
                    format_label,
                    device_name,
                } => {
                    self.output_format_label = format_label;
                    self.analyzer.set_sample_rate(sample_rate);
                    self.set_toast(format!("Audio output: {device_name}"));
                }
                PlayerEvent::Error(err) => {
                    self.last_error = Some(err);
                }
            }
        }
        changed
    }

    fn current_elapsed_secs(&self) -> u64 {
        let running = self
            .play_started_at
            .map(|t| t.elapsed().as_secs())
            .unwrap_or(0);
        self.accumulated_secs + running
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn expire_toast(&mut self) -> bool {
        let mut expired = false;
        for slot in [&mut self.toast, &mut self.save_error] {
            if slot
                .as_ref()
                .is_some_and(|(_, ts)| ts.elapsed() > Duration::from_secs(4))
            {
                *slot = None;
                expired = true;
            }
        }
        expired
    }

    fn rebuild_filter(&mut self) {
        let q = self.search_query.trim().to_ascii_lowercase();
        let prev_actual = self
            .filtered_indices
            .get(self.selected_filtered_pos)
            .copied();

        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, s) in self.store.stations.iter().enumerate() {
            let country = normalized_country(s);
            if let Some(cf) = &self.country_filter {
                if !country.eq_ignore_ascii_case(cf) {
                    continue;
                }
            }
            if !q.is_empty()
                && !(s.name.to_ascii_lowercase().contains(&q)
                    || country.to_ascii_lowercase().contains(&q)
                    || s.genre.to_ascii_lowercase().contains(&q)
                    || s.format.to_ascii_lowercase().contains(&q)
                    || s.url.to_ascii_lowercase().contains(&q))
            {
                continue;
            }
            if let Some((_, list)) = groups
                .iter_mut()
                .find(|(c, _)| c.eq_ignore_ascii_case(country))
            {
                list.push(i);
            } else {
                groups.push((country.to_string(), vec![i]));
            }
        }

        self.filtered_indices.clear();
        self.list_rows.clear();
        for (country, indices) in groups {
            self.list_rows.push(StationListRow::Header {
                country,
                count: indices.len(),
            });
            for idx in indices {
                self.filtered_indices.push(idx);
                self.list_rows.push(StationListRow::Station(idx));
            }
        }

        if let Some(actual) = prev_actual {
            if let Some(pos) = self.filtered_indices.iter().position(|&i| i == actual) {
                self.selected_filtered_pos = pos;
                return;
            }
        }
        if self.filtered_indices.is_empty() {
            self.selected_filtered_pos = 0;
        } else {
            self.selected_filtered_pos = self
                .selected_filtered_pos
                .min(self.filtered_indices.len() - 1);
        }
    }

    fn selected_row_index(&self) -> Option<usize> {
        let actual = self.selected_actual_index()?;
        self.list_rows
            .iter()
            .position(|row| matches!(row, StationListRow::Station(idx) if *idx == actual))
    }

    fn cycle_country_filter(&mut self) {
        let mut countries: Vec<String> = Vec::new();
        for s in &self.store.stations {
            let c = normalized_country(s);
            if !countries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(c))
            {
                countries.push(c.to_string());
            }
        }
        if countries.is_empty() {
            self.country_filter = None;
            return;
        }

        self.country_filter = match &self.country_filter {
            None => Some(countries[0].clone()),
            Some(cur) => match countries.iter().position(|c| c.eq_ignore_ascii_case(cur)) {
                Some(idx) if idx + 1 < countries.len() => Some(countries[idx + 1].clone()),
                _ => None,
            },
        };
        self.rebuild_filter();
        let label = self.country_filter.as_deref().unwrap_or("ALL");
        self.set_toast(format!("Country: {label}"));
    }

    fn select_actual_index(&mut self, actual: usize) {
        if let Some(pos) = self.filtered_indices.iter().position(|&i| i == actual) {
            self.selected_filtered_pos = pos;
        }
    }

    fn selected_actual_index(&self) -> Option<usize> {
        self.filtered_indices
            .get(self.selected_filtered_pos)
            .copied()
    }

    fn play_station(&mut self, idx: usize) {
        if let Some(station) = self.store.stations.get(idx).cloned() {
            self.playing_index = Some(idx);
            self.last_station_url = Some(station.url.clone());
            self.persist_ui_settings();
            self.start_stream(station);
        }
    }

    fn start_stream(&mut self, station: Station) {
        self.track_title.clear();
        self.icy_genre.clear();
        self.codec_info.clear();
        self.bitrate_kbps = None;
        self.play_started_at = None;
        self.accumulated_secs = 0;
        self.last_error = None;
        self.state = PlaybackState::Buffering;
        self.player.play(station);
    }

    fn stop_playback(&mut self) {
        self.player.stop();
        self.state = PlaybackState::Stopped;
        self.play_started_at = None;
        self.accumulated_secs = 0;
        self.track_title.clear();
        self.last_error = None;
    }

    fn flush_due_settings(&mut self, now: Instant) -> bool {
        let delay = if self.settings_error.is_some() {
            Duration::from_secs(3)
        } else {
            Duration::from_millis(400)
        };
        if self
            .settings_dirty_at
            .is_some_and(|at| now.duration_since(at) >= delay)
        {
            self.persist_ui_settings();
            return true;
        }
        false
    }

    fn persist_ui_settings(&mut self) {
        self.settings_error = self
            .store
            .update_settings(AppSettings {
                theme: self.theme_kind,
                visualizer: self.vis_mode,
                font: self.font_style,
                volume: self.player.volume(),
                muted: self.player.is_muted(),
                last_station_url: self.last_station_url.clone(),
                eq: self.eq_config,
            })
            .err();
        self.settings_dirty_at = self.settings_error.as_ref().map(|_| Instant::now());
    }
}

mod browser;
mod input;

#[cfg(test)]
mod tests;
