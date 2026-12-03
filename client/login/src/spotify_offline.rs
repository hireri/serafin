//! Spotify downloads: the file exactly as Spotify serves it (still encrypted) plus its audio key, wrapped so it only opens
//! for the account that downloaded it. They play without a connection; decrypted audio is never written to disk.
//!
//! `<data>/downloads/spotify/<id>.sp` is the encrypted file, `<id>.key` is one byte (1 = Ogg Vorbis with Spotify's
//! header, 0 = plain), the wrapped key and four check bytes that tell a wrong account from a broken file.

use crate::spotify::Login;
use librespot_audio::{AudioDecrypt, AudioFile};
use librespot_core::{audio_key::AudioKey, session::Session, SpotifyId, SpotifyUri};
use librespot_metadata::audio::{AudioFileFormat, AudioFiles, AudioItem};
use librespot_playback::decoder::{AudioDecoder, AudioPacket, SymphoniaDecoder};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;

/// Spotify's own header before the Ogg stream; its loudness values sit at 144..160.
const OGG_HEADER_END: usize = 0xa7;
const FORMATS: [AudioFileFormat; 6] = [
    AudioFileFormat::OGG_VORBIS_320,
    AudioFileFormat::MP3_320,
    AudioFileFormat::MP3_256,
    AudioFileFormat::OGG_VORBIS_160,
    AudioFileFormat::MP3_160,
    AudioFileFormat::OGG_VORBIS_96,
];

fn dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("METROLIST_DATA")?).join("downloads").join("spotify"))
}

fn paths(id: &str) -> Option<(PathBuf, PathBuf)> {
    let d = dir()?;
    id.chars().all(|c| c.is_ascii_alphanumeric()).then(|| (d.join(format!("{id}.sp")), d.join(format!("{id}.key"))))
}

/// The key is XORed with a pad only the downloading account derives, so it is useless to anyone else.
fn pad(username: &str, id: &str) -> [u8; 16] {
    let h = Sha256::new().chain_update(b"serafin-download\0").chain_update(username).chain_update(b"\0").chain_update(id).finalize();
    h[..16].try_into().unwrap()
}

fn check(key: &[u8; 16]) -> [u8; 4] {
    Sha256::digest(key)[..4].try_into().unwrap()
}

fn wrap(username: &str, id: &str, key: &[u8; 16]) -> [u8; 16] {
    let p = pad(username, id);
    std::array::from_fn(|i| key[i] ^ p[i])
}

pub fn exists(id: &str) -> bool {
    paths(id).is_some_and(|(sp, key)| sp.exists() && key.exists())
}

/// Saves track `id` for offline play, reusing the streaming cache's copy if there is one.
pub async fn download(session: &Session, login: &Login, id: &str) -> Result<(), String> {
    let (sp, key_path) = paths(id).ok_or("bad track id")?;
    if exists(id) {
        return Ok(());
    }
    let username = login.credentials.username.as_deref().ok_or("Sign in to Spotify again")?;
    let uri = SpotifyUri::from_uri(&format!("spotify:track:{id}")).map_err(|e| e.to_string())?;
    let mut item = AudioItem::get_file(session, uri).await.map_err(|e| format!("Spotify: {e}"))?;
    // Like the player: a track without files in this market plays one of its relinked versions.
    if item.files.is_empty() {
        for alt in item.alternatives.take().map(|t| t.0).unwrap_or_default() {
            match AudioItem::get_file(session, alt).await {
                Ok(a) if a.availability.is_ok() && !a.files.is_empty() => {
                    item = a;
                    break;
                }
                _ => {}
            }
        }
    }
    item.availability.as_ref().map_err(|e| format!("Spotify can't play this track: {e}"))?;
    let track: SpotifyId = (&item.track_id).try_into().map_err(|_| "bad track id")?;
    let (format, file_id) = FORMATS.iter().find_map(|f| Some((*f, *item.files.get(f)?))).ok_or("Spotify has no downloadable copy of this track")?;
    let key = session.audio_key().request(track, file_id).await.map_err(|e| format!("Spotify key: {e}"))?;
    let file = AudioFile::open(session, file_id, 40 * 1024).await.map_err(|e| format!("Spotify: {e}"))?;
    if let Ok(c) = file.get_stream_loader_controller() {
        c.set_stream_mode();
    }
    // Blocking reads: this runs on a connection's own thread, not a runtime worker.
    let mut bytes = Vec::new();
    let mut file = file;
    file.read_to_end(&mut bytes).map_err(|e| format!("Spotify download: {e}"))?;
    std::fs::create_dir_all(sp.parent().unwrap()).map_err(|e| e.to_string())?;
    let part = sp.with_extension("part");
    std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, &sp)).map_err(|e| e.to_string())?;
    let mut meta = vec![AudioFiles::is_ogg_vorbis(format) as u8];
    meta.extend(wrap(username, id, &key.0));
    meta.extend(check(&key.0));
    std::fs::write(&key_path, meta).map_err(|e| e.to_string())?;
    // The streaming cache also saves the finished file (a moment later when it was just fetched): the download is that copy now.
    if let Some(cache) = session.cache() {
        for _ in 0..30 {
            if cache.remove_file(file_id).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    Ok(())
}

pub fn remove(id: &str) {
    if let Some((sp, key)) = paths(id) {
        let _ = std::fs::remove_file(sp);
        let _ = std::fs::remove_file(key);
    }
}

/// The decrypted stream in memory (never on disk), ready for the decoder, and the track's loudness gain and peak.
fn open(login: Option<&Login>, id: &str) -> Result<(Vec<u8>, Option<(f64, f64)>), String> {
    let (sp, key_path) = paths(id).ok_or("bad track id")?;
    let meta = std::fs::read(key_path).map_err(|e| e.to_string())?;
    let [ogg, rest @ ..] = &meta[..] else { return Err("broken download".into()) };
    let (wrapped, sum) = rest.split_at_checked(16).ok_or("broken download")?;
    let username = login.and_then(|l| l.credentials.username.as_deref()).ok_or("Sign in to Spotify to play your Spotify downloads")?;
    let key = wrap(username, id, wrapped.try_into().unwrap());
    if check(&key) != sum {
        return Err("This download belongs to another Spotify account".into());
    }
    let mut plain = Vec::new();
    AudioDecrypt::new(Some(AudioKey(key)), std::fs::File::open(sp).map_err(|e| e.to_string())?).read_to_end(&mut plain).map_err(|e| e.to_string())?;
    if *ogg == 0 {
        return Ok((plain, None));
    }
    let f = |i: usize| plain.get(i..i + 4).map_or(0., |b| f32::from_le_bytes(b.try_into().unwrap()) as f64);
    let loudness = (f(144), f(148));
    Ok((plain.split_off(OGG_HEADER_END.min(plain.len())), Some(loudness)))
}

/// Streams a download to `conn` like the online player does: `OK`, then 44.1 kHz stereo f32le.
pub fn play(conn: &mut TcpStream, login: Option<&Login>, id: &str, start_ms: u32, gain: Option<f64>) -> Result<(), String> {
    let (bytes, loudness) = open(login, id)?;
    let mut decoder = SymphoniaDecoder::new(Cursor::new(bytes), Default::default()).map_err(|e| e.to_string())?;
    if start_ms > 0 {
        decoder.seek(start_ms).map_err(|e| e.to_string())?;
    }
    // librespot's basic track normalisation: the pregain on top of Spotify's gain, kept under the peak.
    let factor = match (gain, loudness) {
        (Some(pre), Some((track_gain, peak))) => {
            let f = 10f64.powf((track_gain + pre) / 20.);
            if peak > 0. && f * peak > 1. { 1. / peak } else { f }
        }
        _ => 1.,
    };
    conn.write_all(b"OK\n").map_err(|e| e.to_string())?;
    while let Some((_, packet)) = decoder.next_packet().map_err(|e| e.to_string())? {
        let AudioPacket::Samples(samples) = packet else { continue };
        let bytes: Vec<u8> = samples.iter().flat_map(|s| ((s * factor) as f32).to_le_bytes()).collect();
        if conn.write_all(&bytes).is_err() {
            break; // the app hung up (seek, skip)
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn wrap_roundtrip_and_wrong_account() {
        let key = [7u8; 16];
        let w = super::wrap("alice", "abc", &key);
        assert_ne!(w, key);
        assert_eq!(super::wrap("alice", "abc", &w), key);
        assert_ne!(super::check(&super::wrap("bob", "abc", &w)), super::check(&key));
        assert!(super::paths("../x").is_none());
    }
}
