use ascii_radio::audio::engine::{probe_stream_url, PlaybackState, PlayerEvent, PlayerHandle};
use ascii_radio::audio::hls::{
    fetch_bytes, parse_hls_media_playlist, resolve_hls_media, run_fmp4_hls_loop,
    start_continuous_hls_feeder,
};
use ascii_radio::stations::Station;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

struct Server {
    addr: std::net::SocketAddr,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn new(handler: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let worker = thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut request = String::new();
                if reader.read_line(&mut request).unwrap_or_default() == 0 {
                    break;
                }
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or_default() == 0 || line == "\r\n" {
                        break;
                    }
                }
                let handler = handler.clone();
                thread::spawn(move || {
                    handler(request.split_whitespace().nth(1).unwrap(), &mut socket)
                });
            }
        });
        Self {
            addr,
            worker: Some(worker),
        }
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(TcpStream::connect(self.addr).unwrap());
        self.worker.take().unwrap().join().unwrap();
    }
}

fn reply(socket: &mut TcpStream, mime: &str, body: &[u8]) {
    let _ = write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = socket.write_all(body);
}

fn wav() -> Vec<u8> {
    // Stereo 48 kHz, 16-bit PCM, 65536 bytes of silence.
    let mut bytes = b"RIFF\x24\x00\x01\x00WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\0\0\x01\0".to_vec();
    bytes.resize(44 + 65536, 0);
    bytes
}

fn aac() -> Vec<u8> {
    use fdk_aac::enc::*;
    let encoder = Encoder::new(EncoderParams {
        bit_rate: BitRate::Cbr(128000),
        sample_rate: 48000,
        transport: Transport::Adts,
        channels: ChannelMode::Stereo,
        audio_object_type: AudioObjectType::Mpeg4LowComplexity,
    })
    .unwrap();
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    for _ in 0..30 {
        let n = encoder
            .encode(&[100; 2048], &mut buffer)
            .unwrap()
            .output_size;
        data.extend_from_slice(&buffer[..n]);
    }
    data
}

#[test]
fn probe_requires_decoded_audio_and_check_stations_reports_failure() {
    let valid = aac();
    let server = Server::new(move |path, s| {
        if path == "/good.aac" {
            reply(s, "audio/aac", &valid);
        } else {
            let count = path[1..].trim_end_matches(".aac").parse().unwrap();
            // ADTS AAC-LC, 44.1 kHz stereo, 8 bytes per packet, invalid payload.
            reply(
                s,
                "audio/aac",
                &[0xff, 0xf1, 0x50, 0x80, 0x01, 0x1f, 0xfc, 0].repeat(count),
            );
        }
    });
    let good = server.url("/good.aac");
    let result = probe_stream_url(&good).unwrap();
    assert_eq!(
        (result.codec.as_str(), result.sample_rate, result.channels),
        ("AAC", 48000, 2)
    );
    for n in [11, 12, 30] {
        let error = probe_stream_url(&server.url(&format!("/{n}.aac"))).unwrap_err();
        assert!(
            error.contains("Packet read error") || error.contains("No non-empty"),
            "{error}"
        );
        if n == 30 {
            assert!(error.contains("No non-empty"));
        }
    }
    let bad_probe = Command::new(env!("CARGO_BIN_EXE_ascii-radio"))
        .arg("--probe")
        .arg(server.url("/30.aac"))
        .output()
        .unwrap();
    assert_eq!(bad_probe.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad_probe.stderr).contains("FAIL"));
    let path = std::env::temp_dir().join(format!("ascii-check-{}.json", server.addr.port()));
    let json =
        serde_json::json!([{"name":"good","url":good},{"name":"bad","url":server.url("/12.aac")}]);
    std::fs::write(&path, json.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ascii-radio"))
        .arg("--stations")
        .arg(&path)
        .arg("--check-stations")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(output.status.code(), Some(1));
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        out.contains("OK   | good") && out.contains("FAIL | bad"),
        "{out}"
    );
}

#[test]
fn pls_mime_plain_m3u8_and_nested_redirects_reach_pcm() {
    let server = Server::new(|path, s| match path {
        "/text.pls" => reply(s, "text/plain", b"[playlist]\nFile1=audio.wav"),
        "/radio.pls" => reply(
            s,
            "Audio/X-SCPLS; charset=utf-8",
            b"[playlist]\nFile1=audio.wav",
        ),
        "/list.m3u8" => reply(
            s,
            "audio/x-mpegurl",
            b"#EXTM3U\n#EXTINF:-1,Station\naudio.wav",
        ),
        "/redirect.m3u" => {
            let _ = write!(
                s,
                "HTTP/1.1 302 Found\r\nLocation: /dir/index.m3u\r\nContent-Length: 0\r\n\r\n"
            );
        }
        "/dir/index.m3u" => reply(s, "text/plain", b"../radio.pls"),
        "/audio.wav" => reply(s, "audio/wav\r\nicy-genre: Rock", &wav()),
        _ => panic!("Unexpected path {path}"),
    });
    for path in ["/text.pls", "/radio.pls", "/list.m3u8", "/redirect.m3u"] {
        let result = probe_stream_url(&server.url(path)).unwrap();
        assert_eq!(
            (result.codec.as_str(), result.sample_rate, result.channels),
            ("PCM", 48000, 2)
        );
        assert_eq!(
            result.track_title.as_deref(),
            (path == "/list.m3u8").then_some("Station")
        );
    }
}

#[test]
fn probe_reads_icy_title() {
    let server = Server::new(|_, s| {
        let mut body = Vec::new();
        for part in wav().chunks(512) {
            body.extend_from_slice(part);
            body.push(2);
            let mut meta = b"StreamTitle='Artist - Song';".to_vec();
            meta.resize(32, 0);
            body.extend(meta);
        }
        reply(s, "audio/wav\r\nicy-metaint: 512\r\nicy-genre: Rock", &body);
    });
    let r = probe_stream_url(&server.url("/icy")).unwrap();
    assert_eq!(r.track_title.as_deref(), Some("Artist - Song"));
}

fn station(url: String) -> Station {
    Station {
        name: "local".into(),
        url,
        country: String::new(),
        genre: String::new(),
        format: "WAV".into(),
        favorite: false,
    }
}

fn wait_for(player: &PlayerHandle, mut predicate: impl FnMut(PlayerEvent) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if let Some(event) = player.try_recv_event() {
            if predicate(event) {
                return;
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("timed out waiting for player event");
}

#[test]
fn reconnect_after_truncated_icy_metadata() {
    let requests = AtomicU64::new(0);
    let server = Server::new(move |_, s| {
        if requests.fetch_add(1, Ordering::Relaxed) == 0 {
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nicy-metaint: 128\r\nContent-Length: 8192\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(&wav()[..128]);
            let _ = s.write_all(b"\x04StreamTitle='cut");
        } else {
            thread::sleep(Duration::from_millis(60));
            reply(s, "audio/wav\r\nicy-name: Recovered", &wav());
        }
    });
    let player = PlayerHandle::headless();
    player.play(station(server.url("/live")));
    wait_for(&player, |ev| {
        matches!(ev, PlayerEvent::StateChanged(PlaybackState::Reconnecting))
    });
    wait_for(
        &player,
        |ev| matches!(ev,PlayerEvent::StationNameDiscovered{name,..} if name=="Recovered"),
    );
    wait_for(&player, |ev| {
        matches!(ev, PlayerEvent::StateChanged(PlaybackState::Playing))
    });
    assert!(player.diagnostics().reconnects >= 1);
    // The reconnect delay spans multiple output watchdog polls.
    assert_eq!(player.output_format_label(), "HEADLESS");
}

#[test]
fn switch_and_live_pause_while_downloads_are_pending() {
    let (requested, rx) = mpsc::channel();
    let (done, completed) = mpsc::channel();
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let release = gate.clone();
    let calls = AtomicU64::new(0);
    let server = Server::new(move |path, s| {
        let n = calls.fetch_add(1, Ordering::Relaxed);
        requested.send(path.to_owned()).unwrap();
        if n < 2 {
            let (lock, cv) = &*gate;
            let _wait = cv
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(6), |flag| !*flag)
                .unwrap();
            reply(s, "audio/wav\r\nicy-name: stale", &wav());
            let _ = done.send(());
        } else {
            reply(s, "audio/wav\r\nicy-name: live", &wav());
        }
    });
    let player = PlayerHandle::headless();
    let timeout = Duration::from_secs(5);
    for path in ["/old", "/new"] {
        player.play(station(server.url(path)));
        assert_eq!(rx.recv_timeout(timeout).unwrap(), path);
    }
    player.toggle_pause();
    wait_for(&player, |ev| {
        matches!(ev, PlayerEvent::StateChanged(PlaybackState::Paused))
    });
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    for _ in 0..2 {
        completed.recv_timeout(timeout).unwrap();
    }
    player.toggle_pause();
    assert_eq!(rx.recv_timeout(timeout).unwrap(), "/new");
    wait_for(&player, |ev| match ev {
        PlayerEvent::StationNameDiscovered { name, .. } => {
            assert_eq!(name, "live");
            true
        }
        PlayerEvent::Error(e) => panic!("{e}"),
        _ => false,
    });
    wait_for(&player, |ev| {
        matches!(ev, PlayerEvent::StateChanged(PlaybackState::Playing))
    });
}

#[test]
fn hls_uses_redirect_base_skips_expired_segment_and_refreshes() {
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\nvariant.m3u8";
    let segment = aac();
    let expected = segment.repeat(2);
    let polls = AtomicU64::new(0);
    let server = Server::new(move |path, s| match path {
        "/master.m3u8" => reply(s, "application/vnd.apple.mpegurl", master.as_bytes()),
        "/variant.m3u8" => {
            let _ = write!(
                s,
                "HTTP/1.1 302 Found\r\nLocation: /radio/live.m3u8\r\nContent-Length: 0\r\n\r\n"
            );
        }
        "/radio/live.m3u8" => {
            let body = if polls.fetch_add(1, Ordering::Relaxed) < 2 {
                "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:9\n#EXTINF:1,Expired\nold.aac\n#EXTINF:1,First\none.aac"
            } else {
                "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:10\n#EXTINF:1,First\none.aac\n#EXTINF:1,Second\ntwo.aac\n#EXT-X-ENDLIST"
            };
            reply(s, "application/vnd.apple.mpegurl", body.as_bytes());
        }
        "/radio/old.aac" => {
            let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        }
        "/radio/one.aac" | "/radio/two.aac" => reply(s, "audio/aac", &segment),
        _ => panic!("Unexpected path {path}"),
    });
    let url = server.url("/master.m3u8");
    let probe = probe_stream_url(&url).unwrap();
    assert_eq!(probe.protocol, "HLS");
    assert_eq!(probe.track_title.as_deref(), Some("First"));
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(3))
        .build();
    let cancel = Arc::new(AtomicBool::new(false));
    let (media_url, playlist) = resolve_hls_media(&agent, &url, master, &cancel).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut feed = start_continuous_hls_feeder(
        agent,
        media_url,
        playlist,
        cancel,
        Arc::new(AtomicU64::new(0)),
        move |title| tx.send(title).unwrap(),
    );
    let mut bytes = Vec::new();
    feed.reader.read_to_end(&mut bytes).unwrap();
    feed.feeder_handle.join().unwrap().unwrap();
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["First", "Second"]);
    assert_eq!(bytes.len(), expected.len());
    assert!(bytes == expected);
}

#[test]
fn joining_mp3_mid_frame_skips_an_isolated_adts_marker() {
    // MPEG-1 Layer III, 128 kb/s at 44.1 kHz, no padding, silent granules.
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    let server = Server::new(move |path, s| {
        let mut body = Vec::new();
        if path == "/mid.mp3" {
            // The tail of a preceding frame can contain a false AAC sync.
            body.extend_from_slice(&[0xff, 0xf1, 0x50, 0x80, 0x01, 0x1f, 0xfc, 0, 0x55, 0x55]);
        }
        body.extend(frame.repeat(16));
        reply(s, "audio/mpeg", &body);
    });
    for path in ["/clean.mp3", "/mid.mp3"] {
        let r = probe_stream_url(&server.url(path)).unwrap();
        assert_eq!((r.codec.as_str(), r.sample_rate), ("MP3", 44100));
    }
}

#[test]
fn hls_segment_and_playlist_limits() {
    let server = Server::new(|path, s| {
        let mut bytes = match path {
            "/exact" => vec![1; 8 * 1024 * 1024],
            "/over" => vec![1; 8 * 1024 * 1024 + 1],
            "/plain.m3u" => vec![b' '; 512 * 1024 + 1],
            _ => vec![b' '; 1024 * 1024 + usize::from(path == "/over.m3u8")],
        };
        if path.ends_with("m3u8") {
            bytes[..7].copy_from_slice(b"#EXT-X-");
        }
        reply(s, "application/octet-stream", &bytes);
    });
    let agent = ureq::agent();
    assert_eq!(
        fetch_bytes(&agent, &server.url("/exact")).unwrap().len(),
        8 * 1024 * 1024
    );
    assert!(fetch_bytes(&agent, &server.url("/over"))
        .unwrap_err()
        .contains("limit"));
    let resolve =
        |path| ascii_radio::audio::playlist::resolve_stream_source(&agent, &server.url(path));
    assert!(resolve("/exact.m3u8").is_ok());
    for path in ["/over.m3u8", "/plain.m3u"] {
        assert!(resolve(path).unwrap_err().contains("limit"));
    }
}

#[test]
fn fmp4_recovers_from_503_and_truncated_body_without_duplicate_data() {
    let count = Arc::new(AtomicU64::default());
    let calls = count.clone();
    let server = Server::new(move |path, s| {
        if path == "/init" {
            reply(s, "video/mp4", b"init");
            return;
        }
        match calls.fetch_add(1, Ordering::Relaxed) {
            0 => {
                let _ = write!(s, "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n");
            }
            1 => {
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\ncut");
            }
            _ => reply(s, "video/mp4", b"complete"),
        }
    });
    let url = server.url("/live.m3u8");
    let playlist = parse_hls_media_playlist(
        "#EXTM3U\n#EXT-X-MAP:URI=\"init\"\n#EXTINF:1,\na.m4s\n#EXT-X-ENDLIST",
        &url,
    );
    let mut chunks = Vec::new();
    run_fmp4_hls_loop(
        &ureq::agent(),
        &url,
        playlist,
        &AtomicBool::default(),
        &AtomicU64::default(),
        |_| {},
        |chunk| {
            chunks.push(chunk);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(chunks, [b"initcomplete"]);
    assert_eq!(count.load(Ordering::Relaxed), 3);
}

#[test]
fn hls_live_edge_retries_404_skips_403_and_handles_sequence_reset() {
    let forbidden = Arc::new(AtomicU64::default());
    let old = forbidden.clone();
    let fresh = Arc::new(AtomicU64::default());
    let latest = fresh.clone();
    let server = Server::new(move |path, s| match path {
        "/old.aac" => {
            old.fetch_add(1, Ordering::Relaxed);
            let _ = write!(s, "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        }
        "/new.aac" if latest.fetch_add(1, Ordering::Relaxed) == 0 => {
            let _ = write!(s, "HTTP/1.1 404 Missing\r\nContent-Length: 0\r\n\r\n");
        }
        "/new.aac" => reply(s, "audio/aac", b"first"),
        "/reset.aac" => reply(s, "audio/aac", b"second"),
        _ => reply(
            s,
            "text/plain",
            b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:1,\nreset.aac\n#EXT-X-ENDLIST",
        ),
    });
    let url = server.url("/live.m3u8");
    let playlist = parse_hls_media_playlist(
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:99\n\
         #EXTINF:1,\nold.aac\n#EXTINF:1,\nnew.aac",
        &url,
    );
    let mut feed = start_continuous_hls_feeder(
        ureq::agent(),
        url,
        playlist,
        Arc::default(),
        Arc::default(),
        |_| {},
    );
    let mut bytes = Vec::new();
    feed.reader.read_to_end(&mut bytes).unwrap();
    feed.feeder_handle.join().unwrap().unwrap();
    assert_eq!(bytes, b"firstsecond");
    assert_eq!(forbidden.load(Ordering::Relaxed), 1);
    assert_eq!(fresh.load(Ordering::Relaxed), 2);
}

#[test]
fn switching_and_pausing_cancel_hls_retries() {
    let (tx, rx) = mpsc::channel();
    let server = Server::new(move |path, s| {
        if path.ends_with("m3u8") {
            let body = format!(
                "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n{}.aac",
                path.trim_end_matches(".m3u8")
            );
            reply(s, "application/vnd.apple.mpegurl", body.as_bytes());
        } else {
            let _ = write!(s, "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n");
            let _ = tx.send(path.to_owned());
        }
    });
    let player = PlayerHandle::headless();
    for name in ["old", "new"] {
        player.play(station(server.url(&format!("/{name}.m3u8"))));
        for _ in 0..2 {
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(5)).unwrap(),
                format!("/{name}.aac")
            );
        }
    }
    player.toggle_pause();
    wait_for(&player, |ev| {
        matches!(ev, PlayerEvent::StateChanged(PlaybackState::Paused))
    });
    assert!(rx.recv_timeout(Duration::from_millis(650)).is_err());
    assert_eq!(player.diagnostics().hls_retries, 2);
    assert_eq!(player.diagnostics().hls_skipped, 0);
}

#[test]
fn hls_unchanged_playlist_stalls_after_elapsed_timeout() {
    const BODY: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\na.aac";
    let server = Server::new(|path, s| {
        if path == "/a.aac" {
            reply(s, "audio/aac", b"once");
        } else {
            reply(s, "application/vnd.apple.mpegurl", BODY.as_bytes());
        }
    });
    let url = server.url("/live.m3u8");
    let playlist = parse_hls_media_playlist(BODY, &url);
    let start = Instant::now();
    let mut feed = start_continuous_hls_feeder(
        ureq::agent(),
        url,
        playlist,
        Arc::default(),
        Arc::default(),
        |_| {},
    );
    let mut bytes = Vec::new();
    feed.reader.read_to_end(&mut bytes).unwrap();
    let error = feed.feeder_handle.join().unwrap().unwrap_err();
    assert!(error.contains("stalled"));
    assert!(start.elapsed() >= Duration::from_secs(10));
    assert_eq!(bytes, b"once");
}

#[test]
fn hls_exhausted_retries_report_the_http_error_and_count_one_skip() {
    let server = Server::new(|path, s| {
        if path.ends_with("m3u8") {
            reply(
                s,
                "application/vnd.apple.mpegurl",
                b"#EXTM3U\n#EXTINF:1,\na.aac\n#EXT-X-ENDLIST",
            );
        } else {
            let _ = write!(s, "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let player = PlayerHandle::headless();
    player.play(station(server.url("/live.m3u8")));
    wait_for(
        &player,
        |event| matches!(event, PlayerEvent::Error(message) if message.contains("503")),
    );
    let stats = player.diagnostics();
    assert_eq!(stats.hls_retries, 2);
    assert_eq!(stats.hls_skipped, 1);
}
