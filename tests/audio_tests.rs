use ascii_radio::audio::aac::{
    build_audio_specific_config, get_codec_registry, get_probe_registry,
};
use ascii_radio::audio::analyzer::{AudioAnalyzer, FFT_SIZE};
use ascii_radio::audio::engine::{PlaybackState, PlayerEvent, PlayerHandle};
use ascii_radio::audio::eq::{EqConfig, EqPreset, GraphicEq, EQ_BAND_COUNT, EQ_MAX_DB, EQ_MIN_DB};
use ascii_radio::audio::hls::{
    parse_hls_media_playlist, select_hls_variant, strip_leading_id3v2, BytePipe,
};
use ascii_radio::audio::icy::{open_icy_stream, IcyDemuxReader};
use ascii_radio::audio::mpegts::MpegTsAudioDemuxer;
use ascii_radio::audio::output::{
    perceptual_gain, soft_limit, AudioOutput, AudioRing, OutputWatchdog, PeakLimiter,
    RecoveryAction, VisRing,
};
use ascii_radio::audio::playlist::{
    is_hls_content, parse_plain_m3u, parse_pls, parse_xspf, resolve_relative_url,
};
use ascii_radio::audio::resampler::SincResampler;
use ascii_radio::stations::Station;
use std::f32::consts::PI;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[test]
fn test_fft_sine_detection_and_decay() {
    let sample_rate = 44_100;
    let mut analyzer = AudioAnalyzer::new(sample_rate);

    // Generate 1 kHz stereo sine wave
    let freq = 1000.0_f32;
    let mut stereo = vec![0.0_f32; FFT_SIZE * 2];
    for i in 0..FFT_SIZE {
        let s = 0.7 * (2.0 * PI * freq * i as f32 / sample_rate as f32).sin();
        stereo[i * 2] = s;
        stereo[i * 2 + 1] = s;
    }

    for _ in 0..10 {
        analyzer.process_stereo_slice(&stereo, true, 24, 0.033);
    }

    assert!(analyzer.vu_left > 0.6);
    assert!(analyzer.vu_right > 0.6);
    // Mid-band around 1 kHz should have higher energy than lowest bass bar
    let max_idx = analyzer.bars[..24]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
        .map(|(idx, _)| idx)
        .unwrap();
    assert!((8..=16).contains(&max_idx), "unexpected peak bar {max_idx}");

    // Decay to idle
    let ring = Mutex::new(VisRing::new(2048));
    for _ in 0..80 {
        analyzer.update(&ring, false, true, 24, 0.05);
    }
    assert!(analyzer.is_idle());
}

#[test]
fn test_strip_id3v2_and_parse_playlist() {
    let mut buf = Vec::new();
    // Two consecutive ID3v2 headers (as seen in Revma HLS AAC segments)
    buf.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x0A");
    buf.extend_from_slice(&[0u8; 10]);
    buf.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x05");
    buf.extend_from_slice(&[1u8; 5]);
    buf.extend_from_slice(b"\xFF\xF9\x5C\x80");
    assert_eq!(strip_leading_id3v2(&buf), b"\xFF\xF9\x5C\x80");

    let master = "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS=\"mp4a.40.2\"\n\
aac_128/playlist.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.2\"\n\
aac_64/playlist.m3u8\n";
    let chosen = select_hls_variant(master, "https://radio.example.com/master.m3u8").unwrap();
    assert_eq!(chosen, "https://radio.example.com/aac_128/playlist.m3u8");

    let media = "#EXTM3U\n\
#EXT-X-TARGETDURATION:6\n\
#EXT-X-MEDIA-SEQUENCE:42\n\
#EXTINF:6.0,Artist - Song\n\
seg42.aac\n\
#EXTINF:6.0,\n\
seg43.aac\n";
    let pl = parse_hls_media_playlist(media, "https://radio.example.com/aac_128/playlist.m3u8");
    assert_eq!(pl.media_sequence, 42);
    assert_eq!(pl.segments.len(), 2);
    assert_eq!(pl.segments[0].seq, 42);
    assert_eq!(pl.segments[0].title.as_deref(), Some("Artist - Song"));
    assert_eq!(pl.segments[1].seq, 43);
    assert_eq!(
        pl.segments[1].url,
        "https://radio.example.com/aac_128/seg43.aac"
    );
}

#[test]
fn test_icy_demux_stripping_and_title() {
    let audio_part1 = b"AUDIO123";
    let audio_part2 = b"4567890!";
    let mut meta = b"StreamTitle='Artist - Song Name';StreamUrl='';".to_vec();
    while !meta.len().is_multiple_of(16) {
        meta.push(0);
    }
    let len_byte = (meta.len() / 16) as u8;

    let mut raw = Vec::new();
    raw.extend_from_slice(audio_part1);
    raw.push(len_byte);
    raw.extend_from_slice(&meta);
    raw.extend_from_slice(audio_part2);

    let cancel = Arc::new(AtomicBool::new(false));
    let mut titles = Vec::new();
    let mut reader = IcyDemuxReader::new(Cursor::new(raw), Some(8), cancel, None, |t| {
        titles.push(t);
    });

    let mut out = Vec::new();
    reader.read_to_end(&mut out).unwrap();

    assert_eq!(out, b"AUDIO1234567890!");
    assert_eq!(titles, vec!["Artist - Song Name".to_string()]);
}

#[test]
fn test_mpegts_pat_pmt_pes_audio_extraction() {
    // Build PAT packet (PID 0) pointing program 1 -> PMT PID 0x0100
    let mut pat = [0xFF_u8; 188];
    pat[0] = 0x47;
    pat[1] = 0x40; // PUSI=1, PID=0
    pat[2] = 0x00;
    pat[3] = 0x10; // payload only
    pat[4] = 0x00; // pointer field
    pat[5] = 0x00; // table_id = 0 (PAT)
    pat[6] = 0xB0;
    pat[7] = 13; // section_length = 13 (5 bytes header + 4 bytes entry + 4 bytes CRC)
    pat[8..13].copy_from_slice(&[0x00, 0x01, 0xC1, 0x00, 0x00]);
    pat[13] = 0x00;
    pat[14] = 0x01; // program_number = 1
    pat[15] = 0xE1; // reserved + PID high (0x01)
    pat[16] = 0x00; // PID low (0x00) -> 0x0100

    // Build PMT packet (PID 0x0100) pointing ADTS AAC (0x0F) -> ES PID 0x0101
    let mut pmt = [0xFF_u8; 188];
    pmt[0] = 0x47;
    pmt[1] = 0x41; // PUSI=1, PID=0x0100
    pmt[2] = 0x00;
    pmt[3] = 0x10;
    pmt[4] = 0x00; // pointer
    pmt[5] = 0x02; // table_id = 2 (PMT)
    pmt[6] = 0xB0;
    pmt[7] = 18; // section_length = 18
    pmt[8..15].copy_from_slice(&[0x00, 0x01, 0xC1, 0x00, 0x00, 0xE1, 0x01]);
    pmt[15] = 0xF0;
    pmt[16] = 0x00; // program_info_length = 0
    pmt[17] = 0x0F; // ADTS AAC stream_type
    pmt[18] = 0xE1;
    pmt[19] = 0x01; // ES PID = 0x0101
    pmt[20] = 0xF0;
    pmt[21] = 0x00; // ES_info_length = 0

    // Build PES audio packet (PID 0x0101)
    let mut pes = [0x00_u8; 188];
    pes[0] = 0x47;
    pes[1] = 0x41;
    pes[2] = 0x01; // PUSI=1, PID=0x0101
    pes[3] = 0x10;
    pes[4] = 0x00;
    pes[5] = 0x00;
    pes[6] = 0x01; // PES start code
    pes[7] = 0xC0; // audio stream id
    pes[8] = 0x00;
    pes[9] = 0x00;
    pes[10] = 0x80;
    pes[11] = 0x00;
    pes[12] = 0x00; // header_data_length = 0
    let adts_payload = b"\xFF\xF1\x50\x80\x02\x1F\xFC_ADTS_AUDIO";
    pes[13..13 + adts_payload.len()].copy_from_slice(adts_payload);

    let mut input = Vec::new();
    input.extend_from_slice(&pat);
    input.extend_from_slice(&pmt);
    input.extend_from_slice(&pes);

    let mut demux = MpegTsAudioDemuxer::new();
    let mut out = Vec::new();
    demux.push(&input, &mut out);

    assert!(out.starts_with(adts_payload));
}

#[test]
fn test_pls_m3u_xspf_and_relative_urls() {
    let pls = "[playlist]\nNumberOfEntries=1\nFile1=https://ice1.somafm.com/groovesalad-128-mp3\nTitle1=SomaFM Groove Salad\n";
    let (u, t) = parse_pls(pls, "https://somafm.com/groovesalad.pls").unwrap();
    assert_eq!(u, "https://ice1.somafm.com/groovesalad-128-mp3");
    assert_eq!(t.as_deref(), Some("SomaFM Groove Salad"));

    let m3u = "#EXTM3U\n#EXTINF:-1,Nightride FM\n/nightride.mp3\n";
    let (u, t) = parse_plain_m3u(m3u, "https://stream.nightride.fm/list.m3u").unwrap();
    assert_eq!(u, "https://stream.nightride.fm/nightride.mp3");
    assert_eq!(t.as_deref(), Some("Nightride FM"));

    let hls = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:6\n#EXTINF:6.0,\nseg0.aac\n";
    assert!(is_hls_content(hls));
    assert!(!is_hls_content(m3u));

    let xspf = "<playlist><trackList><track><title>Cool Radio</title><location>live/stream.aac</location></track></trackList></playlist>";
    let (u, t) = parse_xspf(xspf, "https://example.org/radio/list.xspf").unwrap();
    assert_eq!(u, "https://example.org/radio/live/stream.aac");
    assert_eq!(t.as_deref(), Some("Cool Radio"));

    assert_eq!(
        resolve_relative_url(
            "https://a.example.com/hls/master.m3u8?k=1",
            "//cdn.example.com/v1.m3u8"
        ),
        "https://cdn.example.com/v1.m3u8"
    );
}

#[test]
fn test_sinc_resampler_passthrough_and_44100_to_48000() {
    // 1. Bit-exact passthrough when sample rate & channels match
    let mut passthrough = SincResampler::new(48_000);
    let src: Vec<f32> = (0..128).map(|i| ((i as f32 * 0.13).sin()) * 0.8).collect();
    let out = passthrough.convert_to_stereo(&src, 48_000, 2);
    assert_eq!(out, src.as_slice());

    // 2. High-SNR multi-chunk resampling 44.1 kHz -> 48 kHz
    let in_rate = 44_100u32;
    let out_rate = 48_000u32;
    let freq = 1000.0_f64;
    let mut resampler = SincResampler::new(out_rate);

    let total_in_frames = 8820usize; // 200 ms
    let mut in_stereo = Vec::with_capacity(total_in_frames * 2);
    for i in 0..total_in_frames {
        let s =
            (0.75 * (2.0 * std::f64::consts::PI * freq * i as f64 / in_rate as f64).sin()) as f32;
        in_stereo.push(s);
        in_stereo.push(-s);
    }

    // Feed in multiple packets (like MP3/AAC frames) to test boundary continuity
    let mut out_all = Vec::new();
    for chunk in in_stereo.chunks(1152 * 2) {
        let y = resampler.convert_to_stereo(chunk, in_rate, 2);
        out_all.extend_from_slice(y);
    }

    // Skip initial filter warm-up (32 frames) and measure SNR over an exact integer number of 1 kHz cycles
    let out_frames = out_all.len() / 2;
    assert!(out_frames > 4000);
    let start = 48usize;
    let period = (out_rate as usize) / (freq as usize);
    let cycles = (out_frames - 48 - start) / period;
    let end = start + cycles * period;
    let n = (end - start) as f64;
    let w = 2.0 * std::f64::consts::PI * freq / out_rate as f64;

    let mut c_sum = 0.0_f64;
    let mut s_sum = 0.0_f64;
    for k in start..end {
        let x = out_all[k * 2] as f64;
        let phase = w * k as f64;
        c_sum += x * phase.cos();
        s_sum += x * phase.sin();
    }
    let a_cos = 2.0 * c_sum / n;
    let a_sin = 2.0 * s_sum / n;

    let mut sig_pow = 0.0_f64;
    let mut err_pow = 0.0_f64;
    for k in start..end {
        let x = out_all[k * 2] as f64;
        let r = out_all[k * 2 + 1] as f64;
        assert!((x + r).abs() < 1e-4, "L/R symmetry mismatch");
        let phase = w * k as f64;
        let ref_s = a_cos * phase.cos() + a_sin * phase.sin();
        sig_pow += ref_s * ref_s;
        let diff = x - ref_s;
        err_pow += diff * diff;
    }

    let snr_db = 10.0 * (sig_pow / err_pow.max(1e-18)).log10();
    assert!(snr_db > 85.0, "Resampler SNR too low: {snr_db:.2} dB");
}

#[test]
fn test_sinc_resampler_downsampling_antialias() {
    // Downsample 48 kHz -> 24 kHz (Nyquist = 12 kHz) with a 18 kHz tone (must be attenuated)
    let in_rate = 48_000u32;
    let out_rate = 24_000u32;
    let mut resampler = SincResampler::new(out_rate);

    let in_frames = 2400usize;
    let mut in_stereo = Vec::with_capacity(in_frames * 2);
    for i in 0..in_frames {
        let s = (0.8 * (2.0 * std::f64::consts::PI * 18_000.0 * i as f64 / in_rate as f64).sin())
            as f32;
        in_stereo.push(s);
        in_stereo.push(s);
    }

    let out = resampler.convert_to_stereo(&in_stereo, in_rate, 2);
    let out_frames = out.len() / 2;
    let peak = out[48..(out_frames - 48) * 2]
        .iter()
        .fold(0.0_f32, |m, &v| m.max(v.abs()));
    assert!(
        peak < 0.03,
        "Anti-aliasing failed: residual peak {peak} too high"
    );
}

#[test]
fn test_soft_limit_transparent_and_bounded() {
    for &x in &[-0.95_f32, -0.5, 0.0, 0.5, 0.96] {
        assert_eq!(soft_limit(x), x);
    }
    for &x in &[-2.5_f32, -1.2, 1.05, 1.5, 3.0] {
        let y = soft_limit(x);
        assert!(y.abs() < 1.0, "soft_limit({x}) = {y} exceeded 1.0");
        assert!(y.abs() > 0.96);
    }
}

#[test]
fn test_perceptual_gain_curve() {
    assert_eq!(perceptual_gain(0.0), 0.0);
    assert!((perceptual_gain(0.5) - 0.25).abs() < 1e-6);
    assert_eq!(perceptual_gain(1.0), 1.0);
    assert_eq!(perceptual_gain(1.5), 1.5);
}

#[test]
fn test_fdk_aac_codec_registry_and_asc() {
    use symphonia::core::audio::Layout;
    use symphonia::core::codecs::{CodecParameters, DecoderOptions, CODEC_TYPE_AAC};

    // AAC-LC (AOT=2):
    // 44100 Hz (idx 4 = 0b0100), 2ch -> [0x12, 0x10]
    assert_eq!(build_audio_specific_config(44_100, 2), [0x12, 0x10]);
    // 22050 Hz (idx 7 = 0b0111), 1ch -> [0x13, 0x88]
    assert_eq!(build_audio_specific_config(22_050, 1), [0x13, 0x88]);
    // 48000 Hz (idx 3 = 0b0011), 2ch -> [0x11, 0x90]
    assert_eq!(build_audio_specific_config(48_000, 2), [0x11, 0x90]);

    let mut params = CodecParameters::new();
    params
        .for_codec(CODEC_TYPE_AAC)
        .with_sample_rate(22_050)
        .with_channels(Layout::Mono.into_channels());

    let decoder = get_codec_registry()
        .make(&params, &DecoderOptions::default())
        .expect("FDK-AAC decoder should initialize from CodecParameters");
    assert_eq!(decoder.codec_params().codec, CODEC_TYPE_AAC);
}

#[test]
fn test_adts_mpeg2_fff9_probe_and_packet() {
    use symphonia::core::codecs::CODEC_TYPE_AAC;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    // Synthetic MPEG-2 ADTS frame (0xFFF9): AOT=AAC-LC(1), sr_idx=7 (22050Hz), ch=2, frame_len=24 (7 hdr + 17 payload >= 16B probe window)
    let mut adts_frame = vec![0xFF, 0xF9, 0x5C, 0x80, 0x03, 0x1F, 0xFC];
    let payload: Vec<u8> = (0u8..17).collect();
    adts_frame.extend_from_slice(&payload);
    let mss = MediaSourceStream::new(
        Box::new(ReadOnlySource::new(Cursor::new(adts_frame))),
        Default::default(),
    );
    let mut hint = Hint::new();
    hint.with_extension("aac");
    let mut probed = get_probe_registry()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .expect("MPEG-2 ADTS 0xFFF9 should probe cleanly");

    let track = probed.format.tracks().first().unwrap().clone();
    assert_eq!(track.codec_params.codec, CODEC_TYPE_AAC);
    assert_eq!(track.codec_params.sample_rate, Some(22_050));
    assert_eq!(track.codec_params.channels.map(|c| c.count()), Some(2));

    let pkt = probed.format.next_packet().unwrap();
    assert_eq!(pkt.buf(), payload.as_slice());
}

#[test]
fn test_audio_ring_reset_for_sample_rate() {
    let mut ring = AudioRing::new(4096, 16);
    let input = vec![0.25_f32; 20];
    assert_eq!(ring.push_slice(&input), 20);
    assert_eq!(ring.len(), 20);

    let mut out = [0.0_f32; 8];
    assert_eq!(ring.pop_slice(&mut out), 8);
    assert_eq!(ring.len(), 12);

    ring.reset_for_sample_rate(96_000);
    assert!(ring.is_empty());
    assert_eq!(ring.len(), 0);
    // Below new prebuffer threshold, pop_slice must yield 0 until primed again
    assert_eq!(ring.push_slice(&[0.5_f32; 16]), 16);
    assert_eq!(ring.pop_slice(&mut out), 0);
}

#[test]
fn test_sinc_resampler_dynamic_out_rate_change() {
    let mut resampler = SincResampler::new(48_000);
    assert_eq!(resampler.out_rate(), 48_000);

    resampler.set_out_rate(44_100);
    assert_eq!(resampler.out_rate(), 44_100);

    let src: Vec<f32> = (0..128).map(|i| ((i as f32 * 0.17).sin()) * 0.6).collect();
    let out = resampler.convert_to_stereo(&src, 44_100, 2);
    assert_eq!(out, src.as_slice());
}

#[test]
fn test_output_watchdog_error_stall_wake_and_backoff() {
    let mut now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let mut wd = OutputWatchdog::new(now, true, 10);

    // 1. Advancing callback ticks keeps watchdog healthy
    now += Duration::from_millis(250);
    assert_eq!(wd.poll(now, true, false, 11, true), RecoveryAction::None);

    // 2. Driver stream error triggers immediate reopen
    now += Duration::from_millis(250);
    assert_eq!(
        wd.poll(now, true, true, 11, true),
        RecoveryAction::ReopenAudio
    );
    wd.record_reopen_result(true, 12);

    // 3. Stalled callbacks for 6 consecutive polls triggers reopen
    for _ in 0..5 {
        now += Duration::from_millis(250);
        assert_eq!(wd.poll(now, true, false, 12, true), RecoveryAction::None);
    }
    now += Duration::from_millis(250);
    assert_eq!(
        wd.poll(now, true, false, 12, true),
        RecoveryAction::ReopenAudio
    );
    wd.record_reopen_result(true, 13);

    // 4. Wall-clock jump >= 10s detects sleep/hibernation wake
    now += Duration::from_secs(30);
    assert_eq!(
        wd.poll(now, true, false, 13, true),
        RecoveryAction::SystemWakeRecover
    );

    // 5. Backward clock jump must not trigger wake recovery
    now -= Duration::from_secs(25);
    assert_eq!(wd.poll(now, true, false, 14, true), RecoveryAction::None);

    // 6. Failed reopen backoff when device is temporarily unavailable
    wd.record_reopen_result(false, 14);
    for _ in 0..4 {
        now += Duration::from_millis(250);
        assert_eq!(wd.poll(now, false, false, 14, true), RecoveryAction::None);
    }
    now += Duration::from_millis(250);
    assert_eq!(
        wd.poll(now, false, false, 14, true),
        RecoveryAction::ReopenAudio
    );

    // 7. Idle headless system without prior audio device does not spin reopening
    let idle_wd_time = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000);
    let mut idle_wd = OutputWatchdog::new(idle_wd_time, false, 0);
    assert_eq!(
        idle_wd.poll(
            idle_wd_time + Duration::from_millis(250),
            false,
            false,
            0,
            false
        ),
        RecoveryAction::None
    );
}

#[test]
fn test_byte_pipe_stop_and_reader_drop_do_not_cancel_session() {
    // 1. Dropping BytePipeReader unblocks a full writer without toggling session cancel
    let session_cancel = Arc::new(AtomicBool::new(false));
    let local_stop = Arc::new(AtomicBool::new(false));
    let (writer, reader) = BytePipe::pair_with_stop(
        8,
        Arc::clone(&session_cancel),
        Arc::clone(&local_stop),
        None,
    );

    let writer_handle = thread::spawn(move || writer.write_all_cancelable(&[1u8; 64]));
    thread::sleep(Duration::from_millis(50));
    drop(reader);

    let completed = writer_handle.join().unwrap();
    assert!(!completed);
    assert!(!session_cancel.load(Ordering::Relaxed));

    // 2. Setting local_stop interrupts reader without cancelling the outer session
    let session_cancel2 = Arc::new(AtomicBool::new(false));
    let local_stop2 = Arc::new(AtomicBool::new(false));
    let (_writer2, mut reader2) = BytePipe::pair_with_stop(
        64,
        Arc::clone(&session_cancel2),
        Arc::clone(&local_stop2),
        None,
    );
    let stop_trigger = Arc::clone(&local_stop2);
    let trigger_handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        stop_trigger.store(true, Ordering::Relaxed);
    });

    let mut buf = [0u8; 16];
    let err = reader2.read(&mut buf).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    trigger_handle.join().unwrap();
    assert!(!session_cancel2.load(Ordering::Relaxed));
}

fn build_streaming_wav_header() -> [u8; 44] {
    let data_size: u32 = 0x7FFF_F000;
    let riff_size: u32 = data_size + 36;
    let sample_rate: u32 = 44_100;
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate * block_align as u32;

    let mut hdr = [0u8; 44];
    hdr[0..4].copy_from_slice(b"RIFF");
    hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
    hdr[8..12].copy_from_slice(b"WAVE");
    hdr[12..16].copy_from_slice(b"fmt ");
    hdr[16..20].copy_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    hdr[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM format
    hdr[22..24].copy_from_slice(&channels.to_le_bytes());
    hdr[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    hdr[32..34].copy_from_slice(&block_align.to_le_bytes());
    hdr[34..36].copy_from_slice(&bits_per_sample.to_le_bytes());
    hdr[36..40].copy_from_slice(b"data");
    hdr[40..44].copy_from_slice(&data_size.to_le_bytes());
    hdr
}

fn wait_for_state(
    player: &PlayerHandle,
    target: PlaybackState,
    timeout: Duration,
) -> Vec<PlaybackState> {
    let deadline = Instant::now() + timeout;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        while let Some(ev) = player.try_recv_event() {
            if let PlayerEvent::StateChanged(st) = ev {
                seen.push(st);
                if st == target {
                    return seen;
                }
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    panic!("Timed out waiting for {target:?}; observed states: {seen:?}");
}

struct TestServerGuard {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for TestServerGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn read_http_request_headers(stream: &mut TcpStream) {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 512];
    while buf.len() < 4096 {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
        }
    }
}

#[test]
fn test_pause_disconnects_and_resume_reconnects_live() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();

    let stop_server = Arc::new(AtomicBool::new(false));
    let connections = Arc::new(AtomicUsize::new(0));
    let disconnects = Arc::new(AtomicUsize::new(0));

    let stop_srv = Arc::clone(&stop_server);
    let conns_srv = Arc::clone(&connections);
    let discs_srv = Arc::clone(&disconnects);

    let server_handle = thread::spawn(move || {
        let mut conn_threads = Vec::new();
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    conns_srv.fetch_add(1, Ordering::SeqCst);
                    let stop_conn = Arc::clone(&stop_srv);
                    let discs_conn = Arc::clone(&discs_srv);
                    conn_threads.push(thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                        read_http_request_headers(&mut stream);

                        let http_hdr = b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nConnection: close\r\n\r\n";
                        if stream.write_all(http_hdr).is_ok()
                            && stream.write_all(&build_streaming_wav_header()).is_ok()
                            && stream.write_all(&[0u8; 32 * 1024]).is_ok()
                        {
                            let chunk = [0u8; 4096];
                            while !stop_conn.load(Ordering::Relaxed) {
                                if stream.write_all(&chunk).is_err() {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        discs_conn.fetch_add(1, Ordering::SeqCst);
                    }));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for h in conn_threads {
            let _ = h.join();
        }
    });
    let _server_guard = TestServerGuard {
        stop: Arc::clone(&stop_server),
        handle: Some(server_handle),
    };

    let player = PlayerHandle::headless();
    assert_eq!(player.output_format_label(), "HEADLESS");
    let station = Station {
        name: "Local Live WAV".to_string(),
        url: format!("http://{addr}/live.wav"),
        country: String::new(),
        genre: String::new(),
        format: "WAV".to_string(),
        favorite: false,
    };

    // 1. Start playback -> connects once and reaches Playing
    player.play(station);
    wait_for_state(&player, PlaybackState::Playing, Duration::from_secs(5));
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    // 2. Pause -> disconnects active stream and stays disconnected
    player.toggle_pause();
    wait_for_state(&player, PlaybackState::Paused, Duration::from_secs(5));

    let disc_deadline = Instant::now() + Duration::from_secs(3);
    while disconnects.load(Ordering::SeqCst) < 1 && Instant::now() < disc_deadline {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        disconnects.load(Ordering::SeqCst) >= 1,
        "Expected first stream connection to close on pause"
    );
    thread::sleep(Duration::from_millis(150));
    assert_eq!(
        connections.load(Ordering::SeqCst),
        1,
        "Paused player must not reconnect while paused"
    );

    // 3. Resume -> starts a fresh connection (Buffering -> Playing)
    player.toggle_pause();
    let resume_states = wait_for_state(&player, PlaybackState::Playing, Duration::from_secs(5));
    assert_eq!(player.output_format_label(), "HEADLESS");
    assert!(
        resume_states.contains(&PlaybackState::Buffering),
        "Expected Buffering before Playing on resume, got {resume_states:?}"
    );
    assert_eq!(
        connections.load(Ordering::SeqCst),
        2,
        "Resuming from pause should open a fresh live connection"
    );

    player.shutdown();
}

#[test]
fn test_pause_during_buffering_drops_stale_session_events() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();

    let stop_server = Arc::new(AtomicBool::new(false));
    let accepted = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_server);
    let accepted_srv = Arc::clone(&accepted);

    let server_handle = thread::spawn(move || {
        let mut conn_threads = Vec::new();
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    accepted_srv.store(true, Ordering::SeqCst);
                    conn_threads.push(thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        read_http_request_headers(&mut stream);
                        thread::sleep(Duration::from_millis(250));
                        let _ = stream.write_all(
                            b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n",
                        );
                    }));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for h in conn_threads {
            let _ = h.join();
        }
    });
    let _server_guard = TestServerGuard {
        stop: Arc::clone(&stop_server),
        handle: Some(server_handle),
    };

    let player = PlayerHandle::headless();
    let station = Station {
        name: "Slow Buffering WAV".to_string(),
        url: format!("http://{addr}/slow.wav"),
        country: String::new(),
        genre: String::new(),
        format: "WAV".to_string(),
        favorite: false,
    };

    player.play(station);
    wait_for_state(&player, PlaybackState::Buffering, Duration::from_secs(5));

    let accept_deadline = Instant::now() + Duration::from_secs(3);
    while !accepted.load(Ordering::SeqCst) && Instant::now() < accept_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        accepted.load(Ordering::SeqCst),
        "Server should accept connection"
    );

    player.toggle_pause();
    wait_for_state(&player, PlaybackState::Paused, Duration::from_secs(5));

    // Wait past the server's delayed 503 response & close
    thread::sleep(Duration::from_millis(350));

    let mut post_pause_events = Vec::new();
    while let Some(ev) = player.try_recv_event() {
        if matches!(ev, PlayerEvent::StateChanged(_) | PlayerEvent::Error(_)) {
            post_pause_events.push(ev);
        }
    }
    assert!(
        post_pause_events.is_empty(),
        "Expected no stale StateChanged/Error events after pause, got {post_pause_events:?}"
    );

    player.shutdown();
}

#[test]
fn test_clear_buffer_for_session_ignores_stale_session() {
    let output = AudioOutput::headless_fallback();
    let sink = output.sink();
    let cancel = AtomicBool::new(false);

    let s1 = sink.start_new_session();
    sink.push_samples_for_session(&[0.25, -0.25, 0.25, -0.25], s1, &cancel);

    let s2 = sink.start_new_session();
    sink.push_samples_for_session(&[0.75, -0.75, 0.75, -0.75], s2, &cancel);

    sink.push_samples_for_session(&[0.1; 4], s1, &cancel);
    // Clearing with stale session id must NOT wipe session 2's samples
    sink.clear_buffer_for_session(s1);
    let mut latest = [0.0_f32; 4];
    sink.vis_ring().lock().unwrap().copy_latest(&mut latest);
    assert_eq!(latest, [0.75, -0.75, 0.75, -0.75]);

    // Clearing with active session id DOES wipe samples
    sink.clear_buffer_for_session(s2);
    sink.vis_ring().lock().unwrap().copy_latest(&mut latest);
    assert_eq!(latest, [0.0; 4]);
}

fn spawn_icy_test_server(response: Vec<u8>) -> (std::net::SocketAddr, TestServerGuard) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();

    let stop_server = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop_server);
    let handle = thread::spawn(move || {
        let mut conn_threads = Vec::new();
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let payload = response.clone();
                    conn_threads.push(thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        read_http_request_headers(&mut stream);
                        let _ = stream.write_all(&payload);
                    }));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for h in conn_threads {
            let _ = h.join();
        }
    });

    (
        addr,
        TestServerGuard {
            stop: stop_server,
            handle: Some(handle),
        },
    )
}

#[test]
fn test_legacy_shoutcast_crlf_rejection_and_header_limits() {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(2))
        .timeout_read(Duration::from_secs(2))
        .timeout_write(Duration::from_secs(2))
        .build();
    let cancel = AtomicBool::new(false);

    // 1. Reject CRLF / control characters in URL before opening raw socket
    let crlf_res = open_icy_stream(&agent, "http://127.0.0.1:9/live\r\nX-Injected: 1", &cancel);
    assert!(crlf_res.is_err());

    // 2. Accept valid legacy Shoutcast v1 ICY 200 OK response and keep audio body intact
    let (ok_addr, _ok_guard) = spawn_icy_test_server(
        b"ICY 200 OK\r\nicy-name:LegacyTest\r\nicy-br:128\r\n\r\nAUDIO".to_vec(),
    );
    let mut stream = open_icy_stream(&agent, &format!("http://{ok_addr}/stream"), &cancel)
        .expect("Legacy ICY 200 OK should succeed via fallback");
    assert_eq!(stream.headers.name.as_deref(), Some("LegacyTest"));
    assert_eq!(stream.headers.bitrate_kbps, Some(128));
    let mut body = Vec::new();
    stream.reader.read_to_end(&mut body).unwrap();
    assert_eq!(&body, b"AUDIO");

    // 3. Reject responses exceeding MAX_LEGACY_HEADER_LINES
    let mut spam = b"ICY 200 OK\r\n".to_vec();
    for _ in 0..140 {
        spam.extend_from_slice(b"X-Spam: 1\r\n");
    }
    spam.extend_from_slice(b"\r\n");
    let (spam_addr, _spam_guard) = spawn_icy_test_server(spam);
    let spam_err = match open_icy_stream(&agent, &format!("http://{spam_addr}/spam"), &cancel) {
        Ok(_) => panic!("Excessive header lines must be rejected"),
        Err(err) => err,
    };
    assert!(
        spam_err.contains("Too many HTTP response headers"),
        "unexpected error: {spam_err}"
    );
}

fn generate_stereo_sine(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<f32> {
    let mut out = vec![0.0_f32; frames * 2];
    for i in 0..frames {
        let s = amp * (2.0 * PI * freq_hz * i as f32 / sample_rate as f32).sin();
        out[i * 2] = s;
        out[i * 2 + 1] = s;
    }
    out
}

fn rms_left(stereo: &[f32], skip_frames: usize) -> f32 {
    let mut sum_sq = 0.0_f64;
    let mut count = 0_usize;
    for frame in stereo.as_chunks::<2>().0.iter().skip(skip_frames) {
        let x = frame[0] as f64;
        sum_sq += x * x;
        count += 1;
    }
    (sum_sq / count.max(1) as f64).sqrt() as f32
}

#[test]
fn test_eq_flat_is_bit_exact_bypass() {
    let mut eq = GraphicEq::new(48_000);
    assert!(eq.is_bypass());
    let original = generate_stereo_sine(440.0, 48_000, 1024, 0.45);
    let mut processed = original.clone();
    eq.process_stereo(&mut processed);
    assert_eq!(processed, original);

    // Switching to non-flat and back to Flat restores bit-exact bypass
    eq.set_bands([4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    assert!(!eq.is_bypass());
    eq.set_bands([0.0; EQ_BAND_COUNT]);
    assert!(eq.is_bypass());
    let mut processed2 = original.clone();
    eq.process_stereo(&mut processed2);
    assert_eq!(processed2, original);
}

#[test]
fn test_eq_boost_and_cut_frequency_response() {
    let sr = 48_000;

    // 1. Low-shelf band (63 Hz) tested at 40 Hz inside shelf passband (relative to 1 kHz ref)
    let low_input = generate_stereo_sine(40.0, sr, 4096, 0.25);
    let ref_1k = generate_stereo_sine(1000.0, sr, 4096, 0.25);
    let low_base_rms = rms_left(&low_input, 1024);

    let mut low_boost_eq = GraphicEq::new(sr);
    low_boost_eq.set_bands([12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let mut low_boosted = low_input.clone();
    low_boost_eq.process_stereo(&mut low_boosted);
    assert!(low_boosted.iter().all(|s| s.is_finite()));
    let low_boost_rms = rms_left(&low_boosted, 1024);

    low_boost_eq.reset_state();
    let mut low_ref_1k = ref_1k.clone();
    low_boost_eq.process_stereo(&mut low_ref_1k);
    let low_ref_1k_rms = rms_left(&low_ref_1k, 1024);
    assert!(
        low_boost_rms > low_ref_1k_rms * 2.5,
        "expected boosted 40 Hz RMS ({low_boost_rms}) > 2.5 * 1kHz ref ({low_ref_1k_rms})"
    );
    assert!((3.5..4.1).contains(&(low_boost_rms / low_base_rms)));

    let mut low_cut_eq = GraphicEq::new(sr);
    low_cut_eq.set_bands([-12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let mut low_cut = low_input;
    low_cut_eq.process_stereo(&mut low_cut);
    assert!(low_cut.iter().all(|s| s.is_finite()));
    let low_cut_rms = rms_left(&low_cut, 1024);
    assert!(
        low_cut_rms < low_base_rms * 0.5,
        "expected cut 40 Hz RMS ({low_cut_rms}) < base ({low_base_rms})"
    );

    // 2. Peaking band (1 kHz) tested at 1000 Hz against 100 Hz reference
    let mid_base_rms = rms_left(&ref_1k, 1024);
    let ref_100 = generate_stereo_sine(100.0, sr, 4096, 0.25);

    let mut mid_boost_eq = GraphicEq::new(sr);
    mid_boost_eq.set_bands([0.0, 0.0, 0.0, 12.0, 0.0, 0.0, 0.0]);
    let mut mid_boosted = ref_1k.clone();
    mid_boost_eq.process_stereo(&mut mid_boosted);
    assert!(mid_boosted.iter().all(|s| s.is_finite()));
    let mid_boost_rms = rms_left(&mid_boosted, 1024);

    mid_boost_eq.reset_state();
    let mut mid_ref_100 = ref_100;
    mid_boost_eq.process_stereo(&mut mid_ref_100);
    let mid_ref_100_rms = rms_left(&mid_ref_100, 1024);
    assert!(
        mid_boost_rms > mid_ref_100_rms * 3.0,
        "expected boosted 1 kHz RMS ({mid_boost_rms}) > 3.0 * 100 Hz ref ({mid_ref_100_rms})"
    );

    let mut mid_cut_eq = GraphicEq::new(sr);
    mid_cut_eq.set_bands([0.0, 0.0, 0.0, -12.0, 0.0, 0.0, 0.0]);
    let mut mid_cut = ref_1k.clone();
    mid_cut_eq.process_stereo(&mut mid_cut);
    assert!(mid_cut.iter().all(|s| s.is_finite()));
    let mid_cut_rms = rms_left(&mid_cut, 1024);
    assert!(
        mid_cut_rms < mid_base_rms * 0.35,
        "expected cut 1 kHz RMS ({mid_cut_rms}) < base ({mid_base_rms})"
    );

    // 3. Low-shelf (63 Hz slider) tested right at 63 Hz against 1 kHz reference
    let hz63_input = generate_stereo_sine(63.0, sr, 4096, 0.25);
    let hz63_base_rms = rms_left(&hz63_input, 1024);

    let mut hz63_boost_eq = GraphicEq::new(sr);
    hz63_boost_eq.set_bands([12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let mut hz63_boosted = hz63_input.clone();
    hz63_boost_eq.process_stereo(&mut hz63_boosted);
    assert!(hz63_boosted.iter().all(|s| s.is_finite()));
    let hz63_boost_rms = rms_left(&hz63_boosted, 1024);
    assert!(
        hz63_boost_rms > low_ref_1k_rms * 2.5,
        "expected boosted 63 Hz RMS ({hz63_boost_rms}) > 2.5 * 1kHz ref ({low_ref_1k_rms})"
    );
    assert!((2.8..3.5).contains(&(hz63_boost_rms / hz63_base_rms)));

    let mut hz63_cut_eq = GraphicEq::new(sr);
    hz63_cut_eq.set_bands([-12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let mut hz63_cut = hz63_input.clone();
    hz63_cut_eq.process_stereo(&mut hz63_cut);
    assert!(hz63_cut.iter().all(|s| s.is_finite()));
    let hz63_cut_rms = rms_left(&hz63_cut, 1024);
    assert!(
        hz63_cut_rms < hz63_base_rms * 0.45,
        "expected cut 63 Hz RMS ({hz63_cut_rms}) < 0.45 * base ({hz63_base_rms})"
    );

    // 4. BassBoost preset tilts 63 Hz strongly above 1 kHz (> +6 dB) without clipping
    let mut bass_preset_eq = GraphicEq::new(sr);
    bass_preset_eq.set_bands(EqPreset::BassBoost.preset_bands().unwrap());
    let mut hz63_preset = hz63_input;
    bass_preset_eq.process_stereo(&mut hz63_preset);
    let hz63_preset_rms = rms_left(&hz63_preset, 1024);
    bass_preset_eq.reset_state();
    let mut preset_ref_1k = ref_1k.clone();
    bass_preset_eq.process_stereo(&mut preset_ref_1k);
    let preset_ref_1k_rms = rms_left(&preset_ref_1k, 1024);
    assert!(
        hz63_preset_rms > preset_ref_1k_rms * 2.0,
        "expected BassBoost 63 Hz RMS ({hz63_preset_rms}) > 2.0 * 1kHz ref ({preset_ref_1k_rms})"
    );
    assert!(hz63_preset.iter().all(|s| s.abs() < 0.95));

    // 5. High-shelf (16k slider) tested at 12 kHz against 1 kHz reference
    let hi_input = generate_stereo_sine(12_000.0, sr, 4096, 0.25);
    let hi_base_rms = rms_left(&hi_input, 1024);

    let mut hi_boost_eq = GraphicEq::new(sr);
    hi_boost_eq.set_bands([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0]);
    let mut hi_boosted = hi_input.clone();
    hi_boost_eq.process_stereo(&mut hi_boosted);
    assert!(hi_boosted.iter().all(|s| s.is_finite()));
    let hi_boost_rms = rms_left(&hi_boosted, 1024);

    hi_boost_eq.reset_state();
    let mut hi_ref_1k = ref_1k;
    hi_boost_eq.process_stereo(&mut hi_ref_1k);
    let hi_ref_1k_rms = rms_left(&hi_ref_1k, 1024);
    assert!(
        hi_boost_rms > hi_ref_1k_rms * 2.2,
        "expected boosted 12 kHz RMS ({hi_boost_rms}) > 2.2 * 1kHz ref ({hi_ref_1k_rms})"
    );

    let mut hi_cut_eq = GraphicEq::new(sr);
    hi_cut_eq.set_bands([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -12.0]);
    let mut hi_cut = hi_input;
    hi_cut_eq.process_stereo(&mut hi_cut);
    assert!(hi_cut.iter().all(|s| s.is_finite()));
    let hi_cut_rms = rms_left(&hi_cut, 1024);
    assert!(
        hi_cut_rms < hi_base_rms * 0.5,
        "expected cut 12 kHz RMS ({hi_cut_rms}) < 0.5 * base ({hi_base_rms})"
    );
}

#[test]
fn test_eq_high_sample_rate_precision() {
    for (sr, frames) in [(192_000_u32, 4096 * 4), (384_000_u32, 4096 * 8)] {
        let skip = frames / 2;
        let input = generate_stereo_sine(63.0, sr, frames, 0.25);
        let ref_1k = generate_stereo_sine(1000.0, sr, frames, 0.25);
        let base_rms = rms_left(&input, skip);

        let mut boost_eq = GraphicEq::new(sr);
        boost_eq.set_bands([12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let mut boosted = input.clone();
        boost_eq.process_stereo(&mut boosted);
        assert!(boosted.iter().all(|s| s.is_finite()));
        let boost_rms = rms_left(&boosted, skip);

        boost_eq.reset_state();
        let mut ref_out = ref_1k;
        boost_eq.process_stereo(&mut ref_out);
        let ref_rms = rms_left(&ref_out, skip);
        assert!(
            boost_rms > ref_rms * 2.5,
            "at {sr} Hz expected boosted 63 Hz RMS ({boost_rms}) > 2.5 * 1kHz ref ({ref_rms})"
        );

        let mut cut_eq = GraphicEq::new(sr);
        cut_eq.set_bands([-12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let mut cut = input;
        cut_eq.process_stereo(&mut cut);
        assert!(cut.iter().all(|s| s.is_finite()));
        let cut_rms = rms_left(&cut, skip);
        assert!(
            cut_rms < base_rms * 0.45,
            "at {sr} Hz expected cut 63 Hz RMS ({cut_rms}) < 0.45 * base ({base_rms})"
        );
    }
}

#[test]
fn test_eq_nyquist_safety_and_sample_rate_change() {
    let mut eq = GraphicEq::new(16_000);
    // 16 kHz band exceeds Nyquist at 16 kHz sample rate and must safely bypass
    eq.set_bands([3.0, 0.0, 2.0, 0.0, -2.0, 4.0, 12.0]);
    let mut buf16 = generate_stereo_sine(1000.0, 16_000, 1024, 0.4);
    eq.process_stereo(&mut buf16);
    assert!(buf16.iter().all(|s| s.is_finite()));

    eq.set_sample_rate(48_000);
    assert_eq!(eq.sample_rate(), 48_000);
    let mut buf48 = generate_stereo_sine(1000.0, 48_000, 1024, 0.4);
    eq.process_stereo(&mut buf48);
    assert!(buf48.iter().all(|s| s.is_finite()));
}

#[test]
fn test_eq_config_custom_copy_on_edit_and_sanitize() {
    let mut cfg = EqConfig {
        preset: EqPreset::Warm,
        custom_bands: [0.0; EQ_BAND_COUNT],
        loudness: false,
    };
    assert!(!cfg.is_flat());
    assert!(!cfg.is_bypass());
    cfg.adjust_band(3, 2.0);
    assert_eq!(cfg.preset, EqPreset::Custom);
    assert_eq!(cfg.custom_bands[0], 5.0);
    assert_eq!(cfg.custom_bands[3], 2.0);

    cfg.adjust_band(0, 99.0);
    assert_eq!(cfg.custom_bands[0], EQ_MAX_DB);
    cfg.adjust_band(0, -99.0);
    assert_eq!(cfg.custom_bands[0], EQ_MIN_DB);
    cfg.zero_band(0);
    assert_eq!(cfg.custom_bands[0], 0.0);

    let dirty = EqConfig {
        preset: EqPreset::Custom,
        custom_bands: [f32::NAN, f32::INFINITY, -25.0, 25.0, 0.01, -0.01, 3.0],
        loudness: false,
    }
    .sanitized();
    assert_eq!(
        dirty.custom_bands,
        [0.0, 0.0, EQ_MIN_DB, EQ_MAX_DB, 0.0, 0.0, 3.0]
    );
}

#[test]
fn test_eq_loudness_contour_and_volume_scaling() {
    let sr = 48_000;
    let mut eq = GraphicEq::new(sr);
    assert!(eq.is_bypass());
    assert!(!eq.is_loudness());

    // Flat + Loudness ON at 100% volume: bass & treble contour relative to 1 kHz mids
    eq.set_loudness_volume(1.0);
    eq.set_loudness(true);
    assert!(!eq.is_bypass());
    assert!(eq.is_loudness());

    let low_in = generate_stereo_sine(63.0, sr, 4096, 0.25);
    let low_base = rms_left(&low_in, 1024);
    let mut low_loud_100 = low_in.clone();
    eq.process_stereo(&mut low_loud_100);
    let low_rms_100 = rms_left(&low_loud_100, 1024);

    let hi_in = generate_stereo_sine(12_000.0, sr, 4096, 0.25);
    eq.reset_state();
    let mut hi_loud = hi_in;
    eq.process_stereo(&mut hi_loud);
    let hi_rms = rms_left(&hi_loud, 1024);

    let mid_in = generate_stereo_sine(1000.0, sr, 4096, 0.25);
    eq.reset_state();
    let mut mid_loud_100 = mid_in.clone();
    eq.process_stereo(&mut mid_loud_100);
    let mid_rms_100 = rms_left(&mid_loud_100, 1024);

    let ratio_100 = low_rms_100 / mid_rms_100;
    assert!(
        (2.69..2.86).contains(&ratio_100),
        "expected loudness 63 Hz / 1 kHz ratio ({ratio_100}) near 2.77"
    );
    assert!(
        (1.80..1.92).contains(&(hi_rms / mid_rms_100)),
        "expected loudness 12 kHz RMS ({hi_rms}) near 1.86 * 1 kHz RMS ({mid_rms_100})"
    );

    // Lowering volume increases loudness contour strength
    eq.set_loudness_volume(0.3);
    eq.reset_state();
    let mut low_loud_30 = low_in.clone();
    eq.process_stereo(&mut low_loud_30);
    let low_rms_30 = rms_left(&low_loud_30, 1024);

    eq.reset_state();
    let mut mid_loud_30 = mid_in;
    eq.process_stereo(&mut mid_loud_30);
    let mid_rms_30 = rms_left(&mid_loud_30, 1024);

    let ratio_30 = low_rms_30 / mid_rms_30;
    assert!(
        ratio_30 > ratio_100,
        "expected quieter volume 63 Hz / 1 kHz ratio ({ratio_30}) > full volume ({ratio_100})"
    );
    assert!(
        low_rms_30 > low_base * 2.0,
        "expected quieter volume 63 Hz RMS ({low_rms_30}) > 2.0 * base ({low_base})"
    );

    // Turning Loudness back OFF with flat bands restores bit-exact bypass
    eq.set_loudness(false);
    assert!(eq.is_bypass());
    let mut bypass_out = low_in.clone();
    eq.process_stereo(&mut bypass_out);
    assert_eq!(bypass_out, low_in);
}

#[test]
fn test_loudness_and_bass_boost_no_clipping_distortion() {
    let sr = 48_000;
    let frames = 7200; // 9 full cycles of 60 Hz (800 samples/cycle)
    let skip = 2400; // 3 cycles settling -> 6 exact full cycles measured

    // PeakLimiter must be bit-exact passthrough at or below 0.94
    let mut passthrough_lim = PeakLimiter::new(sr);
    assert_eq!(passthrough_lim.process_frame(0.94, -0.94), (0.94, -0.94));
    assert_eq!(passthrough_lim.process_frame(0.5, -0.25), (0.5, -0.25));

    let measure_60hz_snr = |buf: &[f32]| -> f64 {
        let w = 2.0 * std::f64::consts::PI * 60.0 / sr as f64;
        let n = (frames - skip) as f64;
        let mut c_sum = 0.0_f64;
        let mut s_sum = 0.0_f64;
        for k in skip..frames {
            let x = buf[k * 2] as f64;
            let phase = w * k as f64;
            c_sum += x * phase.cos();
            s_sum += x * phase.sin();
        }
        let a_cos = 2.0 * c_sum / n;
        let a_sin = 2.0 * s_sum / n;

        let mut sig_pow = 0.0_f64;
        let mut err_pow = 0.0_f64;
        for k in skip..frames {
            let x = buf[k * 2] as f64;
            let phase = w * k as f64;
            let ref_s = a_cos * phase.cos() + a_sin * phase.sin();
            sig_pow += ref_s * ref_s;
            let diff = x - ref_s;
            err_pow += diff * diff;
        }
        10.0 * (sig_pow / err_pow.max(1e-18)).log10()
    };

    // 1. Hot broadcast-level 60 Hz bass signal through BassBoost + Loudness + PeakLimiter + soft_limit
    let mut eq = GraphicEq::new(sr);
    eq.set_bands(EqPreset::BassBoost.preset_bands().unwrap());
    eq.set_loudness_volume(1.0);
    eq.set_loudness(true);

    let mut limiter = PeakLimiter::new(sr);
    let mut buf = generate_stereo_sine(60.0, sr, frames, 0.90);
    eq.process_stereo(&mut buf);
    for f in 0..frames {
        let idx = f * 2;
        let (l, r) = limiter.process_frame(buf[idx], buf[idx + 1]);
        buf[idx] = soft_limit(l);
        buf[idx + 1] = soft_limit(r);
    }

    let max_peak = buf[skip * 2..].iter().fold(0.0_f32, |m, &v| m.max(v.abs()));
    assert!(
        max_peak <= 0.95,
        "expected clean non-clipping peak <= 0.95, got {max_peak}"
    );
    let snr_db = measure_60hz_snr(&buf);
    assert!(
        snr_db > 50.0,
        "EQ+Loudness bass distortion too high: SNR = {snr_db:.2} dB"
    );

    // 2. Overloaded 1.5-amplitude 60 Hz signal (> +4 dB above 0 dBFS) through PeakLimiter + soft_limit
    let mut hot_lim = PeakLimiter::new(sr);
    let mut hot_buf = generate_stereo_sine(60.0, sr, frames, 1.5);
    for f in 0..frames {
        let idx = f * 2;
        let (l, r) = hot_lim.process_frame(hot_buf[idx], hot_buf[idx + 1]);
        hot_buf[idx] = soft_limit(l);
        hot_buf[idx + 1] = soft_limit(r);
    }
    let hot_peak = hot_buf[skip * 2..]
        .iter()
        .fold(0.0_f32, |m, &v| m.max(v.abs()));
    assert!(
        hot_peak <= 0.945,
        "expected limited peak <= 0.945, got {hot_peak}"
    );
    let hot_snr_db = measure_60hz_snr(&hot_buf);
    assert!(
        hot_snr_db > 50.0,
        "PeakLimiter low-frequency ripple distortion too high: SNR = {hot_snr_db:.2} dB"
    );
}

#[test]
fn test_mpegts_large_multi_packet_chunk_with_resync() {
    let mut pat = [0xFF_u8; 188];
    pat[0] = 0x47;
    pat[1] = 0x40;
    pat[2] = 0x00;
    pat[3] = 0x10;
    pat[4] = 0x00;
    pat[5] = 0x00;
    pat[6] = 0xB0;
    pat[7] = 13;
    pat[8..13].copy_from_slice(&[0x00, 0x01, 0xC1, 0x00, 0x00]);
    pat[13] = 0x00;
    pat[14] = 0x01;
    pat[15] = 0xE1;
    pat[16] = 0x00;

    let mut pmt = [0xFF_u8; 188];
    pmt[0] = 0x47;
    pmt[1] = 0x41;
    pmt[2] = 0x00;
    pmt[3] = 0x10;
    pmt[4] = 0x00;
    pmt[5] = 0x02;
    pmt[6] = 0xB0;
    pmt[7] = 18;
    pmt[8..15].copy_from_slice(&[0x00, 0x01, 0xC1, 0x00, 0x00, 0xE1, 0x01]);
    pmt[15] = 0xF0;
    pmt[16] = 0x00;
    pmt[17] = 0x0F;
    pmt[18] = 0xE1;
    pmt[19] = 0x01;
    pmt[20] = 0xF0;
    pmt[21] = 0x00;

    let make_pes = |payload: &[u8]| {
        let mut pkt = [0x00_u8; 188];
        pkt[0] = 0x47;
        pkt[1] = 0x41;
        pkt[2] = 0x01;
        pkt[3] = 0x10;
        pkt[4] = 0x00;
        pkt[5] = 0x00;
        pkt[6] = 0x01;
        pkt[7] = 0xC0;
        pkt[8] = 0x00;
        pkt[9] = 0x00;
        pkt[10] = 0x80;
        pkt[11] = 0x00;
        pkt[12] = 0x00;
        pkt[13..13 + payload.len()].copy_from_slice(payload);
        pkt
    };

    let p1 = make_pes(b"CHUNK_ONE_");
    let p2 = make_pes(b"CHUNK_TWO_");

    // Leading garbage (non-0x47), PAT, PMT, PES1, and first half of PES2 in one push
    let mut chunk1 = vec![0x12, 0x34, 0x56, 0x78];
    chunk1.extend_from_slice(&pat);
    chunk1.extend_from_slice(&pmt);
    chunk1.extend_from_slice(&p1);
    chunk1.extend_from_slice(&p2[..90]);

    let mut demux = MpegTsAudioDemuxer::new();
    let mut out = Vec::new();
    demux.push(&chunk1, &mut out);
    assert!(out.starts_with(b"CHUNK_ONE_"));

    // Second half of PES2 arrives in the next push
    demux.push(&p2[90..], &mut out);
    assert!(out.windows(10).any(|w| w == b"CHUNK_TWO_"));
}

#[test]
fn test_analyzer_cached_bin_map_resize_and_sample_rate_change() {
    let mut analyzer = AudioAnalyzer::new(44_100);
    let sine44 = generate_stereo_sine(1000.0, 44_100, FFT_SIZE, 0.6);

    analyzer.process_stereo_slice(&sine44, true, 16, 0.033);
    assert!(analyzer.bars[..16].iter().any(|&v| v > 0.1));

    // Resize bar count
    analyzer.process_stereo_slice(&sine44, true, 32, 0.033);
    assert!(analyzer.bars[..32].iter().any(|&v| v > 0.1));

    // Change sample rate and process again
    analyzer.set_sample_rate(48_000);
    let sine48 = generate_stereo_sine(2500.0, 48_000, FFT_SIZE, 0.6);
    analyzer.process_stereo_slice(&sine48, true, 24, 0.033);
    assert!(analyzer.bars[..24].iter().all(|v| v.is_finite()));
    assert!(analyzer.bars[..24].iter().any(|&v| v > 0.1));
}

#[test]
fn eq_volume_remains_progressive_with_maximum_mid_boost() {
    let mut eq = GraphicEq::new(48000);
    eq.set_bands([0., 0., 0., 12., 0., 0., 0.]);
    let mut last = 0.;
    for step in 1..=30 {
        let volume = step as f32 / 20.;
        eq.set_loudness_volume(volume);
        eq.reset_state();
        let mut tone = generate_stereo_sine(1000., 48000, 4800, 0.25);
        eq.process_stereo(&mut tone);
        let level = rms_left(&tone, 2400) * perceptual_gain(volume);
        assert!(level > last, "volume {volume}: {level} <= {last}");
        last = level;
    }
}

#[test]
fn eq_max_boost_multitone_and_loudness_across_rates() {
    for rate in [44100, 48000, 96000, 192000] {
        let period = rate as usize / 100;
        let mut eq = GraphicEq::new(rate);
        eq.set_loudness(true);
        eq.set_bands([12.; 7]);
        let mut signal = vec![0.; period * 32];
        for freq in [100., 400., 1000., 2500., 6300., 16000.] {
            let wave = generate_stereo_sine(freq, rate, period * 16, 1. / 6.);
            for (dst, sample) in signal.iter_mut().zip(wave) {
                *dst += sample;
            }
        }
        let mut half: Vec<_> = signal.iter().map(|x| x * 0.5).collect();
        eq.process_stereo(&mut signal);
        eq.reset_state();
        eq.process_stereo(&mut half);
        assert!(signal
            .iter()
            .zip(half)
            .all(|(a, b)| (a - 2. * b).abs() < 1e-6));
        assert!(signal.iter().any(|v| v.abs() > 1.));
        let mut limiter = PeakLimiter::new(rate);
        for &[l, r] in signal.as_chunks::<2>().0 {
            let (l, r) = limiter.process_frame(l, r);
            assert!(l.abs() <= 0.94001 && r.abs() <= 0.94001);
        }
        // A linear time-invariant chain must preserve the common 10 ms period.
        let tail = &signal[period * 20..];
        let error = tail
            .iter()
            .zip(&tail[period * 2..])
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f32>();
        assert!(error < 1e-5 * tail.iter().map(|x| x * x).sum::<f32>());
        for freq in [63., 1000., 12000.] {
            let mut tone = generate_stereo_sine(freq, rate, period * 16, 0.5);
            let base = rms_left(&tone, period * 8);
            eq.reset_state();
            eq.process_stereo(&mut tone);
            let ratio = rms_left(&tone, period * 8) / base;
            // At 63 Hz the low shelf, neighboring boosted bands and Loudness stack.
            let expected = if freq == 63. { 13.0..14.5 } else { 3.5..12. };
            assert!(expected.contains(&ratio), "{rate} Hz, {freq} Hz: {ratio}");
        }
    }
}

#[test]
fn loudness_curve_stays_active_at_max_volume() {
    use ascii_radio::audio::eq::loudness_gains_db;
    for (v, b, t) in [
        (0., 12., 7.),
        (0.2, 12., 7.),
        (0.4, 11., 6.5),
        (0.6, 10., 6.),
        (0.8, 9.5, 5.75),
        (1., 9., 5.5),
        (1.5, 7., 4.5),
    ] {
        assert_eq!(loudness_gains_db(v), (b, t));
    }
    let mut eq = GraphicEq::new(48000);
    eq.set_loudness(true);
    eq.set_loudness_volume(1.5);
    assert!(!eq.is_bypass());
    eq.set_loudness(false);
    assert!(eq.is_bypass());
}

#[test]
fn loudness_on_off_response_at_default_volume() {
    for rate in [44100, 48000, 96000] {
        let mut eq = GraphicEq::new(rate);
        for (freq, expected) in [
            (63., 8.7..9.1),
            (125., 7.3..7.9),
            (1000., -0.05..0.05),
            (6000., 4.2..4.9),
            (12000., 5.3..5.6),
        ] {
            let mut tone = generate_stereo_sine(freq, rate, rate as usize, 0.1);
            eq.set_loudness(false);
            eq.process_stereo(&mut tone);
            let off = rms_left(&tone, rate as usize / 5);
            eq.set_loudness(true);
            eq.process_stereo(&mut tone);
            let db = 20. * (rms_left(&tone, rate as usize / 5) / off).log10();
            eprintln!("{rate} Hz, {freq} Hz: {db:.2} dB");
            assert!(expected.contains(&db));
        }
    }
}
