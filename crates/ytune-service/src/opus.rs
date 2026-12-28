// Ogg Opus files (.opus, and .ogg holding Opus) for the local player. rodio's decoders (symphonia
// 0.5) have no Opus decoder, so this reads the Ogg pages itself (RFC 3533 / RFC 7845) and decodes
// the packets with `opus-decoder` (pure Rust, no C library): 48 kHz float samples, mono or stereo.
use rodio::source::SeekError;
use rodio::Source;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::num::NonZero;
use std::path::Path;
use std::time::Duration;

const RATE: u32 = 48_000;
/// Decoded before a seek target so the decoder has settled (RFC 7845 section 4.6: 80 ms).
const PREROLL: u64 = 3840;
/// The longest Opus packet: 120 ms at 48 kHz.
const MAX_FRAME: usize = 5760;

/// Whether `path` is an Ogg stream whose first packet is an Opus header.
pub fn is_ogg_opus(path: &Path) -> bool {
    let mut b = [0u8; 36];
    File::open(path).and_then(|mut f| f.read_exact(&mut b)).is_ok() && &b[..4] == b"OggS" && &b[28..36] == b"OpusHead"
}

struct Page {
    granule: i64,
    serial: u32,
    /// the first packet continues one from the previous page
    cont: bool,
    /// packet pieces: (bytes, ends here)
    parts: Vec<(Vec<u8>, bool)>,
}

/// Reads the page at the reader's position; None at the end of the file. `body`: false skips the
/// packet data (only the header is read).
fn read_page<R: Read + Seek>(r: &mut R, body: bool) -> std::io::Result<Option<Page>> {
    let mut h = [0u8; 27];
    match r.read_exact(&mut h) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    if &h[..4] != b"OggS" {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not an Ogg page"));
    }
    let granule = i64::from_le_bytes(h[6..14].try_into().unwrap());
    let serial = u32::from_le_bytes(h[14..18].try_into().unwrap());
    let mut lacing = vec![0u8; h[26] as usize];
    r.read_exact(&mut lacing)?;
    let total: u64 = lacing.iter().map(|&l| l as u64).sum();
    let mut parts = vec![];
    if body {
        let mut data = vec![0u8; total as usize];
        r.read_exact(&mut data)?;
        let (mut start, mut len) = (0usize, 0usize);
        for &l in &lacing {
            len += l as usize;
            if l < 255 {
                parts.push((data[start..start + len].to_vec(), true));
                start += len;
                len = 0;
            }
        }
        if len > 0 {
            parts.push((data[start..start + len].to_vec(), false));
        }
    } else {
        r.seek(SeekFrom::Current(total as i64))?;
    }
    Ok(Some(Page { granule, serial, cont: h[5] & 1 != 0, parts }))
}

/// The Opus identification header (RFC 7845 section 5.1): channels, pre-skip, output gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub channels: u16,
    pub pre_skip: u64,
    /// linear factor from the Q7.8 dB gain
    pub gain: f32,
}

pub fn parse_head(p: &[u8]) -> Result<Head, String> {
    if p.len() < 19 || &p[..8] != b"OpusHead" || p[8] >> 4 != 0 {
        return Err("not an Opus header".into());
    }
    let channels = p[9] as u16;
    // mapping family 0 is mono / stereo; family 1 with one stream is the same packets
    let single = p[18] == 0 || (p[18] == 1 && p.len() >= 21 && p[19] == 1);
    if !(1..=2).contains(&channels) || !single {
        return Err("multichannel Opus is not supported".into());
    }
    let db = i16::from_le_bytes([p[16], p[17]]) as f32 / 256.0;
    Ok(Head { channels, pre_skip: u16::from_le_bytes([p[10], p[11]]) as u64, gain: 10f32.powf(db / 20.0) })
}

pub struct OpusSource {
    r: BufReader<File>,
    serial: u32,
    head: Head,
    dec: opus_decoder::OpusDecoder,
    /// where the audio pages start
    audio_at: u64,
    /// a packet split over pages
    partial: Vec<u8>,
    /// whole packets of the current page not decoded yet
    packets: std::collections::VecDeque<Vec<u8>>,
    /// decoded samples (interleaved) and how far they were played
    buf: Vec<f32>,
    at: usize,
    /// samples per channel still to drop (pre-skip, or up to a seek target)
    drop: u64,
    total: Option<Duration>,
    done: bool,
    /// decoder panics in a row
    panics: u32,
}

impl OpusSource {
    pub fn open(path: &Path) -> Result<OpusSource, String> {
        let f = File::open(path).map_err(|e| e.to_string())?;
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let mut r = BufReader::new(f);
        let first = read_page(&mut r, true).map_err(|e| e.to_string())?.ok_or("empty file")?;
        let head = parse_head(&first.parts.first().ok_or("no Opus header")?.0)?;
        let serial = first.serial;
        // the comment header (OpusTags) may span pages; audio starts on the page after it ends
        loop {
            let p = read_page(&mut r, true).map_err(|e| e.to_string())?.ok_or("no audio")?;
            if p.serial == serial && p.parts.last().is_some_and(|(_, end)| *end) {
                break;
            }
        }
        let audio_at = r.stream_position().map_err(|e| e.to_string())?;
        let last = last_granule(r.get_mut(), serial, len);
        let total = last.filter(|&g| g as u64 > head.pre_skip).map(|g| Duration::from_secs_f64((g as u64 - head.pre_skip) as f64 / RATE as f64));
        r.seek(SeekFrom::Start(audio_at)).map_err(|e| e.to_string())?;
        let dec = opus_decoder::OpusDecoder::new(RATE, head.channels as usize).map_err(|e| format!("{e:?}"))?;
        Ok(OpusSource { r, serial, head, dec, audio_at, partial: vec![], packets: Default::default(), buf: vec![], at: 0, drop: head.pre_skip, total, done: false, panics: 0 })
    }

    /// The next whole packet of this stream; None at the end.
    fn packet(&mut self) -> Option<Vec<u8>> {
        loop {
            if let Some(p) = self.packets.pop_front() {
                return Some(p);
            }
            let page = read_page(&mut self.r, true).ok()??;
            if page.serial != self.serial {
                continue;
            }
            let mut parts = page.parts.into_iter();
            if page.cont && self.partial.is_empty() {
                // the start of this packet was skipped (a seek): drop the rest of it
                if let Some((_, true)) = parts.next() {
                } else {
                    continue;
                }
            }
            for (bytes, end) in parts {
                self.partial.extend_from_slice(&bytes);
                if end {
                    self.packets.push_back(std::mem::take(&mut self.partial));
                }
            }
        }
    }

    /// Decodes packets until there are samples; false at the end.
    fn fill(&mut self) -> bool {
        let ch = self.head.channels as usize;
        while !self.done {
            let Some(p) = self.packet() else {
                self.done = true;
                break;
            };
            let mut out = vec![0f32; MAX_FRAME * ch];
            // opus-decoder 0.1 can panic on some packets (shift overflow in celt/vq.rs, debug builds):
            // treat it like a broken packet instead of losing the player thread
            let dec = &mut self.dec;
            let n = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dec.decode_float(&p, &mut out, false))) {
                Ok(Ok(n)) => n,
                // a broken packet is skipped (the file goes on)
                Ok(Err(_)) => continue,
                Err(_) => {
                    self.panics += 1;
                    // the decoder state may be gone for good: end the track
                    if self.panics >= 8 {
                        self.done = true;
                    }
                    continue;
                }
            };
            self.panics = 0;
            let skip = (self.drop as usize).min(n);
            self.drop -= skip as u64;
            if skip == n {
                continue;
            }
            out.truncate(n * ch);
            out.drain(..skip * ch);
            if self.head.gain != 1.0 {
                out.iter_mut().for_each(|s| *s *= self.head.gain);
            }
            self.buf = out;
            self.at = 0;
            return true;
        }
        false
    }

    fn seek_to(&mut self, pos: Duration) -> std::io::Result<()> {
        // sample position in the stream (granule positions count the pre-skip)
        let target = (pos.as_secs_f64() * RATE as f64) as u64 + self.head.pre_skip;
        let want = target.saturating_sub(PREROLL);
        // the last page that ends before `want`: decoding starts after it
        self.r.seek(SeekFrom::Start(self.audio_at))?;
        let (mut start_at, mut start_gp) = (self.audio_at, 0u64);
        while let Some(p) = read_page(&mut self.r, false)? {
            if p.serial != self.serial || p.granule < 0 {
                continue;
            }
            if p.granule as u64 > want {
                break;
            }
            start_at = self.r.stream_position()?;
            start_gp = p.granule as u64;
        }
        self.r.seek(SeekFrom::Start(start_at))?;
        self.dec.reset();
        self.partial.clear();
        self.packets.clear();
        self.buf.clear();
        self.at = 0;
        self.done = false;
        self.drop = target.saturating_sub(start_gp).max(if start_at == self.audio_at { self.head.pre_skip } else { 0 });
        Ok(())
    }
}

/// The granule position of the stream's last page: its length in samples (with the pre-skip).
fn last_granule(f: &mut File, serial: u32, len: u64) -> Option<i64> {
    let from = len.saturating_sub(65536);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = vec![];
    f.take(65536).read_to_end(&mut tail).ok()?;
    let mut best = None;
    for i in 0..tail.len().saturating_sub(27) {
        if &tail[i..i + 4] == b"OggS" && tail[i + 4] == 0 && u32::from_le_bytes(tail[i + 14..i + 18].try_into().ok()?) == serial {
            let g = i64::from_le_bytes(tail[i + 6..i + 14].try_into().ok()?);
            if g >= 0 {
                best = Some(g);
            }
        }
    }
    best
}

impl Iterator for OpusSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at >= self.buf.len() && !self.fill() {
            return None;
        }
        let s = self.buf[self.at];
        self.at += 1;
        Some(s)
    }
}

impl Source for OpusSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.head.channels).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.seek_to(pos).map_err(|e| SeekError::Other(std::sync::Arc::new(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An Ogg page (CRC left zero: the reader does not check it).
    fn page(serial: u32, granule: i64, flags: u8, packets: &[&[u8]]) -> Vec<u8> {
        let mut lacing = vec![];
        let mut body = vec![];
        for p in packets {
            let mut n = p.len();
            while n >= 255 {
                lacing.push(255u8);
                n -= 255;
            }
            lacing.push(n as u8);
            body.extend_from_slice(p);
        }
        let mut b = b"OggS\0".to_vec();
        b.push(flags);
        b.extend(granule.to_le_bytes());
        b.extend(serial.to_le_bytes());
        b.extend([0u8; 8]);
        b.push(lacing.len() as u8);
        b.extend(lacing);
        b.extend(body);
        b
    }

    fn head(channels: u8, pre_skip: u16, gain: i16, family: u8) -> Vec<u8> {
        let mut h = b"OpusHead\x01".to_vec();
        h.push(channels);
        h.extend(pre_skip.to_le_bytes());
        h.extend(48000u32.to_le_bytes());
        h.extend(gain.to_le_bytes());
        h.push(family);
        h
    }

    /// The usual Opus silence frame (TOC 0xf8: CELT fullband 20 ms, mono, one frame): 960 samples.
    const SILENT: &[u8] = &[0xf8, 0xff, 0xfe];

    fn file(n: usize, name: &str) -> std::path::PathBuf {
        let mut b = page(7, 0, 2, &[&head(1, 312, 0, 0)]);
        b.extend(page(7, 0, 0, &[b"OpusTags\0\0\0\0\0\0\0\0"]));
        for i in 0..n {
            b.extend(page(7, 312 + 960 * (i as i64 + 1), if i + 1 == n { 4 } else { 0 }, &[SILENT]));
        }
        let p = std::env::temp_dir().join(format!("ytune-opus-{}-{name}.opus", std::process::id()));
        std::fs::write(&p, b).unwrap();
        p
    }

    #[test]
    fn reads_the_header() {
        let h = parse_head(&head(2, 312, 256 * 6, 0)).unwrap();
        assert_eq!((h.channels, h.pre_skip), (2, 312));
        assert!((h.gain - 1.995).abs() < 0.01, "6 dB");
        assert!(parse_head(&head(6, 0, 0, 1)).is_err(), "5.1");
        assert!(parse_head(b"OpusHea").is_err() && parse_head(&head(0, 0, 0, 0)).is_err());
    }

    #[test]
    fn decodes_measures_and_seeks() {
        let p = file(100, "dec");
        assert!(is_ogg_opus(&p));
        let mut s = OpusSource::open(&p).unwrap();
        assert_eq!(s.total_duration(), Some(Duration::from_secs(2)));
        assert_eq!((s.channels().get(), s.sample_rate().get()), (1, 48000));
        let n = s.by_ref().count();
        // 100 frames of 960 less the pre-skip
        assert_eq!(n, 96000 - 312);
        s.try_seek(Duration::from_millis(1500)).unwrap();
        assert_eq!(s.by_ref().count(), 24000, "the last half second");
        s.try_seek(Duration::ZERO).unwrap();
        assert_eq!(s.count(), 96000 - 312);
        std::fs::remove_file(&p).ok();
        let not = std::env::temp_dir().join(format!("ytune-opus-{}-no.ogg", std::process::id()));
        std::fs::write(&not, b"OggS\0\0vorbis-ish file").unwrap();
        assert!(!is_ogg_opus(&not) && OpusSource::open(&not).is_err());
        std::fs::remove_file(&not).ok();
    }

    #[test]
    fn packets_span_pages() {
        let mut c = std::io::Cursor::new([page(1, -1, 0, &[&[9u8; 300]])[..].to_vec(), page(1, 5, 1, &[&[1u8; 10]])].concat());
        // 300 bytes are 255 + 45: one whole packet; a page whose last lacing is 255 leaves it open
        let a = read_page(&mut c, true).unwrap().unwrap();
        assert_eq!((a.parts.len(), a.parts[0].0.len(), a.parts[0].1), (1, 300, true));
        let b = read_page(&mut c, true).unwrap().unwrap();
        assert!(b.cont && b.granule == 5);
        assert!(read_page(&mut c, true).unwrap().is_none());
    }
}
