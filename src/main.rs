use ascii_radio::app::{App, AppConfig};
use ascii_radio::audio::engine::probe_stream_url;
use ascii_radio::audio::output::inspect_default_audio_output;
use ascii_radio::stations::{default_stations_path, StationStore};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::path::PathBuf;
use std::process;

fn main() {
    let mut stations_path: Option<PathBuf> = None;
    let mut initial_url: Option<String> = None;
    let mut ascii_only = false;
    let mut eco_mode = false;
    let mut probe_url: Option<String> = None;
    let mut check_stations = false;
    let mut audio_info = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return;
            }
            "--audio-info" => audio_info = true,
            "--stations" => {
                let p = args.next().unwrap_or_else(|| {
                    eprintln!("Error: --stations requires a file path");
                    process::exit(2);
                });
                stations_path = Some(PathBuf::from(p));
            }
            "--url" => {
                let u = args.next().unwrap_or_else(|| {
                    eprintln!("Error: --url requires a stream URL");
                    process::exit(2);
                });
                initial_url = Some(u);
            }
            "--ascii" => ascii_only = true,
            "--eco" => eco_mode = true,
            "--probe" => {
                let u = args.next().unwrap_or_else(|| {
                    eprintln!("Error: --probe requires a stream URL");
                    process::exit(2);
                });
                probe_url = Some(u);
            }
            "--check-stations" => check_stations = true,
            other => {
                if other.starts_with("http://") || other.starts_with("https://") {
                    initial_url = Some(other.to_string());
                } else {
                    eprintln!("Unknown argument: {other}");
                    print_help();
                    process::exit(2);
                }
            }
        }
    }

    if audio_info {
        match inspect_default_audio_output() {
            Ok(info) => {
                println!(
                    "Device:        {}\nSample Rate:   {} Hz\nChannels:      {}\nSample Format: {}\nOutput Label:  {}\nAAC Decoder:   Fraunhofer FDK-AAC (AAC-LC / HE-AAC v1 SBR / HE-AAC v2 PS)\nResampler:     32-tap Kaiser windowed sinc (phase-interpolated, bit-exact passthrough when rates match)\nEqualizer:     7-band f64 biquad graphic EQ (63 Hz - 16 kHz) + dynamic Loudness contour\nVolume & Gain: Quadratic perceptual curve (100% = unity), stereo peak limiter + soft-knee limiter, TPDF dither on 16-bit PCM",
                    info.device_name,
                    info.sample_rate,
                    info.channels,
                    info.sample_format,
                    info.format_label
                );
                return;
            }
            Err(err) => {
                eprintln!("Audio output check failed: {err}");
                process::exit(1);
            }
        }
    }

    if let Some(url) = probe_url {
        match probe_stream_url(&url) {
            Ok(res) => {
                println!(
                    "OK | proto={} | codec={} | {}Hz | {}ch | icy_name={:?} | br={:?} | title={:?}",
                    res.protocol,
                    res.codec,
                    res.sample_rate,
                    res.channels,
                    res.icy_name,
                    res.bitrate_kbps,
                    res.track_title
                );
                return;
            }
            Err(err) => {
                eprintln!("FAIL | {url} | {err}");
                process::exit(1);
            }
        }
    }

    let path = stations_path.unwrap_or_else(default_stations_path);
    let store = match StationStore::load_or_create(path.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Failed to load stations from {}: {}", path.display(), e);
            process::exit(1);
        }
    };

    if check_stations {
        let mut failures = 0usize;
        println!(
            "Checking {} stations from {}...",
            store.stations.len(),
            path.display()
        );
        for (i, st) in store.stations.iter().enumerate() {
            match probe_stream_url(&st.url) {
                Ok(res) => {
                    println!(
                        "[{:>2}] OK   | {:<26} | {:<8} | {:<6} | {}Hz {}ch | {}",
                        i + 1,
                        st.name,
                        res.protocol,
                        res.codec,
                        res.sample_rate,
                        res.channels,
                        st.url
                    );
                }
                Err(err) => {
                    failures += 1;
                    println!(
                        "[{:>2}] FAIL | {:<26} | {} | {}",
                        i + 1,
                        st.name,
                        st.url,
                        err
                    );
                }
            }
        }
        if failures > 0 {
            eprintln!("{failures} station(s) failed probe.");
            process::exit(1);
        }
        println!("All {} stations verified OK.", store.stations.len());
        return;
    }

    // Install panic hook so terminal state is always restored cleanly
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        default_hook(info);
    }));

    if let Err(e) = setup_terminal() {
        let _ = restore_terminal();
        eprintln!("Failed to initialize terminal: {e}");
        process::exit(1);
    }

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            let _ = restore_terminal();
            eprintln!("Failed to create TUI terminal: {e}");
            process::exit(1);
        }
    };

    let mut app = App::new(
        store,
        AppConfig {
            ascii_only,
            eco_mode,
            initial_url,
        },
    );

    let run_res = app.run(&mut terminal);
    let _ = terminal.show_cursor();
    let _ = restore_terminal();

    if let Err(e) = run_res {
        eprintln!("Application error: {e}");
        process::exit(1);
    }
}

fn setup_terminal() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    Ok(())
}

fn restore_terminal() -> io::Result<()> {
    let raw = disable_raw_mode();
    let mut stdout = io::stdout();
    raw.and(execute!(stdout, DisableBracketedPaste))
        .and(execute!(stdout, DisableMouseCapture))
        .and(execute!(stdout, LeaveAlternateScreen))
}

fn print_help() {
    println!(
        "ascii-radio - Fast cross-platform ASCII/Unicode console radio player\n\
         \n\
         USAGE:\n\
           ascii-radio [OPTIONS] [STREAM_URL]\n\
         \n\
         OPTIONS:\n\
           --stations <path>   Load/save stations JSON from custom path (default: beside exe or OS config dir)\n\
           --url <url>         Add/select and immediately play a stream URL\n\
           --ascii             Pure 7-bit ASCII borders, fonts, and VU meters\n\
           --eco               Start in low-CPU Eco VU meter mode\n\
           --probe <url>       Headless probe & decode check for a single stream URL\n\
           --check-stations    Probe all stations in stations.json and print status table\n\
           --audio-info        Inspect default sound card output format & resampler settings\n\
           -h, --help          Show this help message\n\
         \n\
         SUPPORTED FORMATS:\n\
           MP3, AAC / ADTS, Shoutcast / Icecast (ICY metadata), HLS (.m3u8), Ogg/Vorbis, FLAC, PLS, M3U, XSPF"
    );
}
