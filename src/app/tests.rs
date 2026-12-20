use super::*;

#[test]
fn keyboard_footer_keeps_complete_shortcuts_on_resize() {
    let mut app = fixture("footer", PlayerHandle::headless());
    for (w, h) in [(48, 14), (80, 24), (100, 30), (120, 35), (200, 30)] {
        let text = screen(&mut app, w, h);
        assert!(text.contains("[?]Help") && text.contains("[q]Quit"));
        assert!(text.contains("[b]Browser"));
        if w >= 80 {
            for entry in [
                "[c]Country",
                "[p]Paste",
                "[v]VU",
                "[i]Stats",
                "[l]Loud",
                "[f]Font",
            ] {
                assert!(text.contains(entry), "{w} missing {entry}");
            }
        }
    }
    app.search_active = true;
    assert!(screen(&mut app, 48, 14).contains("[Esc]Cancel"));
    std::fs::remove_file(app.store.path).unwrap();
}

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
    let mut app = App::with_player(
        store,
        AppConfig {
            ascii_only: true,
            eco_mode: true,
            initial_url: None,
        },
        PlayerHandle::headless(),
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

pub(super) fn fixture(test: &str, player: PlayerHandle) -> App {
    let path = std::env::temp_dir().join(format!("ascii-radio-{test}-{}.json", std::process::id()));
    let mut store = StationStore {
        path,
        stations: crate::stations::default_stations(),
        settings: AppSettings::default(),
    };
    store.stations.truncate(3);
    store.stations[2].country = "Other".into();
    store.settings.muted = true;
    store.save().unwrap();
    App::with_player(
        store,
        AppConfig {
            ascii_only: true,
            eco_mode: false,
            initial_url: None,
        },
        player,
    )
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

pub(super) fn screen(app: &mut App, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

#[test]
fn failed_delete_keeps_indices_and_preferences_retry_after_delay() {
    let mut app = fixture("failed-delete", PlayerHandle::headless());
    let path = app.store.path.clone();
    app.store.path = path.join("blocked");
    key(&mut app, KeyCode::End);
    app.playing_index = Some(2);
    key(&mut app, KeyCode::Delete);
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.selected_actual_index(), Some(2));
    assert_eq!(app.playing_index, Some(2));
    assert_eq!(app.filtered_indices, [0, 1, 2]);
    assert!(screen(&mut app, 100, 30).contains("Save failed"));
    key(&mut app, KeyCode::Char('m'));
    assert!(app.store.settings.muted && !app.player.is_muted());
    let dirty = app.settings_dirty_at.unwrap();
    app.store.path = path.clone();
    assert!(!app.flush_due_settings(dirty + Duration::from_secs(2)));
    assert!(app.flush_due_settings(dirty + Duration::from_secs(3)));
    assert!(app.settings_dirty_at.is_none() && app.settings_error.is_none());
    assert!(
        !StationStore::load_or_create(path.clone())
            .unwrap()
            .settings
            .muted
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn keyboard_mouse_filter_form_and_small_terminal() {
    let mut app = fixture("input", PlayerHandle::headless());
    let path = app.store.path.clone();
    app.handle_event(Event::Key(KeyEvent::new_with_kind(
        KeyCode::Down,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    )));
    assert_eq!(app.selected_actual_index(), Some(0));
    key(&mut app, KeyCode::Char('i'));
    let footer = screen(&mut app, 100, 30);
    assert!(footer.contains("Underruns 0"));
    assert!(footer.contains("HLS retries 0 skipped 0"));
    let rect = app.last_geo.station_list_inner;
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y + 3,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_event(Event::Mouse(mouse));
    assert_eq!(app.selected_actual_index(), Some(1));
    app.handle_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        ..mouse
    }));
    assert_eq!(app.selected_actual_index(), Some(0));
    key(&mut app, KeyCode::Char('/'));
    app.handle_event(Event::Paste("nowy".into()));
    assert_eq!(app.filtered_indices, [2]);
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char('c'));
    assert_eq!(app.filtered_indices, [0, 1]);
    key(&mut app, KeyCode::Char('a'));
    key(&mut app, KeyCode::Enter);
    assert!(matches!(&app.modal,ActiveModal::StationForm(f) if f.error.is_some()));
    app.handle_event(Event::Paste("http://127.0.0.1:1/test".into()));
    key(&mut app, KeyCode::Tab);
    app.handle_event(Event::Paste("Łódź".into()));
    key(&mut app, KeyCode::Backspace);
    for (w, h) in [(1, 1), (8, 3), (30, 8), (75, 17), (76, 17)] {
        screen(&mut app, w, h);
    }
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.store.stations.last().unwrap().name, "Łód");
    assert_eq!(app.selected_actual_index(), Some(3));
    key(&mut app, KeyCode::Char('*'));
    assert!(app.store.stations[3].favorite);
    for c in ['e', 'g', '?', 'd'] {
        key(&mut app, KeyCode::Char(c));
        screen(&mut app, 12, 4);
        key(&mut app, KeyCode::Esc);
    }
    key(&mut app, KeyCode::Delete);
    key(&mut app, KeyCode::Char('y'));
    assert_eq!(app.store.stations.len(), 3);
    assert!(app.playing_index.is_none());
    std::fs::remove_file(path).unwrap();
}

/// Run one mode per release test process so CPU and working set can be sampled externally.
#[test]
#[ignore = "manual 12 second resource measurement, see docs/performance.md"]
fn measure_playback_resources() {
    use std::io::{BufRead, Write};
    let mode = std::env::var("ASCII_RADIO_MEASURE").unwrap();
    assert!(matches!(mode.as_str(), "idle" | "eco" | "spectrum"));
    let mut app = fixture(&mode, PlayerHandle::new());
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 36)).unwrap();
    if mode != "idle" {
        if mode == "eco" {
            app.vis_mode = VisualizerMode::EcoMinimal;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        app.store.stations[0].url = format!("http://{}/radio.wav", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            for line in std::io::BufReader::new(&socket).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            // Stereo 48 kHz, 16-bit silence in 20 ms blocks.
            socket.write_all(b"RIFF\x24\x00\x00\x01WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\0\0\0\x01").unwrap();
            let start = Instant::now();
            for n in 1..=700 {
                if socket.write_all(&[0; 3840]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(n * 20).saturating_sub(start.elapsed()));
            }
        });
        app.play_station(0);
    }
    let started = Instant::now();
    let mut last = started;
    while started.elapsed() < Duration::from_secs(12) {
        let now = Instant::now();
        let wait = app
            .update_frame(
                &mut terminal,
                now.duration_since(last).as_secs_f32(),
                app.tick == 0,
            )
            .unwrap();
        last = now;
        if started.elapsed() > Duration::from_secs(2) {
            assert_eq!(
                app.state,
                if mode == "idle" {
                    PlaybackState::Stopped
                } else {
                    PlaybackState::Playing
                }
            );
        }
        std::thread::sleep(wait);
    }
    eprintln!(
        "{mode}: {} frames, {}, {:?}",
        app.tick,
        app.output_format_label,
        app.player.diagnostics()
    );
    std::fs::remove_file(app.store.path).unwrap();
}
