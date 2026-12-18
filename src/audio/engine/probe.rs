use super::*;

/// Connect to a stream URL, resolve playlists/HLS/ICY, probe with Symphonia, and decode a few frames
/// to verify end-to-end playability (used by `--probe` and `--check-stations`).
pub fn probe_stream_url(url: &str) -> Result<ProbeResult, String> {
    let agent = build_http_agent();
    let cancel = Arc::new(AtomicBool::new(false));
    let resolved = resolve_stream_source(&agent, url)?;

    match resolved {
        ResolvedSource::DirectStream {
            url: stream_url,
            title_hint,
        } => {
            let icy = open_icy_stream(&agent, &stream_url, &cancel)?;
            let hint = hint_from_mime_and_url(icy.headers.content_type.as_deref(), &icy.final_url);
            let title = Arc::new(Mutex::new(title_hint));
            let found = Arc::clone(&title);
            let demux = IcyDemuxReader::new(
                icy.reader,
                icy.headers.metaint,
                Arc::clone(&cancel),
                None,
                move |t| {
                    *found.lock().unwrap() = Some(t);
                },
            );
            let aligned = SyncAlignReader::new(demux);
            let (codec, sr, ch) = probe_and_decode_frames(Box::new(aligned), hint)?;
            let found_title = title.lock().unwrap().take();
            Ok(ProbeResult {
                codec,
                sample_rate: sr,
                channels: ch,
                icy_name: icy.headers.name,
                track_title: found_title,
                bitrate_kbps: icy.headers.bitrate_kbps,
                protocol: if icy.headers.metaint.is_some() {
                    "ICY".to_string()
                } else {
                    "HTTP".to_string()
                },
            })
        }
        ResolvedSource::HlsPlaylist {
            url: hls_url,
            content,
        } => {
            let (_, playlist) = resolve_hls_media(&agent, &hls_url, &content, &cancel)?;
            // The oldest segment in a sliding live window may have expired.
            let mut last_error = None;
            for seg in playlist.segments.iter().take(3) {
                match crate::audio::hls::fetch_bytes(&agent, &seg.url) {
                    Ok(bytes) => {
                        return probe_segment(&agent, seg, bytes, is_fmp4_playlist(&playlist))
                    }
                    Err(err) => last_error = Some(err),
                }
            }
            Err(last_error.unwrap_or_else(|| "HLS playlist has no segments".into()))
        }
    }
}

fn probe_segment(
    agent: &ureq::Agent,
    seg: &crate::audio::hls::HlsSegmentEntry,
    tx_bytes: Vec<u8>,
    fmp4: bool,
) -> Result<ProbeResult, String> {
    let mut hint = Hint::new();
    let (reader, protocol): (Box<dyn Read + Send>, _) = if fmp4 {
        let mut combined = Vec::new();
        if let Some(map_url) = &seg.map_url {
            combined = crate::audio::hls::fetch_bytes(agent, map_url)?;
        }
        combined.extend_from_slice(&tx_bytes);
        hint.with_extension("mp4");
        (Box::new(Cursor::new(combined)), "HLS-fMP4")
    } else {
        let path_lower = seg
            .url
            .split('?')
            .next()
            .unwrap_or(&seg.url)
            .to_ascii_lowercase();
        let is_ts =
            path_lower.ends_with(".ts") || crate::audio::mpegts::looks_like_mpegts(&tx_bytes);
        let clean = if is_ts {
            let mut demux = crate::audio::mpegts::MpegTsAudioDemuxer::new();
            let mut out = Vec::new();
            demux.push(&tx_bytes, &mut out);
            out
        } else {
            crate::audio::hls::strip_leading_id3v2(&tx_bytes).to_vec()
        };
        if path_lower.ends_with(".mp3") {
            hint.with_extension("mp3");
        } else if path_lower.ends_with(".aac") {
            hint.with_extension("aac");
        }
        (
            Box::new(SyncAlignReader::new(Cursor::new(clean))),
            if is_ts { "HLS-TS" } else { "HLS" },
        )
    };
    let (codec, sample_rate, channels) = probe_and_decode_frames(reader, hint)?;
    Ok(ProbeResult {
        codec,
        sample_rate,
        channels,
        icy_name: None,
        track_title: seg.title.clone(),
        bitrate_kbps: None,
        protocol: protocol.into(),
    })
}

fn probe_and_decode_frames(
    reader: Box<dyn Read + Send>,
    hint: Hint,
) -> Result<(String, u32, u16), String> {
    let shared = SharedPreloadReader::new(reader, 24 * 1024);

    let mss = MediaSourceStream::new(
        Box::new(ReadOnlySource::new(shared.clone())),
        Default::default(),
    );
    let probed = match crate::audio::aac::get_probe_registry().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) {
        Ok(p) => {
            shared.finish_recording();
            p
        }
        Err(first_err) => {
            shared.rewind_preload();
            let mss_retry = MediaSourceStream::new(
                Box::new(ReadOnlySource::new(shared.clone())),
                Default::default(),
            );
            let p = crate::audio::aac::get_probe_registry()
                .format(
                    &Hint::new(),
                    mss_retry,
                    &FormatOptions::default(),
                    &MetadataOptions::default(),
                )
                .map_err(|second_err| format!("Probe failed ({first_err} / {second_err})"))?;
            shared.finish_recording();
            p
        }
    };

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No audio track".to_string())?
        .clone();

    let core_sr = track.codec_params.sample_rate.unwrap_or(0);
    let mut actual_sr = if core_sr > 0 { core_sr } else { 44_100 };
    let mut actual_ch = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);

    let mut decoder = crate::audio::aac::get_codec_registry()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Decoder error: {e}"))?;

    // Decode at least 3 non-empty frames so FDK-AAC implicit SBR/PS detection settles
    let mut decoded_frames = 0_usize;
    for _ in 0..12 {
        match format.next_packet() {
            Ok(pkt) if pkt.track_id() == track.id => {
                if let Ok(decoded) = decoder.decode(&pkt) {
                    if decoded.frames() > 0 {
                        let spec = *decoded.spec();
                        actual_sr = spec.rate;
                        actual_ch = spec.channels.count() as u16;
                        decoded_frames += 1;
                        if decoded_frames >= 3 {
                            break;
                        }
                    }
                }
            }
            Ok(_) => continue,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
            }
            Err(e) => {
                if decoded_frames > 0 {
                    break;
                }
                return Err(format!("Packet read error: {e}"));
            }
        }
    }

    if decoded_frames == 0 {
        return Err(format!(
            "No non-empty audio frames decoded after 12 packets (detected {})",
            codec_label(track.codec_params.codec)
        ));
    }
    let codec = effective_codec_label(track.codec_params.codec, core_sr, actual_sr, "");
    Ok((codec, actual_sr, actual_ch))
}
