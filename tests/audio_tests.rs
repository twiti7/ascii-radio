use ascii_radio::audio::aac::{
    build_audio_specific_config, get_codec_registry, get_probe_registry,
};
use ascii_radio::audio::analyzer::{AudioAnalyzer, FFT_SIZE};
use ascii_radio::audio::engine::{PlaybackState, PlayerEvent, PlayerHandle};
use ascii_radio::audio::hls::{
    parse_hls_media_playlist, select_hls_variant, strip_leading_id3v2, BytePipe,
};
use ascii_radio::audio::icy::IcyDemuxReader;
use ascii_radio::audio::mpegts::MpegTsAudioDemuxer;
use ascii_radio::audio::output::{
    perceptual_gain, soft_limit, AudioRing, OutputWatchdog, RecoveryAction, VisRing,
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

    let player = PlayerHandle::new();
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

    let player = PlayerHandle::new();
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
