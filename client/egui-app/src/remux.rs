//! WebM Opus (what YouTube serves) into Ogg Opus, packet for packet: no re-encode, and Ogg takes standard tags where
//! WebM's are barely read by anything.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

/// Stereo, 312 samples of pre-skip (libopus's usual), 48 kHz: for a file whose header did not survive the demuxer.
const DEFAULT_HEAD: [u8; 19] = [b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 2, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0, 0, 0];

fn tags() -> Vec<u8> {
    let vendor = b"Serafin";
    let mut v = b"OpusTags".to_vec();
    v.extend((vendor.len() as u32).to_le_bytes());
    v.extend(vendor);
    v.extend(0u32.to_le_bytes());
    v
}

pub fn webm_opus_to_ogg(src: &Path, dst: &Path) -> Result<(), String> {
    use ogg::writing::{PacketWriteEndInfo, PacketWriter};
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let mss = MediaSourceStream::new(Box::new(File::open(src).map_err(|x| e(&x))?), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    hint.with_extension("webm");
    let mut reader = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|x| e(&x))?;
    let track = reader.default_track(TrackType::Audio).ok_or("no audio track")?;
    let id = track.id;
    let head = match track.codec_params.as_ref() {
        Some(CodecParameters::Audio(p)) => p.extra_data.as_deref().filter(|d| d.starts_with(b"OpusHead")).map(<[u8]>::to_vec),
        _ => None,
    }
    .unwrap_or_else(|| DEFAULT_HEAD.to_vec());
    let mut w = PacketWriter::new(BufWriter::new(File::create(dst).map_err(|x| e(&x))?));
    let serial = 0x5e7a_f1u32;
    w.write_packet(head, serial, PacketWriteEndInfo::EndPage, 0).map_err(|x| e(&x))?;
    w.write_packet(tags(), serial, PacketWriteEndInfo::EndPage, 0).map_err(|x| e(&x))?;
    // Granule positions count 48 kHz samples, pre-skip included; a packet is written once the next is known, so the
    // last one can end the stream.
    let (mut granule, mut held): (u64, Option<Vec<u8>>) = (0, None);
    while let Some(p) = reader.next_packet().map_err(|x| e(&x))? {
        if p.track_id != id {
            continue;
        }
        if let Some(prev) = held.take() {
            w.write_packet(prev, serial, PacketWriteEndInfo::NormalPacket, granule).map_err(|x| e(&x))?;
        }
        granule += opus::packet::get_nb_samples(&p.data, 48_000).map_err(|x| e(&x))? as u64;
        held = Some(p.data.to_vec());
    }
    let last = held.ok_or("no audio in the file")?;
    w.write_packet(last, serial, PacketWriteEndInfo::EndStream, granule).map_err(|x| e(&x))?;
    w.into_inner().into_inner().map_err(|x| e(&x.error()))?.sync_all().map_err(|x| e(&x))
}
