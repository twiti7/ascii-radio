use super::*;

impl App {
    pub(super) fn handle_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Paste(text) if self.browser.open => self.browser.paste(&text),
            Event::Mouse(_) if self.browser.open => {}
            Event::Paste(text) => self.handle_paste(&text),
            Event::Mouse(mouse) => self.handle_mouse(mouse),
            _ => {}
        }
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

    pub(super) fn handle_key(&mut self, key: KeyEvent) {
        // Global Ctrl+C quit
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }

        if self.browser.open {
            self.browser_key(key.code);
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
            KeyCode::Char('b' | 'B') => self.browser.enter(),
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
                    match self.store.toggle_favorite(idx) {
                        Err(e) => self.save_error = Some((e, Instant::now())),
                        Ok(fav) => self.set_toast(if fav {
                            "Added to favorites"
                        } else {
                            "Removed from favorites"
                        }),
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
            KeyCode::Char('i') | KeyCode::Char('I') => {
                self.show_diagnostics = !self.show_diagnostics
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
                        match self.store.remove_station(idx) {
                            Err(e) => self.save_error = Some((e, Instant::now())),
                            Ok(removed) => {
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
                                }
                                self.rebuild_filter();
                                self.set_toast(format!("Deleted: {}", removed.name));
                            }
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
