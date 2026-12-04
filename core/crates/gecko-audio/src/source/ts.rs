//! Just enough MPEG-TS to play HLS audio: find the audio stream through the
//! PAT and PMT and hand back its elementary stream (AAC as ADTS, or MP3),
//! which the decoder reads like a plain `.aac`/`.mp3` file.

use std::io;

const PACKET: usize = 188;

/// Stream types we can decode.
fn audio_type(t: u8) -> bool {
    matches!(t, 0x0F | 0x03 | 0x04)
}

/// Demuxer state, kept across segments (the PIDs don't change).
#[derive(Default)]
pub struct TsDemux {
    pmt_pid: Option<u16>,
    audio_pid: Option<u16>,
    /// Bytes of a packet split across two segments.
    carry: Vec<u8>,
    /// The PMT listed only streams we can't play (AC-3, LATM…).
    unsupported: Option<u8>,
}

impl TsDemux {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// TS packets start with 0x47 every 188 bytes.
    #[must_use]
    pub fn looks_like_ts(d: &[u8]) -> bool {
        d.len() >= PACKET * 2 && d[0] == 0x47 && d[PACKET] == 0x47
            || d.len() >= PACKET && d.len() < PACKET * 2 && d[0] == 0x47
    }

    /// Feed a segment; returns the audio elementary stream it carried.
    ///
    /// # Errors
    /// If the transport stream is malformed.
    pub fn push(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(data.len());
        let mut buf = std::mem::take(&mut self.carry);
        buf.extend_from_slice(data);
        let mut i = 0;
        while i + PACKET <= buf.len() {
            if buf[i] != 0x47 {
                // Lost sync: find the next packet start.
                i += 1;
                continue;
            }
            self.packet(&buf[i..i + PACKET], &mut out);
            i += PACKET;
        }
        self.carry = buf[i..].to_vec();
        if out.is_empty() && self.audio_pid.is_none() {
            if let Some(t) = self.unsupported {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("this stream's audio (MPEG-TS type 0x{t:02x}) is not supported"),
                ));
            }
        }
        Ok(out)
    }

    fn packet(&mut self, p: &[u8], out: &mut Vec<u8>) {
        let start = p[1] & 0x40 != 0;
        let pid = (u16::from(p[1] & 0x1f) << 8) | u16::from(p[2]);
        let afc = (p[3] >> 4) & 0x3;
        let mut off = 4;
        if afc & 0x2 != 0 {
            off += 1 + p[4] as usize;
        }
        if afc & 0x1 == 0 || off >= PACKET {
            return;
        }
        let payload = &p[off..];
        if pid == 0 {
            if let Some(sec) = section(payload, start) {
                // PAT: first program's PMT.
                let mut j = 8;
                while j + 4 <= sec.len().saturating_sub(4) {
                    let program = u16::from_be_bytes([sec[j], sec[j + 1]]);
                    let pmt = (u16::from(sec[j + 2] & 0x1f) << 8) | u16::from(sec[j + 3]);
                    if program != 0 {
                        self.pmt_pid = Some(pmt);
                        break;
                    }
                    j += 4;
                }
            }
        } else if Some(pid) == self.pmt_pid && self.audio_pid.is_none() {
            if let Some(sec) = section(payload, start) {
                if sec.len() < 12 {
                    return;
                }
                let info_len = ((usize::from(sec[10]) & 0x0f) << 8) | usize::from(sec[11]);
                let mut j = 12 + info_len;
                let end = sec.len().saturating_sub(4);
                while j + 5 <= end {
                    let t = sec[j];
                    let epid = (u16::from(sec[j + 1] & 0x1f) << 8) | u16::from(sec[j + 2]);
                    let es_len = ((usize::from(sec[j + 3]) & 0x0f) << 8) | usize::from(sec[j + 4]);
                    if audio_type(t) {
                        self.audio_pid = Some(epid);
                        break;
                    }
                    if matches!(t, 0x11 | 0x81 | 0x87 | 0x06) && self.unsupported.is_none() {
                        self.unsupported = Some(t);
                    }
                    j += 5 + es_len;
                }
            }
        } else if Some(pid) == self.audio_pid {
            if start {
                // PES header: 00 00 01, stream id, length, flags, header length.
                if payload.len() >= 9 && payload[..3] == [0, 0, 1] {
                    let skip = 9 + payload[8] as usize;
                    if skip < payload.len() {
                        out.extend_from_slice(&payload[skip..]);
                    }
                }
            } else {
                out.extend_from_slice(payload);
            }
        }
    }
}

/// A PSI section from a packet that starts one (we only need short tables).
fn section(payload: &[u8], start: bool) -> Option<&[u8]> {
    if !start || payload.is_empty() {
        return None;
    }
    let pointer = payload[0] as usize;
    let sec = payload.get(1 + pointer..)?;
    if sec.len() < 3 {
        return None;
    }
    let len = ((usize::from(sec[1]) & 0x0f) << 8) | usize::from(sec[2]);
    sec.get(..3 + len)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn packet(pid: u16, start: bool, payload: &[u8]) -> Vec<u8> {
        let [hi, lo] = pid.to_be_bytes();
        let mut p = vec![0x47, (u8::from(start) << 6) | hi, lo];
        let room = PACKET - 4;
        if payload.len() >= room {
            p.push(0x10);
            p.extend_from_slice(&payload[..room]);
        } else {
            // Adaptation field stuffing to fill the packet.
            let stuff = room - payload.len();
            p.push(0x30);
            p.push(u8::try_from(stuff - 1).unwrap());
            if stuff > 1 {
                p.push(0);
                p.extend(std::iter::repeat_n(0xff, stuff - 2));
            }
            p.extend_from_slice(payload);
        }
        assert_eq!(p.len(), PACKET);
        p
    }

    /// A TS stream carrying `es` on PID 0x101 as stream type `t`.
    pub fn mux(es: &[u8], t: u8) -> Vec<u8> {
        let mut out = Vec::new();
        // PAT → program 1 at PID 0x100.
        let pat = [
            0u8, 0x00, 0xB0, 13, 0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00, 0, 0, 0, 0,
        ];
        out.extend(packet(0, true, &pat));
        // PMT: one stream of type t at PID 0x101.
        let pmt = [
            0u8, 0x02, 0xB0, 18, 0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0, t, 0xE1, 0x01, 0xF0, 0, 0,
            0, 0, 0,
        ];
        out.extend(packet(0x100, true, &pmt));
        let mut pes = vec![0, 0, 1, 0xC0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1];
        pes.extend_from_slice(es);
        let mut first = true;
        for chunk in pes.chunks(PACKET - 4) {
            out.extend(packet(0x101, first, chunk));
            first = false;
        }
        out
    }

    #[test]
    fn pulls_out_audio() {
        let es: Vec<u8> = (0..1000u32).map(|i| (i % 253) as u8).collect();
        let ts = mux(&es, 0x0F);
        assert!(TsDemux::looks_like_ts(&ts));
        let mut d = TsDemux::new();
        // Split mid-packet, as segment boundaries can.
        let mut got = d.push(&ts[..500]).unwrap();
        got.extend(d.push(&ts[500..]).unwrap());
        assert_eq!(got, es);
    }

    #[test]
    fn says_when_audio_is_unsupported() {
        let ts = mux(&[1, 2, 3], 0x81);
        assert!(TsDemux::new().push(&ts).is_err());
    }
}
