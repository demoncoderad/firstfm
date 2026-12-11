use crate::models::Scrobble;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use qrcode::{render::unicode, QrCode};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct CompactRow<'a>(Uuid, &'a str, &'a str, Option<&'a str>, Option<i64>, i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrFrame {
    pub part: usize,
    pub total: usize,
    pub payload: String,
}

/// Compresses scrobbles into `firstfm://v1/<part>/<total>/<deflate_base64url>` frames.
pub fn encode_qr_chunks(
    scrobbles: &[Scrobble],
    max_chunk_chars: usize,
) -> Result<Vec<String>, String> {
    let rows: Vec<CompactRow> = scrobbles
        .iter()
        .map(|s| {
            CompactRow(
                s.id,
                &s.track,
                &s.artist,
                s.album.as_deref(),
                s.duration_ms,
                s.played_at,
            )
        })
        .collect();

    let json = serde_json::to_vec(&rows).map_err(|e| e.to_string())?;

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(&json).map_err(|e| e.to_string())?;
    let compressed = encoder.finish().map_err(|e| e.to_string())?;

    let encoded = URL_SAFE_NO_PAD.encode(compressed);
    let chunk_size = max_chunk_chars.max(128);
    let parts: Vec<&str> = encoded
        .as_bytes()
        .chunks(chunk_size)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();

    if parts.is_empty() {
        return Ok(vec!["firstfm://v1/1/1/".to_string()]);
    }

    let total = parts.len();
    Ok(parts
        .into_iter()
        .enumerate()
        .map(|(i, part)| format!("firstfm://v1/{}/{}/{}", i + 1, total, part))
        .collect())
}

/// Parses a scanned `firstfm://v1/<part>/<total>/<payload>` string into its components.
pub fn parse_qr_frame(raw: &str) -> Result<QrFrame, String> {
    let body = raw
        .trim()
        .strip_prefix("firstfm://v1/")
        .ok_or_else(|| "Invalid QR prefix: expected firstfm://v1/".to_string())?;

    let mut segments = body.splitn(3, '/');
    let part: usize = segments
        .next()
        .ok_or("Missing part number")?
        .parse()
        .map_err(|_| "Invalid part number")?;
    let total: usize = segments
        .next()
        .ok_or("Missing total count")?
        .parse()
        .map_err(|_| "Invalid total count")?;
    let payload = segments
        .next()
        .ok_or("Missing payload segment")?
        .to_string();

    if part == 0 || part > total {
        return Err(format!("Out-of-range frame {part}/{total}"));
    }

    Ok(QrFrame {
        part,
        total,
        payload,
    })
}

/// Decodes a reassembled Base64url payload back into `Scrobble` records.
pub fn decode_qr_payload(assembled_b64: &str) -> Result<Vec<Scrobble>, String> {
    let compressed = URL_SAFE_NO_PAD
        .decode(assembled_b64)
        .map_err(|e| e.to_string())?;

    let mut decoder = DeflateDecoder::new(&compressed[..]);
    let mut json = Vec::new();
    decoder.read_to_end(&mut json).map_err(|e| e.to_string())?;

    let rows: Vec<(Uuid, String, String, Option<String>, Option<i64>, i64)> =
        serde_json::from_slice(&json).map_err(|e| e.to_string())?;

    Ok(rows
        .into_iter()
        .map(
            |(id, track, artist, album, duration_ms, played_at)| Scrobble {
                id,
                track,
                artist,
                album,
                duration_ms,
                played_at,
                source: "qr-dump".to_string(),
            },
        )
        .collect())
}

/// Renders a QR payload using half-block Unicode characters for terminal display.
pub fn render_terminal_qr(payload: &str) -> Result<String, String> {
    let code = QrCode::new(payload.as_bytes()).map_err(|e| e.to_string())?;
    Ok(code
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_qr_encoding() {
        let scrobbles = vec![Scrobble {
            id: Uuid::now_v7(),
            track: "All My Friends".into(),
            artist: "LCD Soundsystem".into(),
            album: Some("Sound of Silver".into()),
            duration_ms: Some(462_000),
            played_at: 1_764_940_000,
            source: "guest-client".into(),
        }];

        let chunks = encode_qr_chunks(&scrobbles, 900).unwrap();
        assert_eq!(chunks.len(), 1);

        let frame = parse_qr_frame(&chunks[0]).unwrap();
        assert_eq!(frame.part, 1);
        assert_eq!(frame.total, 1);

        let decoded = decode_qr_payload(&frame.payload).unwrap();
        assert_eq!(decoded[0].id, scrobbles[0].id);
        assert_eq!(decoded[0].track, "All My Friends");
        assert_eq!(decoded[0].source, "qr-dump");
    }
}
