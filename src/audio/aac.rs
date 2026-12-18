use fdk_aac::dec::{Decoder as FdkDecoder, DecoderError, Transport};
use std::sync::OnceLock;
use symphonia::core::audio::{
    AsAudioBufferRef, AudioBuffer, AudioBufferRef, Channels, Layout, Signal, SignalSpec,
};
use symphonia::core::codecs::{
    CodecDescriptor, CodecParameters, CodecRegistry, Decoder, DecoderOptions, FinalizeResult,
    CODEC_TYPE_AAC,
};
use symphonia::core::errors::{
    seek_error, unsupported_error, Error as SymphoniaError, Result, SeekErrorKind,
};
use symphonia::core::formats::{
    Cue, FormatOptions, FormatReader, Packet, SeekMode, SeekTo, SeekedTo, Track,
};
use symphonia::core::io::{MediaSourceStream, ReadBytes};
use symphonia::core::meta::{Metadata, MetadataLog};
use symphonia::core::probe::{Descriptor, Instantiate, Probe, QueryDescriptor};
use symphonia::core::units::TimeBase;
use symphonia::core::{support_codec, support_format};

const MAX_PCM_SAMPLES: usize = 16_384;

const AAC_SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// Build an ISO 14496-3 2-byte `AudioSpecificConfig` with `audioObjectType = 2` (AAC-LC core).
///
/// Fraunhofer FDK-AAC automatically detects implicit SBR (HE-AAC v1) and implicit PS
/// (HE-AAC v2) embedded inside the payload when initialized with this core ASC.
pub fn build_audio_specific_config(sample_rate: u32, channels: u8) -> [u8; 2] {
    let sr_index = AAC_SAMPLE_RATES
        .iter()
        .position(|&r| r == sample_rate)
        .unwrap_or(4) as u8; // default to 44100 Hz
    let ch_cfg: u8 = match channels {
        1..=6 => channels,
        8 => 7,
        0 => 0,
        _ => 2,
    };
    let aot: u8 = 2; // AAC-LC core
    let b0 = (aot << 3) | ((sr_index >> 1) & 0x07);
    let b1 = ((sr_index & 0x01) << 7) | ((ch_cfg & 0x0f) << 3);
    [b0, b1]
}

fn channels_for_count(count: usize) -> Channels {
    match count {
        1 => Layout::Mono.into_channels(),
        2 => Layout::Stereo.into_channels(),
        3 => Layout::TwoPointOne.into_channels(),
        6 => Layout::FivePointOne.into_channels(),
        _ => Layout::Stereo.into_channels(),
    }
}

fn open_raw_decoder(asc: &[u8]) -> Result<FdkDecoder> {
    let mut decoder = FdkDecoder::new(Transport::Raw);
    let _ = decoder.set_max_output_channels(2);
    decoder
        .config_raw(asc)
        .map_err(|e| SymphoniaError::DecodeError(e.message()))?;
    Ok(decoder)
}

/// Symphonia-compatible AAC decoder backed by Fraunhofer FDK-AAC.
///
/// Supports AAC-LC, HE-AAC v1 (SBR), and HE-AAC v2 (Parametric Stereo).
pub struct FdkAacDecoder {
    decoder: FdkDecoder,
    asc: Vec<u8>,
    codec_params: CodecParameters,
    buf: AudioBuffer<i16>,
    pcm: Vec<i16>,
}

impl Decoder for FdkAacDecoder {
    fn try_new(params: &CodecParameters, _opts: &DecoderOptions) -> Result<Self> {
        if params.codec != CODEC_TYPE_AAC {
            return unsupported_error("fdk-aac: unsupported codec");
        }

        let init_sr = params.sample_rate.unwrap_or(44_100);
        let init_ch = params.channels.map(|c| c.count() as u8).unwrap_or(2);
        let asc = match &params.extra_data {
            Some(extra) if !extra.is_empty() => extra.to_vec(),
            _ => build_audio_specific_config(init_sr, init_ch).to_vec(),
        };

        let decoder = open_raw_decoder(&asc)?;
        let spec = SignalSpec::new(init_sr, channels_for_count(init_ch as usize));
        let buf = AudioBuffer::new(2048, spec);

        Ok(Self {
            decoder,
            asc,
            codec_params: params.clone(),
            buf,
            pcm: vec![0; MAX_PCM_SAMPLES],
        })
    }

    fn reset(&mut self) {
        if let Ok(fresh) = open_raw_decoder(&self.asc) {
            self.decoder = fresh;
        }
        self.buf.clear();
    }

    fn supported_codecs() -> &'static [CodecDescriptor] {
        &[support_codec!(
            CODEC_TYPE_AAC,
            "aac",
            "Advanced Audio Coding (Fraunhofer FDK-AAC / HE-AAC)"
        )]
    }

    fn codec_params(&self) -> &CodecParameters {
        &self.codec_params
    }

    fn decode(&mut self, packet: &Packet) -> Result<AudioBufferRef<'_>> {
        let data = packet.buf();
        let mut offset = 0;
        while offset < data.len() {
            let filled = self
                .decoder
                .fill(&data[offset..])
                .map_err(|e| SymphoniaError::DecodeError(e.message()))?;
            if filled == 0 {
                break;
            }
            offset += filled;
        }

        match self.decoder.decode_frame(&mut self.pcm) {
            Ok(()) => {}
            Err(DecoderError::NOT_ENOUGH_BITS | DecoderError::TRANSPORT_SYNC_ERROR) => {
                self.buf.clear();
                return Ok(self.buf.as_audio_buffer_ref());
            }
            Err(e) => {
                return Err(SymphoniaError::DecodeError(e.message()));
            }
        }

        let info = self.decoder.stream_info();
        let out_sr = info.sampleRate.max(0) as u32;
        let out_ch = info.numChannels.max(0) as usize;
        let frame_size = info.frameSize.max(0) as usize;

        if out_sr == 0 || out_ch == 0 || frame_size == 0 || frame_size * out_ch > self.pcm.len() {
            self.buf.clear();
            return Ok(self.buf.as_audio_buffer_ref());
        }

        let spec = SignalSpec::new(out_sr, channels_for_count(out_ch));
        if self.buf.spec() != &spec || self.buf.capacity() < frame_size {
            self.buf = AudioBuffer::new(frame_size.max(2048) as u64, spec);
        }

        self.buf.clear();
        self.buf.render_reserved(Some(frame_size));

        let interleaved = &self.pcm[..frame_size * out_ch];
        match out_ch {
            1 => {
                self.buf.chan_mut(0).copy_from_slice(interleaved);
            }
            2 => {
                let (l, r) = self.buf.chan_pair_mut(0, 1);
                let (frames, _) = interleaved.as_chunks::<2>();
                for (i, &[s_l, s_r]) in frames.iter().enumerate() {
                    l[i] = s_l;
                    r[i] = s_r;
                }
            }
            ch => {
                for c in 0..ch {
                    let dst = self.buf.chan_mut(c);
                    for (i, frame) in interleaved.chunks_exact(ch).enumerate() {
                        dst[i] = frame[c];
                    }
                }
            }
        }

        let trim_start = packet.trim_start() as usize;
        let trim_end = packet.trim_end() as usize;
        if trim_start + trim_end < frame_size {
            self.buf.trim(trim_start, trim_end);
        }

        Ok(self.buf.as_audio_buffer_ref())
    }

    fn finalize(&mut self) -> FinalizeResult {
        FinalizeResult::default()
    }

    fn last_decoded(&self) -> AudioBufferRef<'_> {
        self.buf.as_audio_buffer_ref()
    }
}

/// Shared Symphonia codec registry with `CODEC_TYPE_AAC` overridden by `FdkAacDecoder`.
pub fn get_codec_registry() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_all::<FdkAacDecoder>();
        registry
    })
}

const ADTS_SAMPLES_PER_FRAME: u64 = 1024;

struct AdtsHeader {
    sample_rate: u32,
    ch_cfg: u8,
    has_crc: bool,
    payload_len: usize,
}

fn parse_adts_header(buf: &[u8; 7]) -> Option<AdtsHeader> {
    // Syncword (0xFFF) + valid layer (00); allow both MPEG-4 (ID=0) and MPEG-2 (ID=1) ADTS
    if buf[0] != 0xFF || (buf[1] & 0xF6) != 0xF0 {
        return None;
    }
    let has_crc = (buf[1] & 0x01) == 0;
    let header_size = if has_crc { 9 } else { 7 };

    let sr_index = ((buf[2] >> 2) & 0x0F) as usize;
    let sample_rate = *AAC_SAMPLE_RATES.get(sr_index)?;
    let ch_cfg = ((buf[2] & 0x01) << 2) | ((buf[3] >> 6) & 0x03);
    let frame_len = (((buf[3] & 0x03) as usize) << 11)
        | ((buf[4] as usize) << 3)
        | (((buf[5] >> 5) as usize) & 0x07);

    if frame_len < header_size || frame_len > 8192 {
        return None;
    }

    Some(AdtsHeader {
        sample_rate,
        ch_cfg,
        has_crc,
        payload_len: frame_len - header_size,
    })
}

/// Confirm a candidate sync against the header at its declared frame boundary.
pub(super) fn consecutive_adts_frames(data: &[u8]) -> bool {
    let parse = |bytes: &[u8]| parse_adts_header(bytes.get(..7)?.try_into().ok()?);
    let Some(first) = parse(data) else {
        return false;
    };
    let size = first.payload_len + if first.has_crc { 9 } else { 7 };
    data.get(size..)
        .and_then(parse)
        .is_some_and(|next| first.sample_rate == next.sample_rate && first.ch_cfg == next.ch_cfg)
}

fn read_adts_header(reader: &mut MediaSourceStream) -> Result<AdtsHeader> {
    let mut buf = [0u8; 7];
    reader.read_buf_exact(&mut buf)?;

    loop {
        if &buf[0..3] == b"ID3" {
            let mut tail = [0u8; 3];
            reader.read_buf_exact(&mut tail)?;
            let size = (((buf[6] as u64) & 0x7F) << 21)
                | (((tail[0] as u64) & 0x7F) << 14)
                | (((tail[1] as u64) & 0x7F) << 7)
                | ((tail[2] as u64) & 0x7F);
            if size > 0 {
                reader.ignore_bytes(size)?;
            }
            reader.read_buf_exact(&mut buf)?;
            continue;
        }

        if let Some(hdr) = parse_adts_header(&buf) {
            if hdr.has_crc {
                reader.ignore_bytes(2)?;
            }
            return Ok(hdr);
        }

        buf.copy_within(1..7, 0);
        buf[6] = reader.read_u8()?;
    }
}

/// Custom ADTS demuxer supporting both MPEG-4 (`0xFFF1`/`0xFFF0`) and MPEG-2 (`0xFFF9`/`0xFFF8`)
/// ADTS headers as well as inline ID3v2 tags in HLS `.aac` streams.
pub struct AdtsFormatReader {
    reader: MediaSourceStream,
    tracks: Vec<Track>,
    cues: Vec<Cue>,
    metadata: MetadataLog,
    first_packet: Option<Box<[u8]>>,
    next_ts: u64,
}

impl QueryDescriptor for AdtsFormatReader {
    fn query() -> &'static [Descriptor] {
        &[support_format!(
            "aac",
            "Audio Data Transport Stream (MPEG-2/MPEG-4 ADTS)",
            &["aac", "aacp"],
            &["audio/aac", "audio/aacp"],
            &[&[0xff, 0xf1], &[0xff, 0xf9], &[0xff, 0xf0], &[0xff, 0xf8]]
        )]
    }

    fn score(_context: &[u8]) -> u8 {
        255
    }
}

impl FormatReader for AdtsFormatReader {
    fn try_new(mut source: MediaSourceStream, _options: &FormatOptions) -> Result<Self> {
        let hdr = read_adts_header(&mut source)?;
        let first_payload = source.read_boxed_slice_exact(hdr.payload_len)?;

        let mut params = CodecParameters::new();
        params
            .for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(hdr.sample_rate)
            .with_time_base(TimeBase::new(1, hdr.sample_rate));

        let ch_count = match hdr.ch_cfg {
            1..=6 => hdr.ch_cfg as usize,
            7 => 8,
            _ => 0,
        };
        if ch_count > 0 {
            params.with_channels(channels_for_count(ch_count));
        }

        Ok(Self {
            reader: source,
            tracks: vec![Track::new(0, params)],
            cues: Vec::new(),
            metadata: MetadataLog::default(),
            first_packet: Some(first_payload),
            next_ts: 0,
        })
    }

    fn cues(&self) -> &[Cue] {
        &self.cues
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn seek(&mut self, _mode: SeekMode, _to: SeekTo) -> Result<SeekedTo> {
        seek_error(SeekErrorKind::Unseekable)
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn next_packet(&mut self) -> Result<Packet> {
        let ts = self.next_ts;
        let data = if let Some(first) = self.first_packet.take() {
            first
        } else {
            let hdr = read_adts_header(&mut self.reader)?;
            self.reader.read_boxed_slice_exact(hdr.payload_len)?
        };
        self.next_ts += ADTS_SAMPLES_PER_FRAME;
        Ok(Packet::new_from_boxed_slice(
            0,
            ts,
            ADTS_SAMPLES_PER_FRAME,
            data,
        ))
    }

    fn into_inner(self: Box<Self>) -> MediaSourceStream {
        self.reader
    }
}

/// Shared Symphonia probe registry with MPEG-2/MPEG-4 ADTS support enabled.
pub fn get_probe_registry() -> &'static Probe {
    static PROBE: OnceLock<Probe> = OnceLock::new();
    PROBE.get_or_init(|| {
        let mut probe = Probe::default();
        symphonia::default::register_enabled_formats(&mut probe);
        probe.register_all::<AdtsFormatReader>();
        probe
    })
}
