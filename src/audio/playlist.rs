use std::io::Read;

const PLAYLIST_LIMIT: usize = 512 * 1024;
const HLS_LIMIT: usize = 1024 * 1024;
pub(super) const SEGMENT_LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn read_limited(reader: impl Read, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(32 * 1024);
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("Response exceeds {limit} byte limit"),
        ));
    }
    Ok(bytes)
}

pub(super) fn read_playlist(reader: impl Read) -> Result<String, String> {
    // A generic M3U URL can also serve HLS. Classify by content.
    let bytes =
        read_limited(reader, HLS_LIMIT).map_err(|e| format!("Playlist read failed: {e}"))?;
    let body = String::from_utf8(bytes).map_err(|e| format!("Invalid playlist: {e}"))?;
    if body.len() > PLAYLIST_LIMIT && !is_hls_content(&body) {
        return Err(format!("Playlist exceeds {PLAYLIST_LIMIT} byte limit"));
    }
    Ok(body)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSource {
    DirectStream {
        url: String,
        title_hint: Option<String>,
    },
    HlsPlaylist {
        url: String,
        content: String,
    },
}

pub fn looks_like_playlist_url(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".m3u8")
        || path.ends_with(".m3u")
        || path.ends_with(".pls")
        || path.ends_with(".xspf")
}

/// Resolve `.pls`, `.m3u`, `.m3u8`, and `.xspf` URLs (up to 3 nested playlist hops).
/// Non-playlist URLs are returned immediately as `DirectStream` without an extra HTTP roundtrip.
pub fn resolve_stream_source(agent: &ureq::Agent, url: &str) -> Result<ResolvedSource, String> {
    let mut current_url = url.trim().to_string();
    let mut title_hint: Option<String> = None;

    for _depth in 0..3 {
        if !looks_like_playlist_url(&current_url) {
            return Ok(ResolvedSource::DirectStream {
                url: current_url,
                title_hint,
            });
        }

        let resp = agent
            .get(&current_url)
            .set("User-Agent", "AsciiRadio/1.0")
            .set("Accept", "*/*")
            .call()
            .map_err(|e| format!("Playlist fetch failed ({current_url}): {e}"))?;

        let final_url = resp.get_url().to_string();
        let content_type = resp
            .header("content-type")
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();

        // Some playlist MIME types also use the audio/ prefix.
        let playlist_mime = matches!(
            content_type.as_str(),
            "audio/x-scpls"
                | "audio/scpls"
                | "audio/x-pls"
                | "audio/pls"
                | "audio/mpegurl"
                | "audio/x-mpegurl"
                | "audio/m3u8"
                | "audio/m3u"
                | "audio/x-m3u"
                | "audio/x-m3u8"
                | "audio/x-xspf+xml"
        );
        if content_type.starts_with("audio/") && !playlist_mime {
            return Ok(ResolvedSource::DirectStream {
                url: final_url,
                title_hint,
            });
        }

        let body = read_playlist(resp.into_reader())?;

        let path_lower = final_url
            .split('?')
            .next()
            .unwrap_or(&final_url)
            .to_ascii_lowercase();

        if is_hls_content(&body) {
            return Ok(ResolvedSource::HlsPlaylist {
                url: final_url,
                content: body,
            });
        } else if path_lower.ends_with(".pls")
            || body
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("[playlist]")
        {
            let (next_url, pls_title) = parse_pls(&body, &final_url)
                .ok_or_else(|| format!("No playable entry found in PLS playlist: {final_url}"))?;
            if title_hint.is_none() {
                title_hint = pls_title;
            }
            current_url = next_url;
        } else if path_lower.ends_with(".xspf") || body.contains("<playlist") {
            let (next_url, xspf_title) = parse_xspf(&body, &final_url)
                .ok_or_else(|| format!("No playable entry found in XSPF playlist: {final_url}"))?;
            if title_hint.is_none() {
                title_hint = xspf_title;
            }
            current_url = next_url;
        } else {
            let (next_url, m3u_title) = parse_plain_m3u(&body, &final_url)
                .ok_or_else(|| format!("No playable entry found in M3U playlist: {final_url}"))?;
            if title_hint.is_none() {
                title_hint = m3u_title;
            }
            current_url = next_url;
        }
    }

    Ok(ResolvedSource::DirectStream {
        url: current_url,
        title_hint,
    })
}

pub fn is_hls_content(body: &str) -> bool {
    body.lines()
        .any(|line| line.trim_start().starts_with("#EXT-X-"))
}

pub fn parse_pls(body: &str, base_url: &str) -> Option<(String, Option<String>)> {
    let mut file1: Option<String> = None;
    let mut title1: Option<String> = None;
    let mut any_file: Option<String> = None;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "file1" && !val.is_empty() {
                file1 = Some(resolve_relative_url(base_url, val));
            } else if key == "title1" && !val.is_empty() {
                title1 = Some(val.to_string());
            } else if key.starts_with("file") && !val.is_empty() && any_file.is_none() {
                any_file = Some(resolve_relative_url(base_url, val));
            }
        }
    }

    file1.or(any_file).map(|u| (u, title1))
}

pub fn parse_plain_m3u(body: &str, base_url: &str) -> Option<(String, Option<String>)> {
    let mut pending_title: Option<String> = None;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            if let Some((_, title)) = rest.split_once(',') {
                let t = title.trim();
                if !t.is_empty() {
                    pending_title = Some(t.to_string());
                }
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        return Some((resolve_relative_url(base_url, line), pending_title));
    }
    None
}

pub fn parse_xspf(body: &str, base_url: &str) -> Option<(String, Option<String>)> {
    let title = extract_xml_tag(body, "title");
    let loc = extract_xml_tag(body, "location")?;
    Some((resolve_relative_url(base_url, &loc), title))
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let val = xml[start..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

/// Resolve a relative URL against a base HTTP(S) URL.
pub fn resolve_relative_url(base: &str, relative: &str) -> String {
    let rel = relative.trim();
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }

    // Split scheme + authority from base
    let (scheme, rest) = if let Some(r) = base.strip_prefix("https://") {
        ("https:", r)
    } else if let Some(r) = base.strip_prefix("http://") {
        ("http:", r)
    } else {
        return rel.to_string();
    };

    if rel.starts_with("//") {
        return format!("{scheme}{rel}");
    }

    let authority = rest.split('/').next().unwrap_or("");
    let origin = format!("{scheme}//{authority}");

    if rel.starts_with('/') {
        return format!("{origin}{rel}");
    }

    let base_no_query = base.split('?').next().unwrap_or(base);
    let dir = match base_no_query.rfind('/') {
        Some(idx) if idx >= origin.len() => &base_no_query[..=idx],
        _ => return format!("{origin}/{rel}"),
    };

    format!("{dir}{rel}")
}
