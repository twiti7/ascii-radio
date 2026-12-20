use super::*;
use crate::app::tests::{fixture, screen};
use KeyCode::*;

fn setup(name: &str) -> App {
    let mut a = fixture(name, PlayerHandle::headless());
    a.browser.open = true;
    a.browser.focus = RESULTS;
    a.browser.rows=catalog::decode(br#"[{"name":" Jazz ","url":"http://127.0.0.1:1/a","url_resolved":"http://127.0.0.1:1/b","codec":"FLAC"},{"name":"Rock","url":"http://127.0.0.1:1/c"},{"url":"file:///bad"}]"#.as_slice()).unwrap();
    assert_eq!(a.browser.rows.len(), 2);
    a
}
#[test]
fn recent_ignores_late_results() {
    let mut a = setup("catalog-late");
    let (tx, rx) = mpsc::channel();
    a.browser.pending = Some(rx);
    a.browser_key(Char('/'));
    a.browser.paste("Łódź");
    a.browser_key(Enter);
    assert_eq!(a.browser.queued.as_ref().unwrap().fields[0], "Łódź");
    a.browser_key(F(2));
    tx.send(Err("late timeout".into())).unwrap();
    assert!(!a.browser.poll());
    assert!(a.browser.recent && a.browser.queued.is_none());
    assert_eq!(a.browser.message, "No previews yet");
    std::fs::remove_file(a.store.path).unwrap();
}

#[test]
fn preview_history_save_and_return() {
    let mut a = setup("catalog-save");
    assert!(screen(&mut a, 80, 20).contains("FLAC"));
    assert!(screen(&mut a, 36, 10).contains("Jazz"));
    a.browser_key(Enter);
    assert_eq!(a.last_station_url, None);
    a.browser_key(Char('a'));
    a.browser_key(Char('*'));
    assert!(a.store.stations[3].favorite);
    assert!(a.browser.preview.is_none());
    a.browser_key(Down);
    a.browser_key(Enter);
    a.browser_key(F(2));
    assert_eq!(a.browser.rows[0].station.name, "Rock");
    a.browser_key(Esc);
    assert_eq!(a.playing_index, Some(3));
    let saved = StationStore::load_or_create(a.store.path.clone()).unwrap();
    assert_eq!(saved.stations.len(), 4);
    assert_eq!(
        saved.settings.last_station_url.as_deref(),
        Some("http://127.0.0.1:1/b")
    );
    std::fs::remove_file(saved.path).unwrap();
}
#[test]
fn preview_failure_and_duplicate() {
    let mut a = setup("catalog-error");
    a.browser_key(Enter);
    a.last_error = Some("offline".into());
    a.check_preview();
    assert_eq!(a.state, PlaybackState::Stopped);
    let path = a.store.path.clone();
    a.store.path = path.join("blocked");
    a.browser_key(Char('a'));
    assert!(a.browser.message.contains("failed"));
    assert_eq!(a.store.stations.len(), 3);
    a.store.path = path.clone();
    a.browser.rows[0].original = a.store.stations[0].url.clone();
    a.browser_key(Char('*'));
    assert!(a.store.stations[0].favorite);
    assert_eq!(a.store.stations.len(), 3);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn paused_return_and_filters() {
    let mut a = setup("catalog-pause");
    a.store.stations[0].url = "http://127.0.0.1:1/local".into();
    a.playing_index = Some(0);
    a.state = PlaybackState::Paused;
    for key in [
        Char('/'),
        Tab,
        Right,
        Tab,
        Right,
        Tab,
        Left,
        Tab,
        Enter,
        Down,
        Enter,
        Esc,
    ] {
        a.browser_key(key);
    }
    assert_eq!(a.state, PlaybackState::Paused);
    assert_eq!(a.browser.query.fields[1], "PL");
    assert_eq!(a.browser.query.fields[2], "jazz");
    assert_eq!(QUALITY[a.browser.query.quality], "FLAC");
    std::fs::remove_file(a.store.path).unwrap();
}
#[test]
#[ignore = "uses the public catalog"]
fn live_catalog() {
    let mut q = Query::default();
    q.fields[1] = "PL".into();
    let rows = catalog::fetch(q).unwrap();
    assert!(!rows.is_empty() && rows.iter().all(|e| e.code == "PL"));
}

#[test]
#[ignore = "uses Radio Browser and a public Polish Radio stream"]
fn live_catalog_playback() {
    fn wait_audio(app: &mut App) {
        let start = Instant::now();
        loop {
            app.drain_player_events();
            let mut samples = [0.0; 2048];
            app.player
                .vis_ring()
                .lock()
                .unwrap()
                .copy_latest(&mut samples);
            if app.state == PlaybackState::Playing && samples.iter().any(|x| x.abs() > 0.0001) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "No decoded audio: {:?} {:?} {:?}",
                app.last_error,
                app.state,
                app.player.diagnostics()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let mut q = Query::default();
    q.fields[0] = "Polskie Radio".into();
    let rows = catalog::fetch(q).unwrap();
    let entry = rows
        .into_iter()
        .find(|e| {
            let host = e.station.url.split('/').nth(2).unwrap_or_default();
            host.ends_with(".polskieradio.pl")
        })
        .expect("Polish Radio stream");
    let mut a = setup("catalog-live");
    a.browser.rows = vec![entry];
    a.browser_key(Enter);
    wait_audio(&mut a);
    a.browser_key(Char('a'));
    a.browser_key(Esc);
    a.player.shutdown();
    let path = a.store.path.clone();
    let mut restored = App::with_player(
        StationStore::load_or_create(path.clone()).unwrap(),
        AppConfig {
            ascii_only: true,
            eco_mode: true,
            initial_url: None,
        },
        PlayerHandle::headless(),
    );
    assert_eq!(restored.playing_index, Some(3));
    wait_audio(&mut restored);
    restored.player.shutdown();
    std::fs::remove_file(path).unwrap();
}
