use ascii_radio::audio::eq::{EqConfig, EqPreset};
use ascii_radio::stations::{
    derive_name_from_url, guess_format_from_url, normalized_country, resolve_default_stations_path,
    AppSettings, Station, StationStore,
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
        eq: EqConfig {
            preset: EqPreset::Custom,
            custom_bands: [4.0, 2.0, 0.0, -1.0, 1.5, 3.0, -2.0],
            loudness: true,
        },
    };
    store.update_settings(custom.clone()).unwrap();

    let reloaded = StationStore::load_or_create(path.clone()).unwrap();
    assert_eq!(reloaded.settings, custom);

    // Legacy "settings" without volume/muted/last_station_url/eq should default cleanly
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
    assert_eq!(legacy.settings.eq, EqConfig::default());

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

#[test]
fn test_resolve_default_stations_path() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("ascii_radio_path_test_{nanos}"));
    let portable_dir = root.join("portable");
    let config_dir = root.join("config");
    let winget_pkg_dir = root
        .join("Microsoft")
        .join("WinGet")
        .join("Packages")
        .join("twiti7.ascii-radio");

    fs::create_dir_all(&portable_dir).unwrap();
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&winget_pkg_dir).unwrap();

    // 1. Portable mode: stations.json beside exe outside managed package dir
    let portable_exe = portable_dir.join("ascii-radio.exe");
    let portable_stations = portable_dir.join("stations.json");
    fs::write(&portable_stations, "[]").unwrap();
    assert_eq!(
        resolve_default_stations_path(Some(&portable_exe), Some(config_dir.clone())),
        portable_stations
    );

    // 2. No stations.json beside exe -> OS config dir
    let symlink_exe = root.join("WinGet").join("Links").join("ascii-radio.exe");
    assert_eq!(
        resolve_default_stations_path(Some(&symlink_exe), Some(config_dir.clone())),
        config_dir.join("ascii-radio").join("stations.json")
    );

    // 3. Managed package dir (WinGet\Packages) ignores bundled stations.json -> OS config dir
    let winget_exe = winget_pkg_dir.join("ascii-radio.exe");
    fs::write(winget_pkg_dir.join("stations.json"), "[]").unwrap();
    assert_eq!(
        resolve_default_stations_path(Some(&winget_exe), Some(config_dir.clone())),
        config_dir.join("ascii-radio").join("stations.json")
    );

    // 4. No stations.json beside exe and no config_dir -> cwd fallback
    assert_eq!(
        resolve_default_stations_path(Some(&symlink_exe), None),
        PathBuf::from("stations.json")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn failed_writes_leave_every_mutation_uncommitted() {
    let path = unique_temp_file("blocked");
    let mut store = StationStore::load_or_create(path.clone()).unwrap();
    let before = fs::read(&path).unwrap();
    let stations = store.stations.clone();
    store.path = path.join("invalid-child");
    let mut changed = stations[0].clone();
    changed.name = "Changed".into();
    assert!(store.add_station(changed.clone()).is_err());
    assert!(store.update_station(0, changed).is_err());
    assert!(store.toggle_favorite(0).is_err());
    assert!(store.remove_station(0).is_err());
    assert!(store
        .update_settings(AppSettings {
            muted: true,
            ..Default::default()
        })
        .is_err());
    assert_eq!(stations, store.stations);
    assert_eq!(AppSettings::default(), store.settings);
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::remove_file(path).unwrap();
}

#[test]
fn failed_replacement_cleans_up_only_its_temp_file() {
    let dir = unique_temp_file("rename");
    let mut store = StationStore::load_or_create(dir.join("stations.json")).unwrap();
    let before = fs::read(&store.path).unwrap();
    let original = store.stations.clone();
    let blocked = dir.join("blocked");
    fs::create_dir(&blocked).unwrap();
    store.path = blocked.clone();
    assert!(store.remove_station(0).is_err());
    assert_eq!(store.stations, original);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_dir(blocked).unwrap();
    store.path = dir.join("stations.json");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // A lock that permits direct overwrites but denies replacement.
        let _lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&store.path)
            .unwrap();
        assert!(store.remove_station(0).is_err());
        assert_eq!(store.stations, original);
    }
    assert_eq!(fs::read(&store.path).unwrap(), before);
    fs::remove_file(store.path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn racing_saves_publish_only_whole_snapshots() {
    let dir = unique_temp_file("race");
    let path = dir.join("stations.json");
    let a = StationStore::load_or_create(path.clone()).unwrap();
    let mut b = StationStore::load_or_create(path.clone()).unwrap();
    b.stations.truncate(1);
    b.settings.muted = true;
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for store in [&a, &b] {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                store.save().unwrap();
            });
        }
    });
    let result = StationStore::load_or_create(path.clone()).unwrap();
    assert!([a, b]
        .iter()
        .any(|store| store.stations == result.stations && store.settings == result.settings));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
