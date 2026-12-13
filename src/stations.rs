use crate::audio::eq::EqConfig;
use crate::ui::font::FontStyle;
use crate::ui::theme::ThemeKind;
use crate::ui::visualizer::VisualizerMode;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn default_volume() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    #[serde(default)]
    pub theme: ThemeKind,
    #[serde(default)]
    pub visualizer: VisualizerMode,
    #[serde(default)]
    pub font: FontStyle,
    #[serde(default = "default_volume")]
    pub volume: f32,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub last_station_url: Option<String>,
    #[serde(default)]
    pub eq: EqConfig,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeKind::default(),
            visualizer: VisualizerMode::default(),
            font: FontStyle::default(),
            volume: default_volume(),
            muted: false,
            last_station_url: None,
            eq: EqConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Station {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub favorite: bool,
}

pub fn normalized_country(station: &Station) -> &str {
    let trimmed = station.country.trim();
    if trimmed.is_empty() {
        "Other"
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StationsWrapper {
    #[serde(default)]
    settings: AppSettings,
    stations: Vec<Station>,
}

pub struct StationStore {
    pub path: PathBuf,
    pub stations: Vec<Station>,
    pub settings: AppSettings,
}

impl StationStore {
    /// Load stations from `path`. If the file doesn't exist, create it with curated defaults.
    /// Supports both `{ "stations": [...] }` and plain `[...]` JSON formats.
    pub fn load_or_create(path: PathBuf) -> Result<Self, String> {
        if !path.exists() {
            let stations = default_stations();
            let store = Self {
                path: path.clone(),
                stations,
                settings: AppSettings::default(),
            };
            store.save()?;
            return Ok(store);
        }

        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
        let trimmed = raw.trim();
        let (mut stations, mut settings): (Vec<Station>, AppSettings) = if trimmed.is_empty() {
            (Vec::new(), AppSettings::default())
        } else if trimmed.starts_with('[') {
            let list = serde_json::from_str(trimmed)
                .map_err(|e| format!("Invalid stations JSON array in {}: {}", path.display(), e))?;
            (list, AppSettings::default())
        } else {
            let wrapper: StationsWrapper = serde_json::from_str(trimmed).map_err(|e| {
                format!("Invalid stations JSON object in {}: {}", path.display(), e)
            })?;
            (wrapper.stations, wrapper.settings)
        };
        settings.volume = settings.volume.clamp(0.0, 1.5);
        settings.eq = settings.eq.sanitized();

        for s in &mut stations {
            if s.format.trim().is_empty() {
                s.format = guess_format_from_url(&s.url);
            }
            if s.name.trim().is_empty() {
                s.name = derive_name_from_url(&s.url);
            }
        }

        Ok(Self {
            path,
            stations,
            settings,
        })
    }

    /// Save stations and UI settings atomically (write temp file then rename/replace) as pretty UTF-8 JSON.
    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                fs::create_dir_all(parent).map_err(|e| {
                    format!("Failed to create directory {}: {}", parent.display(), e)
                })?;
            }
        }

        let wrapper = StationsWrapper {
            settings: self.settings.clone(),
            stations: self.stations.clone(),
        };
        let json = serde_json::to_string_pretty(&wrapper)
            .map_err(|e| format!("Failed to serialize stations: {}", e))?;

        let tmp_path = temp_path_for(&self.path);
        fs::write(&tmp_path, format!("{json}\n"))
            .map_err(|e| format!("Failed to write {}: {}", tmp_path.display(), e))?;

        if let Err(rename_err) = fs::rename(&tmp_path, &self.path) {
            // On Windows, rename can fail if destination exists on older filesystems/locks; fallback to copy/overwrite
            if let Err(write_err) = fs::write(&self.path, format!("{json}\n")) {
                let _ = fs::remove_file(&tmp_path);
                return Err(format!(
                    "Failed to save {}: rename={}, write={}",
                    self.path.display(),
                    rename_err,
                    write_err
                ));
            }
            let _ = fs::remove_file(&tmp_path);
        }

        Ok(())
    }

    pub fn add_station(&mut self, mut station: Station) -> Result<usize, String> {
        station.url = station.url.trim().to_string();
        if station.name.trim().is_empty() {
            station.name = derive_name_from_url(&station.url);
        } else {
            station.name = station.name.trim().to_string();
        }
        station.country = station.country.trim().to_string();
        station.genre = station.genre.trim().to_string();
        if station.format.trim().is_empty() {
            station.format = guess_format_from_url(&station.url);
        }
        self.stations.push(station);
        self.save()?;
        Ok(self.stations.len() - 1)
    }

    pub fn update_station(&mut self, index: usize, mut station: Station) -> Result<(), String> {
        if index >= self.stations.len() {
            return Err("Station index out of range".to_string());
        }
        station.url = station.url.trim().to_string();
        if station.name.trim().is_empty() {
            station.name = derive_name_from_url(&station.url);
        } else {
            station.name = station.name.trim().to_string();
        }
        station.country = station.country.trim().to_string();
        station.genre = station.genre.trim().to_string();
        if station.format.trim().is_empty() {
            station.format = guess_format_from_url(&station.url);
        }
        self.stations[index] = station;
        self.save()
    }

    pub fn remove_station(&mut self, index: usize) -> Result<Station, String> {
        if index >= self.stations.len() {
            return Err("Station index out of range".to_string());
        }
        let removed = self.stations.remove(index);
        self.save()?;
        Ok(removed)
    }

    pub fn toggle_favorite(&mut self, index: usize) -> Result<bool, String> {
        if index >= self.stations.len() {
            return Err("Station index out of range".to_string());
        }
        self.stations[index].favorite = !self.stations[index].favorite;
        let fav = self.stations[index].favorite;
        self.save()?;
        Ok(fav)
    }

    pub fn update_settings(&mut self, settings: AppSettings) -> Result<(), String> {
        self.settings = settings;
        self.save()
    }
}

fn temp_path_for(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("stations.json");
    let tmp_name = format!(".{file_name}.tmp");
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

/// Derive a clean human-readable station name from a stream URL when the user leaves Name blank.
pub fn derive_name_from_url(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);

    let mut parts = without_scheme.splitn(2, '/');
    let host_port = parts.next().unwrap_or("Unknown Stream");
    let path = parts.next().unwrap_or("");

    let host = host_port.split(':').next().unwrap_or(host_port);
    let clean_host = host.strip_prefix("www.").unwrap_or(host);

    let path_clean = path.split('?').next().unwrap_or("");
    let last_seg = path_clean.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");

    // Strip known extensions/playlist suffixes
    let seg_base = last_seg
        .split('.')
        .next()
        .unwrap_or(last_seg)
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');

    let is_generic = seg_base.is_empty()
        || matches!(
            seg_base.to_ascii_lowercase().as_str(),
            "stream"
                | "live"
                | "listen"
                | "play"
                | "playlist"
                | "index"
                | "master"
                | "radio"
                | "audio"
        );

    if !is_generic && seg_base.len() >= 3 {
        let pretty_seg = seg_base.replace(['-', '_'], " ");
        format!("{} ({})", pretty_seg, clean_host)
    } else if !clean_host.is_empty() {
        clean_host.to_string()
    } else {
        "Custom Stream".to_string()
    }
}

/// Guess short format badge from URL extension or keywords.
pub fn guess_format_from_url(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    let path_part = lower.split('?').next().unwrap_or(&lower);

    if path_part.ends_with(".m3u8") || lower.contains("m3u8") {
        "HLS".to_string()
    } else if path_part.ends_with(".aac")
        || path_part.ends_with(".aacp")
        || lower.contains("aac")
        || lower.contains("/adts")
    {
        "AAC".to_string()
    } else if path_part.ends_with(".flac") || lower.contains("flac") {
        "FLAC".to_string()
    } else if path_part.ends_with(".ogg") || path_part.ends_with(".oga") || lower.contains("ogg") {
        "OGG".to_string()
    } else if path_part.ends_with(".pls") {
        "PLS".to_string()
    } else if path_part.ends_with(".m3u") {
        "M3U".to_string()
    } else if path_part.ends_with(".mp3") || lower.contains("mp3") {
        "MP3".to_string()
    } else {
        "STREAM".to_string()
    }
}

fn non_empty_env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Returns the platform-standard per-user config root directory:
/// - Windows: `%APPDATA%` (fallback `%LOCALAPPDATA%`)
/// - macOS: `$XDG_CONFIG_HOME` if set, otherwise `$HOME/Library/Application Support`
/// - Linux / other Unix: `$XDG_CONFIG_HOME` if set, otherwise `$HOME/.config`
pub fn user_config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        non_empty_env_path("APPDATA").or_else(|| non_empty_env_path("LOCALAPPDATA"))
    }
    #[cfg(target_os = "macos")]
    {
        non_empty_env_path("XDG_CONFIG_HOME").or_else(|| {
            non_empty_env_path("HOME").map(|h| h.join("Library").join("Application Support"))
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        non_empty_env_path("XDG_CONFIG_HOME")
            .or_else(|| non_empty_env_path("HOME").map(|h| h.join(".config")))
    }
}

fn is_managed_package_dir(dir: &Path) -> bool {
    let normalized = dir
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized.contains("\\microsoft\\winget\\packages\\")
        || normalized.contains("\\cellar\\")
        || normalized.contains("\\nix\\store\\")
}

/// Resolve the default `stations.json` path:
/// 1. Portable mode: `stations.json` beside the executable (except inside managed package dirs).
/// 2. Per-user OS config directory: `<config_dir>/ascii-radio/stations.json`.
/// 3. Fallback: `stations.json` in the current working directory.
pub fn resolve_default_stations_path(
    exe_path: Option<&Path>,
    config_dir: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = exe_path.and_then(Path::parent) {
        if !is_managed_package_dir(dir) {
            let beside_exe = dir.join("stations.json");
            if beside_exe.exists() {
                return beside_exe;
            }
        }
    }
    if let Some(cfg) = config_dir {
        return cfg.join("ascii-radio").join("stations.json");
    }
    PathBuf::from("stations.json")
}

pub fn default_stations_path() -> PathBuf {
    resolve_default_stations_path(std::env::current_exe().ok().as_deref(), user_config_dir())
}

fn st(name: &str, url: &str, country: &str, genre: &str, format: &str, favorite: bool) -> Station {
    Station {
        name: name.to_string(),
        url: url.to_string(),
        country: country.to_string(),
        genre: genre.to_string(),
        format: format.to_string(),
        favorite,
    }
}

pub fn default_stations() -> Vec<Station> {
    vec![
        // Poland (32)
        st(
            "Radio 357",
            "https://stream.radio357.pl/",
            "Poland",
            "Eclectic",
            "MP3",
            true,
        ),
        st(
            "Radio 357 (HLS)",
            "https://stream.rcs.revma.com/ye5kghkgcm0uv/hls.m3u8",
            "Poland",
            "Eclectic",
            "HLS",
            true,
        ),
        st(
            "Radio Nowy Swiat",
            "https://stream.rcs.revma.com/ypqt40u0x1zuv",
            "Poland",
            "Eclectic",
            "MP3",
            true,
        ),
        st(
            "Polskie Radio Jedynka (HLS)",
            "https://stream11.polskieradio.pl/pr1/pr1.sdp/playlist.m3u8",
            "Poland",
            "Public / News / Music",
            "HLS",
            false,
        ),
        st(
            "Polskie Radio Dwojka (HLS)",
            "https://stream12.polskieradio.pl/pr2/pr2.sdp/playlist.m3u8",
            "Poland",
            "Classical / Culture",
            "HLS",
            true,
        ),
        st(
            "Polskie Radio Trojka (HLS)",
            "https://stream13.polskieradio.pl/pr3/pr3.sdp/playlist.m3u8",
            "Poland",
            "Alternative / Rock / Culture",
            "HLS",
            true,
        ),
        st(
            "Polskie Radio Czworka (HLS)",
            "https://stream14.polskieradio.pl/pr4/pr4.sdp/playlist.m3u8",
            "Poland",
            "Electronic / Youth",
            "HLS",
            false,
        ),
        st(
            "Polskie Radio 24 (HLS)",
            "https://stream15.polskieradio.pl/pr24/pr24.sdp/playlist.m3u8",
            "Poland",
            "News / Talk",
            "HLS",
            false,
        ),
        st(
            "Polskie Radio Chopin",
            "http://stream3.polskieradio.pl:8910/",
            "Poland",
            "Classical / Piano",
            "MP3",
            false,
        ),
        st(
            "Polskie Radio Kierowcow",
            "http://stream3.polskieradio.pl:8918/",
            "Poland",
            "Travel / Pop & Rock",
            "MP3",
            false,
        ),
        st(
            "Antyradio",
            "https://r.dcs.redcdn.pl/sc/o2/Eurozet/live/antyradio.livx?audio=5",
            "Poland",
            "Rock / Metal",
            "MP3",
            true,
        ),
        st(
            "Radio ZET",
            "https://r.dcs.redcdn.pl/sc/o2/Eurozet/live/audio.livx?audio=5",
            "Poland",
            "Pop / Hits",
            "MP3",
            false,
        ),
        st(
            "Chillizet",
            "https://ch.cdn.eurozet.pl/chi-net.mp3",
            "Poland",
            "Chillout / Lounge",
            "MP3",
            false,
        ),
        st(
            "Meloradio",
            "https://r.dcs.redcdn.pl/sc/o2/Eurozet/live/meloradio.livx?audio=5",
            "Poland",
            "Soft Pop / Easy Listening",
            "MP3",
            false,
        ),
        st(
            "Radio Plus",
            "https://pl.cdn.eurozet.pl/plu-waw.mp3",
            "Poland",
            "Classic Hits",
            "MP3",
            false,
        ),
        st(
            "Radio TOK FM",
            "https://radiostream.pl/tuba10-2.mp3",
            "Poland",
            "News / Talk",
            "MP3",
            false,
        ),
        st(
            "Radio Zlote Przeboje",
            "https://radiostream.pl/tuba9-1.mp3",
            "Poland",
            "Classic Hits / Oldies",
            "MP3",
            false,
        ),
        st(
            "Rock Radio",
            "https://radiostream.pl/tuba8-1.mp3",
            "Poland",
            "Classic Rock",
            "MP3",
            false,
        ),
        st(
            "Radio Pogoda",
            "http://stream30.radiostream.pl/tuba138-1.mp3",
            "Poland",
            "Oldies / Retro",
            "MP3",
            false,
        ),
        st(
            "RMF FM",
            "https://rs201-krk-cyfronet.rmfstream.pl/rmf_fm",
            "Poland",
            "Pop & Rock",
            "MP3",
            false,
        ),
        st(
            "RMF MAXXX",
            "https://rs101-krk.rmfstream.pl/rmf_maxxx",
            "Poland",
            "Dance / Hits",
            "MP3",
            false,
        ),
        st(
            "RMF Classic",
            "https://rs201-krk-cyfronet.rmfstream.pl/rmf_classic",
            "Poland",
            "Film & Classical",
            "MP3",
            false,
        ),
        st(
            "RMF24",
            "https://rs201-krk-cyfronet.rmfstream.pl/rmf_24",
            "Poland",
            "News / Music",
            "MP3",
            false,
        ),
        st(
            "Eska Rock",
            "https://waw.ic.smcdn.pl/2380-1.mp3",
            "Poland",
            "Rock",
            "MP3",
            false,
        ),
        st(
            "Radio Eska",
            "https://waw.ic.smcdn.pl/2330-1.mp3",
            "Poland",
            "Pop / Hits",
            "MP3",
            false,
        ),
        st(
            "VOX FM",
            "https://waw.ic.smcdn.pl/2320-1.mp3",
            "Poland",
            "Dance / Disco",
            "MP3",
            false,
        ),
        st(
            "Radio RAM",
            "http://stream4.nadaje.com:9220/ram",
            "Poland",
            "Chillout / Jazz / Indie",
            "MP3",
            false,
        ),
        st(
            "Radio Kampus",
            "http://193.0.98.66:8005/",
            "Poland",
            "Indie / Electronic / Alternative",
            "MP3",
            false,
        ),
        st(
            "Radio Krakow",
            "http://stream3.nadaje.com:9116/radiokrakow",
            "Poland",
            "Regional / Culture / Music",
            "MP3",
            false,
        ),
        st(
            "Radio Wroclaw",
            "http://stream4.nadaje.com:9240/prw",
            "Poland",
            "Regional / Rock & Pop",
            "MP3",
            false,
        ),
        st(
            "Radio Gdansk",
            "http://stream.task.gda.pl:8000/rg1",
            "Poland",
            "Regional / Pop & News",
            "MP3",
            false,
        ),
        st(
            "SmoothJazz.com.pl",
            "https://bcast.vigormultimedia.com:48888/sjcompl320mp3",
            "Poland",
            "Smooth Jazz 320k",
            "MP3",
            false,
        ),
        // United Kingdom - BBC Radio (7)
        st(
            "BBC Radio 1",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_one.m3u8",
            "United Kingdom",
            "Pop / New Music",
            "HLS",
            true,
        ),
        st(
            "BBC Radio 1Xtra",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_1xtra.m3u8",
            "United Kingdom",
            "Hip-Hop / R&B / Grime",
            "HLS",
            false,
        ),
        st(
            "BBC Radio 2",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_two.m3u8",
            "United Kingdom",
            "Adult Contemporary / Hits",
            "HLS",
            false,
        ),
        st(
            "BBC Radio 3",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_three.m3u8",
            "United Kingdom",
            "Classical / Jazz / Arts",
            "HLS",
            false,
        ),
        st(
            "BBC Radio 4",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_fourfm.m3u8",
            "United Kingdom",
            "News / Drama / Talk",
            "HLS",
            false,
        ),
        st(
            "BBC Radio 6 Music",
            "https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_6music.m3u8",
            "United Kingdom",
            "Indie / Alternative",
            "HLS",
            true,
        ),
        st(
            "BBC World Service",
            "https://as-hls-ww-live.akamaized.net/pool_87948813/live/ww/bbc_world_service/bbc_world_service.isml/bbc_world_service-audio=96000.norewind.m3u8",
            "United Kingdom",
            "World News",
            "HLS",
            false,
        ),
        // USA (9)
        st(
            "SomaFM Groove Salad",
            "https://ice2.somafm.com/groovesalad-128-mp3",
            "USA",
            "Ambient / Chillout",
            "MP3",
            true,
        ),
        st(
            "SomaFM Drone Zone",
            "https://ice2.somafm.com/dronezone-128-mp3",
            "USA",
            "Atmospheric / Drone",
            "MP3",
            false,
        ),
        st(
            "SomaFM DEF CON Radio",
            "https://ice2.somafm.com/defcon-128-mp3",
            "USA",
            "Electronic / Hacker",
            "MP3",
            false,
        ),
        st(
            "SomaFM Lush",
            "https://ice2.somafm.com/lush-128-mp3",
            "USA",
            "Vocal Electronica",
            "MP3",
            false,
        ),
        st(
            "Nightride FM",
            "https://stream.nightride.fm/nightride.mp3",
            "USA",
            "Synthwave / Retrowave",
            "MP3",
            true,
        ),
        st(
            "Radio Paradise Main",
            "https://stream.radioparadise.com/aac-320",
            "USA",
            "Eclectic / Rock",
            "AAC",
            false,
        ),
        st(
            "Radio Paradise FLAC",
            "https://stream.radioparadise.com/flac",
            "USA",
            "Eclectic / Lossless",
            "FLAC",
            false,
        ),
        st(
            "Radio Paradise Mellow FLAC",
            "https://stream.radioparadise.com/mellow-flac",
            "USA",
            "Mellow / Lossless",
            "FLAC",
            false,
        ),
        st(
            "Radio Paradise Rock FLAC",
            "https://stream.radioparadise.com/rock-flac",
            "USA",
            "Rock / Lossless",
            "FLAC",
            false,
        ),
        // France (3)
        st(
            "FIP Radio France",
            "https://stream.radiofrance.fr/fip/fip_hifi.m3u8",
            "France",
            "Eclectic / Jazz / World",
            "HLS",
            false,
        ),
        st(
            "France Inter",
            "https://stream.radiofrance.fr/franceinter/franceinter_hifi.m3u8",
            "France",
            "News / Culture / Music",
            "HLS",
            false,
        ),
        st(
            "France Musique",
            "https://stream.radiofrance.fr/francemusique/francemusique_hifi.m3u8",
            "France",
            "Classical / Jazz",
            "HLS",
            false,
        ),
        // Germany (2)
        st(
            "Deutschlandfunk",
            "https://st01.sslstream.dlf.de/dlf/01/high/aac/stream.aac",
            "Germany",
            "News / Culture",
            "AAC",
            false,
        ),
        st(
            "BR-KLASSIK",
            "https://dispatcher.rndfnk.com/br/brklassik/live/mp3/high",
            "Germany",
            "Classical",
            "MP3",
            false,
        ),
        // Switzerland (3)
        st(
            "Radio Swiss Jazz",
            "https://stream.srg-ssr.ch/m/rsj/aacp_96",
            "Switzerland",
            "Jazz",
            "AAC",
            false,
        ),
        st(
            "Radio Swiss Classic",
            "https://stream.srg-ssr.ch/m/rsc_de/aacp_96",
            "Switzerland",
            "Classical",
            "AAC",
            false,
        ),
        st(
            "Radio Swiss Pop",
            "https://stream.srg-ssr.ch/m/rsp/aacp_96",
            "Switzerland",
            "Pop",
            "AAC",
            false,
        ),
        // Netherlands (2)
        st(
            "NPO Radio 2",
            "https://icecast.omroep.nl/radio2-bb-mp3",
            "Netherlands",
            "Pop / Classic Hits",
            "MP3",
            false,
        ),
        st(
            "NPO 3FM",
            "https://icecast.omroep.nl/3fm-bb-mp3",
            "Netherlands",
            "Alternative / Pop",
            "MP3",
            false,
        ),
    ]
}
