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

    tick: usize,
    last_geo: UiGeometry,
    last_click: Option<(usize, Instant)>,
    last_station_url: Option<String>,
    settings_dirty_at: Option<Instant>,
    auto_named_urls: Vec<String>,
    should_quit: bool,
}

impl App {
    pub fn new(mut store: StationStore, cfg: AppConfig) -> Self {
        let player = PlayerHandle::new();
        player.set_volume(store.settings.volume);
        player.set_muted(store.settings.muted);
        let analyzer = AudioAnalyzer::new(player.device_sample_rate());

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
                    if let Ok(idx) = store.add_station(st) {
                        initial_play_idx = Some(idx);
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
            if self.drain_player_events() {
                needs_redraw = true;
            }
            if self.expire_toast() {
                needs_redraw = true;
            }
            if let Some(dirty_at) = self.settings_dirty_at {
                if dirty_at.elapsed() >= Duration::from_millis(400) {
                    self.persist_ui_settings();
                }
            }

            let now = Instant::now();
            let dt = now.duration_since(last_frame).as_secs_f32();
            last_frame = now;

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

                let elapsed_secs = self.current_elapsed_secs();
                let theme = Theme::from_kind(self.theme_kind, self.ascii_only);
                let toast_str = self.toast.as_ref().map(|(s, _)| s.as_str());

                let selected_row_index = self.selected_row_index();
                let country_filter = self.country_filter.as_deref();

                terminal.draw(|frame| {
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
                        last_error: self.last_error.as_deref(),
                    };
                    self.last_geo = render_app(frame, &snap, &mut self.list_state);
                })?;

                self.tick = self.tick.wrapping_add(1);
                needs_redraw = false;
            }

            let frame_timeout = if active_audio {
                if self.vis_mode == VisualizerMode::EcoMinimal {
                    Duration::from_millis(140)
                } else {
                    Duration::from_millis(33)
                }
            } else if animating {
                Duration::from_millis(60)
            } else {
                Duration::from_millis(250)
            };

            if event::poll(frame_timeout)? {
                needs_redraw = true;
                match event::read()? {
                    Event::Key(key) => {
                        // Filter out KeyEventKind::Release on Windows to avoid double triggers
                        if key.kind != KeyEventKind::Release {
                            self.handle_key(key);
                        }
                    }
                    Event::Paste(text) => {
                        self.handle_paste(&text);
                    }
                    Event::Mouse(mouse) => {
                        self.handle_mouse(mouse);
                    }
                    Event::Resize(_, _) => {}
                    _ => {}
                }

                // Drain queued input bursts quickly before redrawing
                while event::poll(Duration::ZERO)? {
                    match event::read()? {
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            self.handle_key(key);
                        }
                        Event::Paste(text) => {
                            self.handle_paste(&text);
                        }
                        Event::Mouse(mouse) => {
                            self.handle_mouse(mouse);
                        }
                        _ => break,
                    }
                }
            }
        }

        if self.settings_dirty_at.is_some() {
            self.persist_ui_settings();
        }
        self.player.shutdown();
        Ok(())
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
                            let _ = self.store.update_station(idx, updated);
                            self.auto_named_urls.retain(|u| u != &url);
                        }
                    }
                }
                PlayerEvent::OutputDeviceChanged {
                    sample_rate,
                    format_label,
                    ..
                } => {
                    self.output_format_label = format_label;
                    self.analyzer.set_sample_rate(sample_rate);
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
        if let Some((_, ts)) = &self.toast {
            if ts.elapsed() > Duration::from_secs(4) {
                self.toast = None;
                return true;
            }
        }
        false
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
    }

    fn stop_playback(&mut self) {
        self.player.stop();
        self.state = PlaybackState::Stopped;
        self.play_started_at = None;
        self.accumulated_secs = 0;
        self.track_title.clear();
        self.last_error = None;
    }

    fn handle_paste(&mut self, text: &str) {
        let cleaned = text.trim();
        if cleaned.is_empty() {
            return;
        }
        match &mut self.modal {
            ActiveModal::StationForm(form) => {
                form.error = None;
                match form.active_field {
                    InputField::Url => form.url.insert_str(cleaned),
                    InputField::Name => form.name.insert_str(cleaned),
                    InputField::Country => form.country.insert_str(cleaned),
                    InputField::Genre => form.genre.insert_str(cleaned),
                }
            }
            ActiveModal::None => {
                if self.search_active {
                    self.search_query.push_str(cleaned);
                    self.rebuild_filter();
                } else if looks_like_stream_url(cleaned) {
                    self.open_add_modal(Some(cleaned));
                } else {
                    self.set_toast("Paste a http(s):// stream URL or press [a] to add");
                }
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        // Global Ctrl+C quit
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        // Modal key handling
        if !matches!(self.modal, ActiveModal::None) {
            self.handle_modal_key(key);
            return;
        }

        // Search bar input mode
        if self.search_active {
            match key.code {
                KeyCode::Esc => {
                    self.search_active = false;
                    self.search_query.clear();
                    self.rebuild_filter();
                }
                KeyCode::Enter => {
                    self.search_active = false;
                    if let Some(idx) = self.selected_actual_index() {
                        self.play_station(idx);
                    }
                }
                KeyCode::Up => self.move_selection(-1),
                KeyCode::Down => self.move_selection(1),
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.rebuild_filter();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search_query.push(c);
                    self.rebuild_filter();
                }
                _ => {}
            }
            return;
        }

        // Ctrl+V on main screen checks OS clipboard
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
        {
            self.paste_from_clipboard_main();
            return;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.should_quit = true;
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-6),
            KeyCode::PageDown => self.move_selection(6),
            KeyCode::Home => {
                if !self.filtered_indices.is_empty() {
                    self.selected_filtered_pos = 0;
                }
            }
            KeyCode::End => {
                if !self.filtered_indices.is_empty() {
                    self.selected_filtered_pos = self.filtered_indices.len() - 1;
                }
            }
            KeyCode::Enter => {
                if let Some(idx) = self.selected_actual_index() {
                    self.play_station(idx);
                }
            }
            KeyCode::Char(' ') => {
                if self.playing_index.is_some()
                    && !matches!(self.state, PlaybackState::Stopped | PlaybackState::Error)
                {
                    self.player.toggle_pause();
                } else if let Some(idx) = self.selected_actual_index() {
                    self.play_station(idx);
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') => self.stop_playback(),
            KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Right => {
                self.player.adjust_volume(0.05);
                self.settings_dirty_at = Some(Instant::now());
            }
            KeyCode::Char('-') | KeyCode::Char('_') | KeyCode::Left => {
                self.player.adjust_volume(-0.05);
                self.settings_dirty_at = Some(Instant::now());
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                self.player.toggle_mute();
                self.persist_ui_settings();
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.open_add_modal(None);
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                self.paste_from_clipboard_main();
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                if let Some(idx) = self.selected_actual_index() {
                    let st = self.store.stations[idx].clone();
                    self.modal = ActiveModal::StationForm(StationFormState {
                        editing_index: Some(idx),
                        active_field: InputField::Url,
                        url: TextFieldState::new(&st.url),
                        name: TextFieldState::new(&st.name),
                        country: TextFieldState::new(&st.country),
                        genre: TextFieldState::new(&st.genre),
                        error: None,
                    });
                }
            }
            KeyCode::Char('d') | KeyCode::Char('D') | KeyCode::Delete => {
                if let Some(idx) = self.selected_actual_index() {
                    let name = self.store.stations[idx].name.clone();
                    self.modal = ActiveModal::ConfirmDelete { index: idx, name };
                }
            }
            KeyCode::Char('*') => {
                if let Some(idx) = self.selected_actual_index() {
                    if let Ok(fav) = self.store.toggle_favorite(idx) {
                        self.set_toast(if fav {
                            "Added to favorites"
                        } else {
                            "Removed from favorites"
                        });
                    }
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                self.cycle_country_filter();
            }
            KeyCode::Char('/') => {
                self.search_active = true;
            }
            KeyCode::Esc => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.rebuild_filter();
                }
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                self.vis_mode = self.vis_mode.next();
                self.persist_ui_settings();
                self.set_toast(format!("Visualizer: {}", self.vis_mode.label()));
            }
            KeyCode::Char('g') | KeyCode::Char('G') => {
                self.modal = ActiveModal::Equalizer { selected_band: 0 };
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                let enabled = self.eq_config.toggle_loudness();
                self.player.set_eq(self.eq_config);
                self.persist_ui_settings();
                if enabled {
                    let (bass, treble) = crate::audio::eq::loudness_gains_db(self.player.volume());
                    self.set_toast(format!(
                        "Loudness ON  Bass +{bass:.1} dB  Treble +{treble:.1} dB"
                    ));
                } else {
                    self.set_toast("Loudness OFF");
                }
            }
            KeyCode::Char('t') | KeyCode::Char('T') => {
                self.theme_kind = self.theme_kind.next();
                self.persist_ui_settings();
                self.set_toast(format!("Theme: {}", self.theme_kind.name()));
            }
            KeyCode::Char('f') | KeyCode::Char('F') => {
                self.font_style = self.font_style.next();
                self.persist_ui_settings();
                self.set_toast(format!("Font: {}", self.font_style.label()));
            }
            KeyCode::Char('?') | KeyCode::Char('h') | KeyCode::Char('H') => {
                self.modal = ActiveModal::Help;
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        match &mut self.modal {
            ActiveModal::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?') | KeyCode::Char('q')
                ) {
                    self.modal = ActiveModal::None;
                }
            }
            ActiveModal::ConfirmDelete { index, .. } => {
                let idx = *index;
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                        if let Ok(removed) = self.store.remove_station(idx) {
                            if self.playing_index == Some(idx) {
                                self.stop_playback();
                                self.playing_index = None;
                            } else if let Some(pi) = self.playing_index {
                                if pi > idx {
                                    self.playing_index = Some(pi - 1);
                                }
                            }
                            if self.last_station_url.as_deref() == Some(removed.url.as_str()) {
                                self.last_station_url = None;
                                self.persist_ui_settings();
                            }
                            self.rebuild_filter();
                            self.set_toast(format!("Deleted: {}", removed.name));
                        }
                        self.modal = ActiveModal::None;
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        self.modal = ActiveModal::None;
                    }
                    _ => {}
                }
            }
            ActiveModal::Equalizer { selected_band } => {
                let mut band = (*selected_band).min(EQ_BAND_COUNT - 1);
                let mut close_modal = false;
                let mut persist_now = false;
                match key.code {
                    KeyCode::Esc
                    | KeyCode::Enter
                    | KeyCode::Char('g')
                    | KeyCode::Char('G')
                    | KeyCode::Char('q') => {
                        close_modal = true;
                        persist_now = self.settings_dirty_at.is_some();
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        band = band.checked_sub(1).unwrap_or(EQ_BAND_COUNT - 1);
                    }
                    KeyCode::Right => {
                        band = (band + 1) % EQ_BAND_COUNT;
                    }
                    KeyCode::Char('l') | KeyCode::Char('L') => {
                        self.eq_config.toggle_loudness();
                        self.player.set_eq(self.eq_config);
                        persist_now = true;
                    }
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('+') | KeyCode::Char('=') => {
                        self.eq_config.adjust_band(band, 1.0);
                        self.player.set_eq(self.eq_config);
                        self.settings_dirty_at = Some(Instant::now());
                    }
                    KeyCode::Down
                    | KeyCode::Char('j')
                    | KeyCode::Char('-')
                    | KeyCode::Char('_') => {
                        self.eq_config.adjust_band(band, -1.0);
                        self.player.set_eq(self.eq_config);
                        self.settings_dirty_at = Some(Instant::now());
                    }
                    KeyCode::PageUp => {
                        self.eq_config.adjust_band(band, 3.0);
                        self.player.set_eq(self.eq_config);
                        self.settings_dirty_at = Some(Instant::now());
                    }
                    KeyCode::PageDown => {
                        self.eq_config.adjust_band(band, -3.0);
                        self.player.set_eq(self.eq_config);
                        self.settings_dirty_at = Some(Instant::now());
                    }
                    KeyCode::Char('p') | KeyCode::Tab => {
                        self.eq_config.preset = self.eq_config.preset.next();
                        self.player.set_eq(self.eq_config);
                        persist_now = true;
                    }
                    KeyCode::Char('P') | KeyCode::BackTab => {
                        self.eq_config.preset = self.eq_config.preset.prev();
                        self.player.set_eq(self.eq_config);
                        persist_now = true;
                    }
                    KeyCode::Char('0') | KeyCode::Backspace | KeyCode::Delete => {
                        self.eq_config.zero_band(band);
                        self.player.set_eq(self.eq_config);
                        persist_now = true;
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.eq_config.reset_flat();
                        self.player.set_eq(self.eq_config);
                        persist_now = true;
                    }
                    _ => {}
                }
                *selected_band = band;
                if close_modal {
                    self.modal = ActiveModal::None;
                }
                if persist_now {
                    self.persist_ui_settings();
                }
            }
            ActiveModal::StationForm(form) => {
                // Ctrl+P / Ctrl+V paste from OS clipboard into active field
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(
                        key.code,
                        KeyCode::Char('p')
                            | KeyCode::Char('P')
                            | KeyCode::Char('v')
                            | KeyCode::Char('V')
                    )
                {
                    if let Some(clip) = read_clipboard_text() {
                        form.error = None;
                        match form.active_field {
                            InputField::Url => form.url.insert_str(&clip),
                            InputField::Name => form.name.insert_str(&clip),
                            InputField::Country => form.country.insert_str(&clip),
                            InputField::Genre => form.genre.insert_str(&clip),
                        }
                    } else {
                        form.error = Some("Clipboard is empty or unavailable".to_string());
                    }
                    return;
                }

                // Ctrl+U clears active field
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U'))
                {
                    match form.active_field {
                        InputField::Url => form.url.clear(),
                        InputField::Name => form.name.clear(),
                        InputField::Country => form.country.clear(),
                        InputField::Genre => form.genre.clear(),
                    }
                    return;
                }

                match key.code {
                    KeyCode::Esc => {
                        self.modal = ActiveModal::None;
                    }
                    KeyCode::Tab | KeyCode::Down => {
                        form.active_field = form.active_field.next();
                    }
                    KeyCode::BackTab | KeyCode::Up => {
                        form.active_field = form.active_field.prev();
                    }
                    KeyCode::Enter => {
                        let url_trimmed = form.url.text.trim().to_string();
                        if !looks_like_stream_url(&url_trimmed) {
                            form.error =
                                Some("URL must start with http:// or https://".to_string());
                            return;
                        }
                        let raw_name = form.name.text.trim().to_string();
                        let name_was_blank = raw_name.is_empty();
                        let name = if name_was_blank {
                            derive_name_from_url(&url_trimmed)
                        } else {
                            raw_name
                        };
                        let country = form.country.text.trim().to_string();
                        let genre = form.genre.text.trim().to_string();
                        let edit_idx = form.editing_index;

                        let existing_fav = edit_idx
                            .and_then(|i| self.store.stations.get(i))
                            .map(|s| s.favorite)
                            .unwrap_or(false);
                        let existing_fmt = edit_idx
                            .and_then(|i| self.store.stations.get(i))
                            .filter(|s| s.url == url_trimmed && !s.format.is_empty())
                            .map(|s| s.format.clone())
                            .unwrap_or_else(|| guess_format_from_url(&url_trimmed));

                        let station = Station {
                            name,
                            url: url_trimmed.clone(),
                            country,
                            genre,
                            format: existing_fmt,
                            favorite: existing_fav,
                        };

                        let saved_idx = match edit_idx {
                            Some(idx) => {
                                if let Err(e) = self.store.update_station(idx, station) {
                                    form.error = Some(e);
                                    return;
                                }
                                Some(idx)
                            }
                            None => match self.store.add_station(station) {
                                Ok(idx) => {
                                    if name_was_blank {
                                        self.auto_named_urls.push(url_trimmed);
                                    }
                                    Some(idx)
                                }
                                Err(e) => {
                                    form.error = Some(e);
                                    return;
                                }
                            },
                        };

                        self.modal = ActiveModal::None;
                        self.search_query.clear();
                        self.search_active = false;
                        if let (Some(idx), Some(cf)) = (saved_idx, self.country_filter.as_deref()) {
                            if !normalized_country(&self.store.stations[idx])
                                .eq_ignore_ascii_case(cf)
                            {
                                self.country_filter = None;
                            }
                        }
                        self.rebuild_filter();

                        if let Some(idx) = saved_idx {
                            self.select_actual_index(idx);
                            self.play_station(idx);
                            self.set_toast("Saved to JSON & playing");
                        }
                    }
                    KeyCode::Left => active_field_mut(form).move_left(),
                    KeyCode::Right => active_field_mut(form).move_right(),
                    KeyCode::Home => active_field_mut(form).home(),
                    KeyCode::End => active_field_mut(form).end(),
                    KeyCode::Backspace => {
                        form.error = None;
                        active_field_mut(form).backspace();
                    }
                    KeyCode::Delete => {
                        form.error = None;
                        active_field_mut(form).delete();
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        form.error = None;
                        active_field_mut(form).insert_char(c);
                    }
                    _ => {}
                }
            }
            ActiveModal::None => {}
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        if !matches!(self.modal, ActiveModal::None) {
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => self.move_selection(-1),
            MouseEventKind::ScrollDown => self.move_selection(1),
            MouseEventKind::Down(MouseButton::Left) => {
                let r = self.last_geo.station_list_inner;
                if mouse.column >= r.x
                    && mouse.column < r.x + r.width
                    && mouse.row >= r.y
                    && mouse.row < r.y + r.height
                {
                    let rel_y = (mouse.row - r.y) as usize;
                    let offset = self.list_state.offset();
                    let mut acc_rows = 0usize;
                    let mut clicked_pos: Option<usize> = None;
                    for row in self.list_rows.iter().skip(offset) {
                        let item_h = match row {
                            StationListRow::Header { .. } => 1,
                            StationListRow::Station(idx) => {
                                if self.store.stations[*idx].genre.is_empty() {
                                    1
                                } else {
                                    2
                                }
                            }
                        };
                        if rel_y >= acc_rows && rel_y < acc_rows + item_h {
                            if let StationListRow::Station(idx) = row {
                                clicked_pos = self.filtered_indices.iter().position(|&i| i == *idx);
                            }
                            break;
                        }
                        acc_rows += item_h;
                    }

                    if let Some(pos) = clicked_pos {
                        self.selected_filtered_pos = pos;
                        let now = Instant::now();
                        let is_double = self
                            .last_click
                            .map(|(p, t)| {
                                p == pos && now.duration_since(t) < Duration::from_millis(450)
                            })
                            .unwrap_or(false);
                        self.last_click = Some((pos, now));
                        if is_double {
                            if let Some(idx) = self.selected_actual_index() {
                                self.play_station(idx);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.filtered_indices.is_empty() {
            self.selected_filtered_pos = 0;
            return;
        }
        let len = self.filtered_indices.len() as isize;
        let next = (self.selected_filtered_pos as isize + delta).clamp(0, len - 1);
        self.selected_filtered_pos = next as usize;
    }

    fn persist_ui_settings(&mut self) {
        self.settings_dirty_at = None;
        let _ = self.store.update_settings(AppSettings {
            theme: self.theme_kind,
            visualizer: self.vis_mode,
            font: self.font_style,
            volume: self.player.volume(),
            muted: self.player.is_muted(),
            last_station_url: self.last_station_url.clone(),
            eq: self.eq_config,
        });
    }

    fn open_add_modal(&mut self, prefill_url: Option<&str>) {
        self.modal = ActiveModal::StationForm(StationFormState {
            editing_index: None,
            active_field: InputField::Url,
            url: TextFieldState::new(prefill_url.unwrap_or("")),
            name: TextFieldState::new(""),
            country: TextFieldState::new(self.country_filter.as_deref().unwrap_or("")),
            genre: TextFieldState::new(""),
            error: None,
        });
    }

    fn paste_from_clipboard_main(&mut self) {
        match read_clipboard_text() {
            Some(text) => {
                let trimmed = text.trim();
                if looks_like_stream_url(trimmed) {
                    self.open_add_modal(Some(trimmed));
                } else {
                    self.open_add_modal(None);
                    self.set_toast("Clipboard didn't look like http(s):// URL");
                }
            }
            None => {
                self.open_add_modal(None);
                self.set_toast("Clipboard unavailable; paste directly with Ctrl+V");
            }
        }
    }
}

fn active_field_mut(form: &mut StationFormState) -> &mut TextFieldState {
    match form.active_field {
        InputField::Url => &mut form.url,
        InputField::Name => &mut form.name,
        InputField::Country => &mut form.country,
        InputField::Genre => &mut form.genre,
    }
}

fn looks_like_stream_url(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && lower.len() > 10
}

fn read_clipboard_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let text = cb.get_text().ok()?;
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_key_reaches_audio_sink_and_persists() {
        let path = std::env::temp_dir().join(format!(
            "ascii-radio-loudness-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = StationStore {
            path: path.clone(),
            stations: vec![],
            settings: AppSettings::default(),
        };
        let mut app = App::new(
            store,
            AppConfig {
                ascii_only: true,
                eco_mode: true,
                initial_url: None,
            },
        );
        for (c, on) in [('l', true), ('L', false)] {
            if !on {
                app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
            }
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            let started = Instant::now();
            while app.player.sink_loudness() != on && started.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.player.sink_loudness(), on);
            assert_eq!(
                StationStore::load_or_create(path.clone())
                    .unwrap()
                    .settings
                    .eq
                    .loudness,
                on
            );
        }
        std::fs::remove_file(path).unwrap();
    }
}
