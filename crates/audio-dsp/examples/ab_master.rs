//! Dev-only A/B helper: master a WAV with a film master and print the measurements.
//! Never shipped, never pinned, never called by Poema; the film master runs in-process in the
//! export.
//!
//! ```text
//! cargo run --release -p filmcraft-audio-dsp --example ab_master -- IN.wav OUT.wav TARGET_LUFS CEILING_DBTP [THRESHOLD_DB,RATIO,ATTACK_MS,RELEASE_MS]
//! ```

use filmcraft_audio_dsp::loudness::{LoudnessSummary, measure};
use filmcraft_audio_dsp::master::{FilmDynamics, FilmMaster, master_film};

mod wav {
    use std::io::{self, Read, Write};

    /// Decoded audio: one Vec per channel.
    pub struct Audio {
        pub sample_rate: u32,
        pub channels: Vec<Vec<f32>>,
    }

    fn bad(msg: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
    }

    fn u16_at(b: &[u8], i: usize) -> Option<u16> {
        Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
    }
    fn u32_at(b: &[u8], i: usize) -> Option<u32> {
        Some(u32::from_le_bytes([*b.get(i)?, *b.get(i + 1)?, *b.get(i + 2)?, *b.get(i + 3)?]))
    }

    /// Most samples accepted (per channel × channels): 4 hours of 8 channels at 192 kHz.
    const MAX_SAMPLES: u64 = 4 * 3600 * 192_000 * 8;

    /// Parse a WAV file's bytes.
    pub fn parse(b: &[u8]) -> io::Result<Audio> {
        if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            return Err(bad("not a RIFF/WAVE file"));
        }
        let mut pos = 12usize;
        let mut fmt: Option<(u16, u16, u32, u16)> = None;
        while pos + 8 <= b.len() {
            let id = &b[pos..pos + 4];
            let size = u32_at(b, pos + 4).ok_or_else(|| bad("truncated chunk header"))? as usize;
            let body = pos + 8;
            if id == b"fmt " {
                let f = b.get(body..body + size.min(b.len() - body)).ok_or_else(|| bad("truncated fmt chunk"))?;
                let mut tag = u16_at(f, 0).ok_or_else(|| bad("short fmt chunk"))?;
                let ch = u16_at(f, 2).ok_or_else(|| bad("short fmt chunk"))?;
                let rate = u32_at(f, 4).ok_or_else(|| bad("short fmt chunk"))?;
                let bits = u16_at(f, 14).ok_or_else(|| bad("short fmt chunk"))?;
                if tag == 0xFFFE {
                    tag = u16_at(f, 24).ok_or_else(|| bad("short extensible fmt chunk"))?;
                }
                fmt = Some((tag, ch, rate, bits));
            } else if id == b"data" {
                let (tag, ch, rate, bits) = fmt.ok_or_else(|| bad("data chunk before fmt chunk"))?;
                if ch == 0 || rate == 0 {
                    return Err(bad("zero channels or sample rate"));
                }
                let width = match (tag, bits) {
                    (1, 16) => 2,
                    (1, 24) => 3,
                    (1, 32) | (3, 32) => 4,
                    (3, 64) => 8,
                    _ => return Err(bad("unsupported sample format (PCM 16/24/32 or float 32/64 only)")),
                };
                // A size past the end (streamed writers) means "to the end of the file".
                let avail = b.len().saturating_sub(body);
                let size = if size > avail { avail } else { size };
                let frame = width * ch as usize;
                let frames = size / frame;
                if frames as u64 * ch as u64 > MAX_SAMPLES {
                    return Err(bad("file too long"));
                }
                let mut channels = vec![Vec::with_capacity(frames); ch as usize];
                for f in 0..frames {
                    for (c, out) in channels.iter_mut().enumerate() {
                        let i = body + f * frame + c * width;
                        let s = &b[i..i + width];
                        let v = match (tag, width) {
                            (1, 2) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32_768.0,
                            (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                            (1, 4) => (i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f64 / 2_147_483_648.0) as f32,
                            (3, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                            _ => f64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32,
                        };
                        out.push(v);
                    }
                }
                return Ok(Audio { sample_rate: rate, channels });
            }
            pos = body.saturating_add(size).saturating_add(size & 1);
        }
        Err(bad("no data chunk"))
    }

    pub fn read(path: &std::path::Path) -> io::Result<Audio> {
        let mut b = Vec::new();
        std::fs::File::open(path)?.read_to_end(&mut b)?;
        parse(&b)
    }

    /// Encode planar audio as a 32-bit float WAV.
    pub fn encode_f32(channels: &[Vec<f32>], sample_rate: u32) -> io::Result<Vec<u8>> {
        let nch = channels.len();
        let frames = channels.first().map_or(0, |c| c.len());
        let data_len = frames.checked_mul(nch * 4).filter(|&n| n <= u32::MAX as usize - 64).ok_or_else(|| bad("output too large for WAV"))?;
        let mut out = Vec::with_capacity(data_len + 44);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes());
        out.extend_from_slice(&(nch as u16).to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * nch as u32 * 4).to_le_bytes());
        out.extend_from_slice(&((nch * 4) as u16).to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        for f in 0..frames {
            for c in channels {
                out.extend_from_slice(&c[f].to_le_bytes());
            }
        }
        Ok(out)
    }

    /// Write `bytes` to `path` atomically: a sibling temporary file, flushed, then renamed.
    pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
        let name = path.file_name().ok_or_else(|| bad("output path has no file name"))?;
        let tmp = path.with_file_name(format!(".{}.partial-{}", name.to_string_lossy(), std::process::id()));
        let result = (|| {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn line(name: &str, s: &LoudnessSummary) {
    println!(
        "{name}: I {:.2} LUFS, LRA {:.2} LU, TP {:.2} dBTP, sample peak {:.2} dBFS, max M {:.2}, max S {:.2}",
        s.integrated_lufs, s.loudness_range_lu, s.true_peak_dbtp, s.sample_peak_dbfs, s.max_momentary_lufs, s.max_short_term_lufs
    );
}

fn main() -> std::process::ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 4 {
        eprintln!("usage: ab_master IN.wav OUT.wav TARGET_LUFS CEILING_DBTP [THRESHOLD_DB,RATIO,ATTACK_MS,RELEASE_MS]");
        return std::process::ExitCode::from(1);
    }
    let num = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
    let (Some(target), Some(ceiling)) = (num(&a[2]), num(&a[3])) else {
        eprintln!("target and ceiling must be numbers");
        return std::process::ExitCode::from(1);
    };
    let dynamics = match a.get(4) {
        None => None,
        Some(d) => {
            let v: Vec<f64> = d.split(',').filter_map(num).collect();
            let [threshold_db, ratio, attack_ms, release_ms] = v[..] else {
                eprintln!("dynamics takes four numbers");
                return std::process::ExitCode::from(1);
            };
            Some(FilmDynamics { threshold_db, ratio, attack_ms, release_ms })
        }
    };
    let audio = match wav::read(std::path::Path::new(&a[0])) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{}: {e}", a[0]);
            return std::process::ExitCode::from(1);
        }
    };
    let refs: Vec<&[f32]> = audio.channels.iter().map(|c| c.as_slice()).collect();
    let film = FilmMaster { target_lufs: Some(target), ceiling_dbtp: ceiling, dynamics };
    match master_film(&refs, audio.sample_rate as f64, &film) {
        Ok((out, r)) => {
            line("input ", &r.input);
            line("output", &r.output);
            println!(
                "passes {}, input gain {:.2} dB, limiter ceiling {:.2} dBTP, trim {:.2} dB, bar met: {}",
                r.passes,
                r.input_gain_db,
                r.limiter_ceiling_dbtp,
                r.trim_db,
                r.passes_bar()
            );
            let o: Vec<&[f32]> = out.iter().map(|c| c.as_slice()).collect();
            line("re-measured", &measure(&o, audio.sample_rate as f64));
            match wav::encode_f32(&out, audio.sample_rate).and_then(|b| wav::write_atomic(std::path::Path::new(&a[1]), &b)) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{}: {e}", a[1]);
                    std::process::ExitCode::from(1)
                }
            }
        }
        Err(e) => {
            eprintln!("refused: {e}");
            std::process::ExitCode::from(2)
        }
    }
}
