use crate::audio::aac::consecutive_adts_frames;
use std::io::{self, Read};

// ISO MPEG Audio Layer III frame lengths. The next frame may use a
// different bit rate or padding, but must share the version and sample rate.
fn consecutive_mp3_frames(bytes: &[u8]) -> bool {
    let [0xff, flags, info, ..] = bytes else {
        return false;
    };
    let (rate_divisor, factor, kbps) = match flags & 0xfe {
        0xfa => (
            1,
            144_000,
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
            ],
        ),
        version @ (0xf2 | 0xe2) => (
            if version == 0xf2 { 2 } else { 4 },
            72_000,
            [
                0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
            ],
        ),
        _ => return false,
    };
    let bitrate = kbps[(info >> 4) as usize];
    let rate = [44100, 48000, 32000, 0][((info >> 2) & 3) as usize] / rate_divisor;
    if rate == 0 || bitrate == 0 {
        return false;
    }
    let size = factor * bitrate / rate + ((info >> 1) & 1) as usize;
    let Some([0xff, next_flags, next_info, ..]) = bytes.get(size..) else {
        return false;
    };
    (flags & 0xfe) == (next_flags & 0xfe)
        && (info & 0x0c) == (next_info & 0x0c)
        && (1..15).contains(&(next_info >> 4))
}

/// Scans up to 8 KB at the start of raw MP3/ADTS streams for a valid frame sync header (`0xFF 0xE0+`
/// or `ID3` / `OggS` / `fLaC`) so streams joined mid-frame probe cleanly.
pub(super) struct SyncAlignReader<R: Read> {
    inner: R,
    prefix: Vec<u8>,
    prefix_pos: usize,
    aligned: bool,
}

impl<R: Read> SyncAlignReader<R> {
    pub(super) fn new(inner: R) -> Self {
        Self {
            inner,
            prefix: Vec::new(),
            prefix_pos: 0,
            aligned: false,
        }
    }

    fn align_if_needed(&mut self) -> io::Result<()> {
        if self.aligned {
            return Ok(());
        }
        self.aligned = true;

        let mut probe_buf = vec![0u8; 8192];
        let mut filled = 0;
        while filled < 2048 {
            match self.inner.read(&mut probe_buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(e) => {
                    if filled == 0 {
                        return Err(e);
                    }
                    break;
                }
            }
        }
        let slice = &probe_buf[..filled];
        if slice.is_empty() {
            return Ok(());
        }

        // Preserve known container magic headers directly
        if slice.starts_with(b"OggS")
            || slice.starts_with(b"fLaC")
            || slice.starts_with(b"RIFF")
            || slice.starts_with(b"ID3")
            || (slice.len() >= 8 && &slice[4..8] == b"ftyp")
        {
            self.prefix = slice.to_vec();
            return Ok(());
        }

        // A live stream may start inside compressed data. Prefer two matching
        // headers at frame boundaries over an isolated sync in that data.
        // Retain the single-header fallback for short reads and other codecs.
        let mut fallback = None;
        for (i, pair) in slice.windows(2).enumerate() {
            if pair[0] != 0xff || pair[1] & 0xe0 != 0xe0 || pair[1] == 0xff {
                continue;
            }
            fallback.get_or_insert(i);
            let candidate = &slice[i..];
            if consecutive_mp3_frames(candidate) || consecutive_adts_frames(candidate) {
                self.prefix = candidate.to_vec();
                return Ok(());
            }
        }
        self.prefix = slice[fallback.unwrap_or(0)..].to_vec();
        Ok(())
    }
}

impl<R: Read> Read for SyncAlignReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.align_if_needed()?;
        if self.prefix_pos < self.prefix.len() {
            let n = out.len().min(self.prefix.len() - self.prefix_pos);
            out[..n].copy_from_slice(&self.prefix[self.prefix_pos..self.prefix_pos + n]);
            self.prefix_pos += n;
            return Ok(n);
        }
        self.inner.read(out)
    }
}
