//! Undoing `Content-Encoding`.

use std::io::Read;

#[derive(Debug, PartialEq, Eq)]
pub struct Decoded {
    pub data: Vec<u8>,
    /// More content follows than the limit allows.
    pub truncated: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    UnknownEncoding(String),
    /// Holds whatever could be decoded before the damage.
    Damaged(Vec<u8>),
}

/// Undo `Content-Encoding`. Stops at `limit` bytes, because a small body can
/// decompress to an enormous one.
pub fn decode(data: &[u8], encoding: &str, limit: usize) -> Result<Decoded, DecodeError> {
    let mut decoded = Decoded {
        data: data.to_vec(),
        truncated: false,
    };
    // The last encoding listed was applied last.
    for name in encoding.split(',').rev() {
        let name = name.trim().to_ascii_lowercase();
        let input = decoded.data.as_slice();
        let next = match name.as_str() {
            "" | "identity" => continue,
            "gzip" | "x-gzip" => read(flate2::read::MultiGzDecoder::new(input), limit),
            // Officially with a zlib wrapper, but many servers leave it out.
            "deflate" => match read(flate2::read::ZlibDecoder::new(input), limit) {
                Err(DecodeError::Damaged(partial)) if partial.is_empty() => {
                    read(flate2::read::DeflateDecoder::new(input), limit)
                }
                result => result,
            },
            "br" => read(brotli::Decompressor::new(input, 4096), limit),
            "zstd" => match zstd::stream::read::Decoder::new(input) {
                Ok(decoder) => read(decoder, limit),
                Err(_) => Err(DecodeError::Damaged(Vec::new())),
            },
            _ => Err(DecodeError::UnknownEncoding(name)),
        }?;
        decoded = Decoded {
            data: next.data,
            truncated: decoded.truncated || next.truncated,
        };
    }
    if decoded.data.len() > limit {
        decoded.data.truncate(limit);
        decoded.truncated = true;
    }
    Ok(decoded)
}

fn read(reader: impl Read, limit: usize) -> Result<Decoded, DecodeError> {
    let mut data = Vec::new();
    // One byte more shows whether the content goes on.
    match reader.take(limit as u64 + 1).read_to_end(&mut data) {
        Ok(_) => {
            let truncated = data.len() > limit;
            data.truncate(limit);
            Ok(Decoded { data, truncated })
        }
        Err(_) => Err(DecodeError::Damaged(data)),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn brotli(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        brotli::CompressorWriter::new(&mut out, 4096, 5, 22)
            .write_all(data)
            .unwrap();
        out
    }

    #[test]
    fn every_encoding_is_undone() {
        let text = b"peek ".repeat(100);
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        zlib.write_all(&text).unwrap();
        let mut raw = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        raw.write_all(&text).unwrap();
        for (encoding, data) in [
            ("identity", text.clone()),
            ("gzip", gzip(&text)),
            ("GZIP", gzip(&text)),
            ("deflate", zlib.finish().unwrap()),
            ("deflate", raw.finish().unwrap()),
            ("br", brotli(&text)),
            ("zstd", zstd::encode_all(text.as_slice(), 3).unwrap()),
            ("gzip, br", brotli(&gzip(&text))),
        ] {
            let decoded = decode(&data, encoding, 10_000).unwrap();
            assert_eq!(decoded.data, text, "{encoding}");
            assert!(!decoded.truncated);
        }
    }

    #[test]
    fn decompression_stops_at_the_limit() {
        let bomb = gzip(&vec![0; 50_000_000]);
        assert!(bomb.len() < 100_000);
        let decoded = decode(&bomb, "gzip", 1000).unwrap();
        assert_eq!((decoded.data.len(), decoded.truncated), (1000, true));
    }

    #[test]
    fn damage_and_unknown_encodings_are_told_apart() {
        let text: Vec<u8> = (0..60_000u32).flat_map(u32::to_le_bytes).collect();
        let whole = gzip(&text);
        let Err(DecodeError::Damaged(partial)) = decode(&whole[..whole.len() / 2], "gzip", 1 << 20)
        else {
            panic!("a cut stream is damaged");
        };
        assert!(!partial.is_empty() && text.starts_with(&partial));
        assert_eq!(
            decode(b"x", "magic", 10),
            Err(DecodeError::UnknownEncoding("magic".into()))
        );
    }
}
