/// Lightweight pure-Rust MPEG-TS demuxer that extracts elementary audio packets
/// (ADTS AAC `0x0F`, MPEG-1/2 Audio `0x03`/`0x04`, LATM `0x11`) from 188-byte TS packets.
pub struct MpegTsAudioDemuxer {
    pmt_pid: Option<u16>,
    audio_pid: Option<u16>,
    pes_started: bool,
    pending: Vec<u8>,
}

impl MpegTsAudioDemuxer {
    pub fn new() -> Self {
        Self {
            pmt_pid: None,
            audio_pid: None,
            pes_started: false,
            pending: Vec::with_capacity(4096),
        }
    }

    /// Feed arbitrary TS byte chunks and append extracted raw ADTS/MP3 bytes into `out`.
    pub fn push(&mut self, data: &[u8], out: &mut Vec<u8>) {
        self.pending.extend_from_slice(data);

        let mut pos = 0usize;
        let len = self.pending.len();
        while len - pos >= 188 {
            // Re-sync to 0x47
            if self.pending[pos] != 0x47 {
                if let Some(sync_off) = self.pending[pos..].iter().position(|&b| b == 0x47) {
                    pos += sync_off;
                    if len - pos < 188 {
                        break;
                    }
                } else {
                    pos = len;
                    break;
                }
            }

            let mut pkt = [0u8; 188];
            pkt.copy_from_slice(&self.pending[pos..pos + 188]);
            pos += 188;
            self.process_packet(&pkt, out);
        }

        if pos >= len {
            self.pending.clear();
        } else if pos > 0 {
            self.pending.drain(..pos);
        }
    }

    fn process_packet(&mut self, pkt: &[u8; 188], out: &mut Vec<u8>) {
        if pkt[0] != 0x47 {
            return;
        }
        let pusi = (pkt[1] & 0x40) != 0;
        let pid = (((pkt[1] & 0x1F) as u16) << 8) | (pkt[2] as u16);
        let adaptation_ctrl = (pkt[3] >> 4) & 0x03;

        if adaptation_ctrl == 0 || adaptation_ctrl == 2 {
            // No payload
            return;
        }

        let mut offset = 4;
        if adaptation_ctrl == 3 {
            let adapt_len = pkt[4] as usize;
            offset += 1 + adapt_len;
            if offset >= 188 {
                return;
            }
        }

        let payload = &pkt[offset..188];
        if pid == 0 {
            self.parse_pat(payload, pusi);
        } else if Some(pid) == self.pmt_pid {
            self.parse_pmt(payload, pusi);
        } else if Some(pid) == self.audio_pid {
            self.extract_pes_audio(payload, pusi, out);
        }
    }

    fn parse_pat(&mut self, payload: &[u8], pusi: bool) {
        let section = match psi_section(payload, pusi) {
            Some(s) => s,
            None => return,
        };
        if section.len() < 8 || section[0] != 0x00 {
            return;
        }
        let sec_len = (((section[1] & 0x0F) as usize) << 8) | (section[2] as usize);
        let end = (3 + sec_len).min(section.len());
        if end < 12 {
            return;
        }
        let entries_end = end.saturating_sub(4); // exclude CRC32
        let mut i = 8;
        while i + 4 <= entries_end {
            let prog_num = ((section[i] as u16) << 8) | (section[i + 1] as u16);
            let pid = (((section[i + 2] & 0x1F) as u16) << 8) | (section[i + 3] as u16);
            if prog_num != 0 {
                self.pmt_pid = Some(pid);
                break;
            }
            i += 4;
        }
    }

    fn parse_pmt(&mut self, payload: &[u8], pusi: bool) {
        let section = match psi_section(payload, pusi) {
            Some(s) => s,
            None => return,
        };
        if section.len() < 12 || section[0] != 0x02 {
            return;
        }
        let sec_len = (((section[1] & 0x0F) as usize) << 8) | (section[2] as usize);
        let end = (3 + sec_len).min(section.len());
        if end < 16 {
            return;
        }
        let prog_info_len = (((section[10] & 0x0F) as usize) << 8) | (section[11] as usize);
        let mut i = 12 + prog_info_len;
        let entries_end = end.saturating_sub(4);

        while i + 5 <= entries_end {
            let stream_type = section[i];
            let es_pid = (((section[i + 1] & 0x1F) as u16) << 8) | (section[i + 2] as u16);
            let es_info_len = (((section[i + 3] & 0x0F) as usize) << 8) | (section[i + 4] as usize);

            // 0x0F = ADTS AAC, 0x03/0x04 = MPEG-1/2 Audio (MP3/MP2), 0x11 = LATM AAC
            if matches!(stream_type, 0x0F | 0x03 | 0x04 | 0x11) {
                self.audio_pid = Some(es_pid);
                break;
            }
            i += 5 + es_info_len;
        }
    }

    fn extract_pes_audio(&mut self, payload: &[u8], pusi: bool, out: &mut Vec<u8>) {
        if pusi {
            if payload.len() >= 9 && payload[0] == 0x00 && payload[1] == 0x00 && payload[2] == 0x01
            {
                let header_data_len = payload[8] as usize;
                let data_start = 9 + header_data_len;
                self.pes_started = true;
                if data_start < payload.len() {
                    out.extend_from_slice(&payload[data_start..]);
                }
            }
        } else if self.pes_started {
            out.extend_from_slice(payload);
        }
    }
}

fn psi_section(payload: &[u8], pusi: bool) -> Option<&[u8]> {
    if !pusi || payload.is_empty() {
        return None;
    }
    let pointer = payload[0] as usize;
    let start = 1 + pointer;
    if start < payload.len() {
        Some(&payload[start..])
    } else {
        None
    }
}

/// Heuristic check for MPEG-TS packets (0x47 sync byte at offsets 0, 188, 376).
pub fn looks_like_mpegts(buf: &[u8]) -> bool {
    if buf.len() >= 377 {
        buf[0] == 0x47 && buf[188] == 0x47 && buf[376] == 0x47
    } else if buf.len() >= 189 {
        buf[0] == 0x47 && buf[188] == 0x47
    } else {
        false
    }
}

impl Default for MpegTsAudioDemuxer {
    fn default() -> Self {
        Self::new()
    }
}
