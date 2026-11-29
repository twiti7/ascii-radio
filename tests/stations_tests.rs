use ascii_radio::stations::{
    derive_name_from_url, guess_format_from_url, normalized_country, AppSettings, Station,
    StationStore,
};
use ascii_radio::ui::font::FontStyle;
use ascii_radio::ui::theme::ThemeKind;
use ascii_radio::ui::visualizer::VisualizerMode;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_temp_file(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("ascii_radio_test_{}_{}.json", name, nanos))
}

#[test]
fn test_load_object_and_array_roundtrip() {
    let path = unique_temp_file("roundtrip");
    let mut store = StationStore::load_or_create(path.clone()).unwrap();
    assert!(!store.stations.is_empty());

    let idx = store
        .add_station(Station {
            name: String::new(),
            url: "https://ice1.somafm.com/defcon-128-aac".to_string(),
            country: "USA".to_string(),
            genre: "Electronic".to_string(),
            format: String::new(),
            favorite: true,
        })
        .unwrap();
    assert_eq!(store.stations[idx].format, "AAC");
    assert_eq!(store.stations[idx].country, "USA");
    assert!(store.stations[idx].name.contains("defcon"));

    let reloaded = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(reloaded.stations.len(), store.stations.len());
    assert_eq!(
        reloaded.stations[idx].url,
        "https://ice1.somafm.com/defcon-128-aac"
    );
    assert_eq!(normalized_country(&reloaded.stations[idx]), "USA");

    // Also test plain JSON array format
    let array_json = serde_json::to_string_pretty(&reloaded.stations).unwrap();
    fs::write(&path, array_json).unwrap();
    let reloaded_array = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(reloaded_array.stations.len(), store.stations.len());

    let _ = fs::remove_file(path);
}

#[test]
fn test_settings_persistence_and_defaults() {
    let path = unique_temp_file("settings");
    let mut store = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(store.settings, AppSettings::default());

    let custom = AppSettings {
        theme: ThemeKind::Synthwave,
        visualizer: VisualizerMode::MirrorBars,
        font: FontStyle::ClassicAscii,
        volume: 0.72,
        muted: true,
        last_station_url: Some("https://stream.radio357.pl/".to_string()),
    };
    store.update_settings(custom.clone()).unwrap();

    let reloaded = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(reloaded.settings, custom);

    // Legacy "settings" without volume/muted/last_station_url should default cleanly
    fs::write(
        &path,
        r#"{"settings":{"theme":"MatrixGreen","visualizer":"WaveformMiniVu","font":"Block"},"stations":[{"name":"Test","url":"https://example.com/a.mp3"}]}"#,
    )
    .unwrap();
    let legacy = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(legacy.settings.theme, ThemeKind::MatrixGreen);
    assert_eq!(legacy.settings.visualizer, VisualizerMode::WaveformMiniVu);
    assert_eq!(legacy.settings.font, FontStyle::Block);
    assert_eq!(legacy.settings.volume, 1.0);
    assert!(!legacy.settings.muted);
    assert_eq!(legacy.settings.last_station_url, None);

    // Object JSON without "settings" field should fall back to defaults cleanly
    fs::write(
        &path,
        r#"{"stations":[{"name":"Test","url":"https://example.com/a.mp3"}]}"#,
    )
    .unwrap();
    let no_settings = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(no_settings.settings, AppSettings::default());
    assert_eq!(no_settings.stations.len(), 1);
    assert_eq!(no_settings.stations[0].country, "");
    assert_eq!(normalized_country(&no_settings.stations[0]), "Other");

    let _ = fs::remove_file(path);
}

#[test]
fn test_derive_name_and_format() {
    assert_eq!(
        guess_format_from_url("https://example.com/live/radio.m3u8?token=1"),
        "HLS"
    );
    assert_eq!(
        guess_format_from_url("https://ice1.somafm.com/groovesalad-128-mp3"),
        "MP3"
    );
    assert_eq!(
        derive_name_from_url("https://stream.nightride.fm/nightride.mp3"),
        "nightride (stream.nightride.fm)"
    );
    assert_eq!(
        derive_name_from_url("https://stream.radio357.pl/"),
        "stream.radio357.pl"
    );
}
