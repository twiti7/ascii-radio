use crate::audio::mpegts::{looks_like_mpegts, MpegTsAudioDemuxer};
use crate::audio::playlist::resolve_relative_url;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct HlsSegmentEntry {
    pub seq: u64,
    pub url: String,
    pub map_url: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HlsMediaPlaylist {
    pub target_duration: f32,
    pub media_sequence: u64,
    pub end_list: bool,
    pub segments: Vec<HlsSegmentEntry>,
}

/// Parse an HLS master playlist and select the best audio-friendly variant URL.
/// Returns `Some(variant_url)` if this is a master playlist, or `None` if it is already a media playlist.
pub fn select_hls_variant(content: &str, base_url: &str) -> Option<String> {
    if !content.contains("#EXT-X-STREAM-INF") && !content.contains("#EXT-X-MEDIA:") {
        return None;
    }

    let mut audio_groups: Vec<(String, String)> = Vec::new(); // (group_id, uri)
    let mut variants: Vec<(u64, bool, String)> = Vec::new(); // (bandwidth, audio_only, url)

    let mut pending_bw: Option<u64> = None;
    let mut pending_audio_only = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(attrs) = line.strip_prefix("#EXT-X-MEDIA:") {
            if attrs.contains("TYPE=AUDIO") {
                if let Some(uri) = extract_quoted_attr(attrs, "URI") {
                    let group = extract_quoted_attr(attrs, "GROUP-ID").unwrap_or_default();
                    audio_groups.push((group, resolve_relative_url(base_url, &uri)));
                }
            }
            continue;
        }
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let bw = extract_uint_attr(attrs, "BANDWIDTH").unwrap_or(128_000);
            let codecs = extract_quoted_attr(attrs, "CODECS")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let has_resolution = attrs.contains("RESOLUTION=");
            let audio_only = !has_resolution && (codecs.is_empty() || !codecs.contains("avc"));
            pending_bw = Some(bw);
            pending_audio_only = audio_only;
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(bw) = pending_bw.take() {
            variants.push((bw, pending_audio_only, resolve_relative_url(base_url, line)));
        }
    }

    // Prefer dedicated audio rendition if present (e.g., radio streams with separate audio group)
    if let Some((_, uri)) = audio_groups.first() {
        if variants.iter().all(|(_, audio_only, _)| !*audio_only) {
            return Some(uri.clone());
        }
    }

    // Prefer audio-only variants; among them pick highest <= 320 kbps or lowest above 320 kbps
    variants.sort_by_key(|(bw, audio_only, _)| {
        let tier = if *audio_only { 0u8 } else { 1u8 };
        let dist = if *bw <= 350_000 { 350_000 - *bw } else { *bw };
        (tier, dist)
    });

    variants
        .first()
        .map(|(_, _, u)| u.clone())
        .or_else(|| audio_groups.first().map(|(_, u)| u.clone()))
}

pub fn parse_hls_media_playlist(content: &str, base_url: &str) -> HlsMediaPlaylist {
    let mut target_duration = 5.0_f32;
    let mut media_sequence = 0_u64;
    let mut end_list = false;
    let mut current_map: Option<String> = None;
    let mut pending_title: Option<String> = None;
    let mut segments = Vec::new();
    let mut idx = 0_u64;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            if let Ok(v) = rest.trim().parse::<f32>() {
                target_duration = v.max(1.0);
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            if let Ok(v) = rest.trim().parse::<u64>() {
                media_sequence = v;
            }
        } else if line == "#EXT-X-ENDLIST" {
            end_list = true;
        } else if let Some(attrs) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = extract_quoted_attr(attrs, "URI") {
                current_map = Some(resolve_relative_url(base_url, &uri));
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            let (_, title_part) = rest.split_once(',').unwrap_or((rest, ""));
            let t = title_part.trim();
            pending_title = if t.is_empty() || t.eq_ignore_ascii_case("no desc") {
                None
            } else {
                Some(t.to_string())
            };
        } else if !line.starts_with('#') {
            let seq = media_sequence + idx;
            idx += 1;
            segments.push(HlsSegmentEntry {
                seq,
                url: resolve_relative_url(base_url, line),
                map_url: current_map.clone(),
                title: pending_title.take(),
            });
        }
    }

    HlsMediaPlaylist {
        target_duration,
        media_sequence,
        end_list,
        segments,
    }
}

/// Strip leading ID3v2 tag (commonly prepended to HLS `.aac`/`.mp3` segments) so Symphonia sees
/// raw ADTS/MP3 frames cleanly across segment boundaries.
pub fn strip_leading_id3v2(mut data: &[u8]) -> &[u8] {
    while data.len() >= 10 && &data[0..3] == b"ID3" {
        let size = (((data[6] as usize) & 0x7F) << 21)
            | (((data[7] as usize) & 0x7F) << 14)
            | (((data[8] as usize) & 0x7F) << 7)
            | ((data[9] as usize) & 0x7F);
        let total = 10 + size;
        if total >= data.len() {
            break;
        }
        data = &data[total..];
    }
    data
}

fn extract_quoted_attr(attrs: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = attrs.find(&needle)? + needle.len();
    let end = attrs[start..].find('"')? + start;
    Some(attrs[start..end].to_string())
}

fn extract_uint_attr(attrs: &str, key: &str) -> Option<u64> {
    let needle = format!("{key}=");
    let start = attrs.find(&needle)? + needle.len();
    let rest = &attrs[start..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u64>().ok()
}

/// Bounded blocking byte pipe for streaming continuous HLS segments (`.aac`, `.mp3`, `.ts`) into Symphonia.
pub struct BytePipe;

struct BytePipeInner {
    state: Mutex<PipeState>,
    can_read: Condvar,
    can_write: Condvar,
    capacity: usize,
}

struct PipeState {
    buf: VecDeque<u8>,
    closed: bool,
}

pub struct BytePipeReader {
    inner: Arc<BytePipeInner>,
    cancel: Arc<AtomicBool>,
    local_stop: Arc<AtomicBool>,
    bytes_counter: Option<Arc<AtomicU64>>,
}

pub struct BytePipeWriter {
    inner: Arc<BytePipeInner>,
    cancel: Arc<AtomicBool>,
    local_stop: Arc<AtomicBool>,
}

impl BytePipe {
    pub fn pair(
        capacity: usize,
        cancel: Arc<AtomicBool>,
        bytes_counter: Option<Arc<AtomicU64>>,
    ) -> (BytePipeWriter, BytePipeReader) {
        Self::pair_with_stop(
            capacity,
            cancel,
            Arc::new(AtomicBool::new(false)),
            bytes_counter,
        )
    }

    pub fn pair_with_stop(
        capacity: usize,
        cancel: Arc<AtomicBool>,
        local_stop: Arc<AtomicBool>,
        bytes_counter: Option<Arc<AtomicU64>>,
    ) -> (BytePipeWriter, BytePipeReader) {
        let inner = Arc::new(BytePipeInner {
            state: Mutex::new(PipeState {
                buf: VecDeque::with_capacity(capacity.min(256 * 1024)),
                closed: false,
            }),
            can_read: Condvar::new(),
            can_write: Condvar::new(),
            capacity,
        });
        (
            BytePipeWriter {
                inner: Arc::clone(&inner),
                cancel: Arc::clone(&cancel),
                local_stop: Arc::clone(&local_stop),
            },
            BytePipeReader {
                inner,
                cancel,
                local_stop,
                bytes_counter,
            },
        )
    }
}

impl BytePipeWriter {
    pub fn write_all_cancelable(&self, mut data: &[u8]) -> bool {
        let Ok(mut guard) = self.inner.state.lock() else {
            return false;
        };
        while !data.is_empty() {
            if is_stopped(&self.cancel, &self.local_stop) || guard.closed {
                return false;
            }
            let free = self.inner.capacity.saturating_sub(guard.buf.len());
            if free == 0 {
                let Ok((g, _)) = self
                    .inner
                    .can_write
                    .wait_timeout(guard, Duration::from_millis(100))
                else {
                    return false;
                };
                guard = g;
                continue;
            }
            let take = free.min(data.len());
            guard.buf.extend(&data[..take]);
            data = &data[take..];
            self.inner.can_read.notify_one();
        }
        true
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.inner.state.lock() {
            guard.closed = true;
            self.inner.can_read.notify_all();
            self.inner.can_write.notify_all();
        }
    }
}

impl Drop for BytePipeWriter {
    fn drop(&mut self) {
        self.close();
    }
}

impl Drop for BytePipeReader {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.state.lock() {
            guard.closed = true;
            self.inner.can_read.notify_all();
            self.inner.can_write.notify_all();
        }
    }
}

impl Read for BytePipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let Ok(mut guard) = self.inner.state.lock() else {
            return Err(io::Error::other("HLS byte pipe lock poisoned"));
        };
        loop {
            if is_stopped(&self.cancel, &self.local_stop) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled"));
            }
            if !guard.buf.is_empty() {
                let n = out.len().min(guard.buf.len());
                let (first, second) = guard.buf.as_slices();
                let first_copy = n.min(first.len());
                out[..first_copy].copy_from_slice(&first[..first_copy]);
                if first_copy < n {
                    let rem = n - first_copy;
                    out[first_copy..n].copy_from_slice(&second[..rem]);
                }
                guard.buf.drain(..n);
                self.inner.can_write.notify_one();
                if let Some(counter) = &self.bytes_counter {
                    counter.fetch_add(n as u64, Ordering::Relaxed);
                }
                return Ok(n);
            }
            if guard.closed {
                return Ok(0);
            }
            let Ok((g, _)) = self
                .inner
                .can_read
                .wait_timeout(guard, Duration::from_millis(100))
            else {
                return Err(io::Error::other("HLS byte pipe lock poisoned"));
            };
            guard = g;
        }
    }
}

pub struct ContinuousHlsFeed {
    pub reader: BytePipeReader,
    pub hint_ext: Option<String>,
    pub stop: Arc<AtomicBool>,
    pub feeder_handle: thread::JoinHandle<()>,
}

/// Resolve master -> media playlist and inspect the first available segment to determine
/// whether this HLS stream uses continuous ADTS/MP3/TS segments or fMP4 (`#EXT-X-MAP` / `.m4s`).
pub fn resolve_hls_media(
    agent: &ureq::Agent,
    initial_url: &str,
    initial_content: &str,
    cancel: &AtomicBool,
) -> Result<(String, HlsMediaPlaylist), String> {
    let mut url = initial_url.to_string();
    let mut content = initial_content.to_string();

    for _ in 0..3 {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".to_string());
        }
        if let Some(variant_url) = select_hls_variant(&content, &url) {
            (url, content) = fetch_playlist(agent, &variant_url)?;
        } else {
            break;
        }
    }

    let playlist = parse_hls_media_playlist(&content, &url);
    if playlist.segments.is_empty() {
        return Err(format!("HLS playlist contains no segments: {url}"));
    }
    Ok((url, playlist))
}

pub fn is_fmp4_playlist(playlist: &HlsMediaPlaylist) -> bool {
    playlist.segments.iter().any(|s| {
        if s.map_url.is_some() {
            return true;
        }
        let path = s
            .url
            .split('?')
            .next()
            .unwrap_or(&s.url)
            .to_ascii_lowercase();
        path.ends_with(".m4s") || path.ends_with(".mp4") || path.ends_with(".m4a")
    })
}

/// Start a background feeder thread for continuous HLS segments (`.aac`, `.mp3`, `.ts`).
pub fn start_continuous_hls_feeder<F>(
    agent: ureq::Agent,
    media_url: String,
    initial_playlist: HlsMediaPlaylist,
    cancel: Arc<AtomicBool>,
    bytes_counter: Arc<AtomicU64>,
    mut on_title: F,
) -> ContinuousHlsFeed
where
    F: FnMut(String) + Send + 'static,
{
    let first_url_lower = initial_playlist
        .segments
        .first()
        .map(|s| {
            s.url
                .split('?')
                .next()
                .unwrap_or(&s.url)
                .to_ascii_lowercase()
        })
        .unwrap_or_default();

    let hint_ext = if first_url_lower.ends_with(".mp3") {
        Some("mp3".to_string())
    } else if first_url_lower.ends_with(".aac") {
        Some("aac".to_string())
    } else {
        // .ts could carry AAC or MP3; default hint aac after TS demux or let Symphonia probe
        None
    };

    let stop = Arc::new(AtomicBool::new(false));
    let (writer, reader) = BytePipe::pair_with_stop(
        512 * 1024,
        Arc::clone(&cancel),
        Arc::clone(&stop),
        Some(bytes_counter),
    );
    let stop_thread = Arc::clone(&stop);

    let feeder_handle = thread::spawn(move || {
        let mut ts_demux = MpegTsAudioDemuxer::new();
        let mut last_seq: Option<u64> = None;
        let mut first_fetch = true;
        let mut playlist = initial_playlist;
        let mut last_title = String::new();
        let mut demux_out = Vec::with_capacity(64 * 1024);
        let mut consecutive_fetch_errors = 0_u32;
        let mut consecutive_seg_errors = 0_u32;
        let mut consecutive_empty_polls = 0_u32;

        while !is_stopped(&cancel, &stop_thread) {
            if !first_fetch {
                match fetch_playlist(&agent, &media_url) {
                    Ok((base, txt)) => {
                        consecutive_fetch_errors = 0;
                        playlist = parse_hls_media_playlist(&txt, &base);
                    }
                    Err(_) => {
                        consecutive_fetch_errors += 1;
                        if consecutive_fetch_errors >= 5 {
                            break;
                        }
                        sleep_cancelable_either(Duration::from_millis(1200), &cancel, &stop_thread);
                        continue;
                    }
                }
            }
            first_fetch = false;

            let start_idx = compute_live_edge_start_idx(&playlist, &mut last_seq);

            let mut downloaded_any = false;
            for seg in playlist.segments.iter().skip(start_idx) {
                if is_stopped(&cancel, &stop_thread) {
                    break;
                }
                if let Some(prev) = last_seq {
                    if seg.seq <= prev {
                        continue;
                    }
                }

                if let Ok(bytes) = fetch_bytes(&agent, &seg.url) {
                    if is_stopped(&cancel, &stop_thread) {
                        break;
                    }
                    if let Some(t) = &seg.title {
                        if !t.is_empty() && *t != last_title {
                            last_title = t.clone();
                            on_title(t.clone());
                        }
                    }

                    downloaded_any = true;
                    consecutive_seg_errors = 0;
                    last_seq = Some(seg.seq);

                    let path_lower = seg
                        .url
                        .split('?')
                        .next()
                        .unwrap_or(&seg.url)
                        .to_ascii_lowercase();
                    let is_ts = path_lower.ends_with(".ts") || looks_like_mpegts(&bytes);

                    let payload: &[u8] = if is_ts {
                        demux_out.clear();
                        ts_demux.push(&bytes, &mut demux_out);
                        &demux_out
                    } else {
                        strip_leading_id3v2(&bytes)
                    };

                    if !payload.is_empty() && !writer.write_all_cancelable(payload) {
                        writer.close();
                        return;
                    }
                } else {
                    last_seq = Some(seg.seq);
                    consecutive_seg_errors += 1;
                    if consecutive_seg_errors >= 5 {
                        writer.close();
                        return;
                    }
                }
            }

            if playlist.end_list {
                break;
            }

            if downloaded_any {
                consecutive_empty_polls = 0;
            } else {
                consecutive_empty_polls += 1;
                if consecutive_empty_polls >= 6 {
                    break;
                }
            }

            let wait_ms = if downloaded_any {
                ((playlist.target_duration * 0.45) * 1000.0) as u64
            } else {
                ((playlist.target_duration * 0.35) * 1000.0) as u64
            }
            .clamp(500, 4000);
            sleep_cancelable_either(Duration::from_millis(wait_ms), &cancel, &stop_thread);
        }

        writer.close();
    });

    ContinuousHlsFeed {
        reader,
        hint_ext,
        stop,
        feeder_handle,
    }
}

/// Drive an fMP4 (`#EXT-X-MAP` / `.m4s`) HLS playlist by yielding `(init + segment)` byte buffers
/// sequentially to `on_chunk`.
pub fn run_fmp4_hls_loop<F, T>(
    agent: &ureq::Agent,
    media_url: &str,
    initial_playlist: HlsMediaPlaylist,
    cancel: &AtomicBool,
    bytes_counter: &AtomicU64,
    mut on_title: T,
    mut on_chunk: F,
) -> Result<(), String>
where
    F: FnMut(Vec<u8>) -> Result<(), String>,
    T: FnMut(String),
{
    let mut playlist = initial_playlist;
    let mut first_fetch = true;
    let mut last_seq: Option<u64> = None;
    let mut cached_map_url: Option<String> = None;
    let mut cached_map_bytes: Vec<u8> = Vec::new();
    let mut last_title = String::new();
    let mut consecutive_empty_polls = 0_u32;

    while !cancel.load(Ordering::Relaxed) {
        if !first_fetch {
            let (base, txt) = fetch_playlist(agent, media_url)?;
            playlist = parse_hls_media_playlist(&txt, &base);
        }
        first_fetch = false;

        let start_idx = compute_live_edge_start_idx(&playlist, &mut last_seq);

        let mut downloaded_any = false;
        for seg in playlist.segments.iter().skip(start_idx) {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            if let Some(prev) = last_seq {
                if seg.seq <= prev {
                    continue;
                }
            }
            if let Some(map_url) = &seg.map_url {
                if cached_map_url.as_ref() != Some(map_url) {
                    cached_map_bytes = fetch_bytes(agent, map_url)?;
                    cached_map_url = Some(map_url.clone());
                }
            }

            let seg_bytes = fetch_bytes(agent, &seg.url)?;
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if let Some(t) = &seg.title {
                if !t.is_empty() && *t != last_title {
                    last_title = t.clone();
                    on_title(t.clone());
                }
            }

            downloaded_any = true;
            bytes_counter.fetch_add(seg_bytes.len() as u64, Ordering::Relaxed);
            last_seq = Some(seg.seq);

            let mut combined = Vec::with_capacity(cached_map_bytes.len() + seg_bytes.len());
            combined.extend_from_slice(&cached_map_bytes);
            combined.extend_from_slice(&seg_bytes);
            on_chunk(combined)?;
        }

        if playlist.end_list {
            break;
        }
        if downloaded_any {
            consecutive_empty_polls = 0;
        } else {
            consecutive_empty_polls += 1;
            if consecutive_empty_polls >= 6 {
                return Err("HLS playlist stalled".to_string());
            }
        }
        let wait_ms = ((playlist.target_duration * 0.45) * 1000.0) as u64;
        sleep_cancelable(Duration::from_millis(wait_ms.clamp(500, 4000)), cancel);
    }

    Ok(())
}

pub fn fetch_text(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    fetch_playlist(agent, url).map(|(_, body)| body)
}

fn fetch_playlist(agent: &ureq::Agent, url: &str) -> Result<(String, String), String> {
    let resp = agent
        .get(url)
        .set("User-Agent", "AsciiRadio/1.0")
        .set("Accept", "*/*")
        .call()
        .map_err(|e| format!("HTTP GET failed ({url}): {e}"))?;
    let base = resp.get_url().to_owned();
    let mut s = String::new();
    resp.into_reader()
        .take(1024 * 1024)
        .read_to_string(&mut s)
        .map_err(|e| format!("Failed reading text ({url}): {e}"))?;
    Ok((base, s))
}

pub fn fetch_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let resp = agent
        .get(url)
        .set("User-Agent", "AsciiRadio/1.0")
        .set("Accept", "*/*")
        .call()
        .map_err(|e| format!("HTTP GET failed ({url}): {e}"))?;
    let mut buf = Vec::with_capacity(32 * 1024);
    resp.into_reader()
        .take(8 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed reading segment ({url}): {e}"))?;
    Ok(buf)
}

fn compute_live_edge_start_idx(playlist: &HlsMediaPlaylist, last_seq: &mut Option<u64>) -> usize {
    if let Some(prev) = *last_seq {
        if playlist.segments.last().is_some_and(|s| s.seq < prev) {
            *last_seq = None;
        }
    }
    if let Some(prev) = *last_seq {
        let newer_count = playlist.segments.iter().filter(|s| s.seq > prev).count();
        if newer_count > 3 {
            playlist.segments.len().saturating_sub(2)
        } else {
            0
        }
    } else {
        playlist.segments.len().saturating_sub(2)
    }
}

#[inline]
fn is_stopped(cancel: &AtomicBool, stop: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed)
}

fn sleep_cancelable_either(dur: Duration, cancel: &AtomicBool, stop: &AtomicBool) {
    let mut elapsed = Duration::ZERO;
    let step = Duration::from_millis(80);
    while elapsed < dur && !is_stopped(cancel, stop) {
        let s = step.min(dur - elapsed);
        thread::sleep(s);
        elapsed += s;
    }
}

pub fn sleep_cancelable(dur: Duration, cancel: &AtomicBool) {
    let mut elapsed = Duration::ZERO;
    let step = Duration::from_millis(80);
    while elapsed < dur && !cancel.load(Ordering::Relaxed) {
        let s = step.min(dur - elapsed);
        thread::sleep(s);
        elapsed += s;
    }
}
