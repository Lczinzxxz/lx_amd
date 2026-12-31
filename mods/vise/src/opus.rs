//! Opus decoding for `vise.audio.*` `.opus` files (PengVIn port).
//!
//! Upstream VISE reads the Ogg container itself (`opus_audio.cpp`) and hands the packets to
//! Windows' Media Foundation Opus decoder. Here the packets come here instead and are decoded
//! with `kodecs-opus`, the same pure-Rust decoder PengVIn uses, so `.opus` sounds need no system
//! library at run time.

use std::panic::{AssertUnwindSafe, catch_unwind};

use kodecs_opus::{Decoder, Mapping};

/// 48 kHz samples one Opus packet can hold at most (120 ms).
const MAX_PACKET_FRAMES: usize = 5760;
const OPUS_RATE: u32 = 48_000;

/// Smooth cubic soft-clipper matching libopus's `opus_pcm_soft_clip` envelope (keeps |x| <= 1.0).
fn soft_clip(samples: &mut [f32]) {
    for s in samples.iter_mut() {
        let x = *s;
        if x.abs() > 1.0 {
            *s = x.signum() * (1.0 - 1.0 / (x.abs() + 1.0).powi(2)).min(1.0);
        }
    }
}

/// Decodes the packets of one mono or stereo Opus stream into 16-bit PCM, the way the Windows
/// decoder does when given the OpusHead: the first `pre_skip` samples are dropped and the
/// header's output gain (`output_gain_q8`, dB in Q7.8) is applied before the samples are
/// soft-clipped into 16 bits, as libopus does.
///
/// `bytes` holds every packet one after another and `sizes` the length of each. At most
/// `out_frames` frames go to `out` (interleaved, `out_frames * channels` samples). Returns the
/// frames written, or -1 for a packet that does not decode or bad arguments.
fn decode(
    channels: usize,
    bytes: &[u8],
    sizes: &[u32],
    pre_skip: usize,
    output_gain_q8: i16,
    out: &mut [i16],
) -> Option<usize> {
    if channels != 1 && channels != 2 {
        return None;
    }
    let out_frames = out.len() / channels;
    let mapping = Mapping::family0(channels as u8).ok()?;
    let mut decoder = Decoder::new(OPUS_RATE, &mapping).ok()?;
    let gain = if output_gain_q8 == 0 {
        1.0_f32
    } else {
        10.0_f64.powf(f64::from(output_gain_q8) / (20.0 * 256.0)) as f32
    };
    let mut pcm = vec![0.0_f32; MAX_PACKET_FRAMES * channels];
    let mut skip = pre_skip;
    let mut written = 0_usize;
    let mut at = 0_usize;
    for &size in sizes {
        if written >= out_frames {
            break; // the stream ends before its packets do
        }
        let end = at.checked_add(size as usize)?;
        let packet = bytes.get(at..end)?;
        at = end;
        if packet.is_empty() {
            return None; // an empty packet would mean "lost": parse_ogg_opus never hands one on
        }
        let frames = decoder.decode_float(packet, &mut pcm).ok()?;
        let block = &mut pcm[..frames * channels];
        if gain != 1.0 {
            for s in block.iter_mut() {
                *s *= gain;
            }
        }
        soft_clip(block);
        let drop = skip.min(frames);
        skip -= drop;
        let take = (frames - drop).min(out_frames - written);
        let src = &block[drop * channels..(drop + take) * channels];
        let dst = &mut out[written * channels..(written + take) * channels];
        for (o, &s) in dst.iter_mut().zip(src) {
            *o = to_i16(s);
        }
        written += take;
    }
    Some(written)
}

/// libopus's float-to-16-bit rule: scale, saturate, round half to even.
fn to_i16(x: f32) -> i16 {
    (x * 32768.0).clamp(-32768.0, 32767.0).round_ties_even() as i16
}

/// C entry point for `opus_audio.cpp` (see [`decode`]).
///
/// # Safety
/// `bytes` must point at `bytes_len` readable bytes, `sizes` at `sizes_len` readable `u32`s and
/// `out` at `out_frames * channels` writable `i16`s (each may be null only when its length is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_opus_decode_s16(
    channels: u32,
    bytes: *const u8,
    bytes_len: usize,
    sizes: *const u32,
    sizes_len: usize,
    pre_skip: u32,
    output_gain_q8: i16,
    out: *mut i16,
    out_frames: usize,
) -> isize {
    if (bytes.is_null() && bytes_len != 0)
        || (sizes.is_null() && sizes_len != 0)
        || (out.is_null() && out_frames != 0)
        || !(1..=2).contains(&channels)
    {
        return -1;
    }
    let channels = channels as usize;
    let Some(out_len) = out_frames.checked_mul(channels) else {
        return -1;
    };
    let bytes = if bytes_len == 0 {
        &[][..]
    } else {
        // SAFETY: the caller guarantees `bytes_len` readable bytes.
        unsafe { std::slice::from_raw_parts(bytes, bytes_len) }
    };
    let sizes = if sizes_len == 0 {
        &[][..]
    } else {
        // SAFETY: the caller guarantees `sizes_len` readable u32s.
        unsafe { std::slice::from_raw_parts(sizes, sizes_len) }
    };
    let out = if out_len == 0 {
        &mut [][..]
    } else {
        // SAFETY: the caller guarantees `out_frames * channels` writable i16s.
        unsafe { std::slice::from_raw_parts_mut(out, out_len) }
    };
    let decoded = catch_unwind(AssertUnwindSafe(|| {
        decode(channels, bytes, sizes, pre_skip as usize, output_gain_q8, out)
    }));
    match decoded {
        Ok(Some(frames)) => isize::try_from(frames).unwrap_or(-1),
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kodecs_opus::{Application, Encoder};

    fn encode_tone(channels: usize, packets: usize) -> (Vec<u8>, Vec<u32>) {
        let mut enc = Encoder::new(OPUS_RATE, channels as u8, Application::Audio).unwrap();
        let mut bytes = Vec::new();
        let mut sizes = Vec::new();
        let mut buf = vec![0u8; 4000];
        let mut t = 0usize;
        for _ in 0..packets {
            let mut pcm = vec![0.0_f32; 960 * channels];
            for f in 0..960 {
                let v = (t as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * (8000.0 / 32768.0);
                for c in 0..channels {
                    pcm[f * channels + c] = v;
                }
                t += 1;
            }
            let n = enc.encode_float(&pcm, &mut buf).unwrap();
            bytes.extend_from_slice(&buf[..n]);
            sizes.push(n as u32);
        }
        (bytes, sizes)
    }

    #[test]
    fn decodes_drops_pre_skip_and_stops_at_requested_length() {
        let (bytes, sizes) = encode_tone(2, 20); // 20 x 960 frames
        let wanted = 20 * 960 - 312 - 100;
        let mut out = vec![0i16; wanted * 2];
        let got = unsafe {
            vise_opus_decode_s16(
                2,
                bytes.as_ptr(),
                bytes.len(),
                sizes.as_ptr(),
                sizes.len(),
                312,
                0,
                out.as_mut_ptr(),
                wanted,
            )
        };
        assert_eq!(got, wanted as isize);
        // A 440 Hz tone at about a quarter of full scale: clearly not silence, never clipped.
        let peak = out.iter().map(|s| i32::from(*s).abs()).max().unwrap();
        assert!(peak > 4000 && peak < 16000, "peak {peak}");
    }

    #[test]
    fn output_gain_scales_the_samples() {
        let (bytes, sizes) = encode_tone(1, 10);
        let frames = 10 * 960 - 312;
        let run = |gain: i16| {
            let mut out = vec![0i16; frames];
            let got = decode(1, &bytes, &sizes, 312, gain, &mut out).unwrap();
            assert_eq!(got, frames);
            out.iter().map(|s| i32::from(*s).abs()).max().unwrap()
        };
        let plain = run(0);
        let louder = run(6 * 256); // +6 dB, about twice as loud
        assert!(louder > plain * 18 / 10 && louder < plain * 22 / 10, "{plain} -> {louder}");
    }

    #[test]
    fn rejects_bad_packets_and_arguments() {
        let mut out = vec![0i16; 960];
        assert_eq!(decode(1, &[0xFF, 0xFF], &[2], 0, 0, &mut out), None);
        assert_eq!(decode(3, &[], &[], 0, 0, &mut out), None);
        // A size past the packet bytes.
        assert_eq!(decode(1, &[0x08], &[5], 0, 0, &mut out), None);
    }
}
