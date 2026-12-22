use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyState {
    /// Nothing has ended the body yet.
    #[default]
    Open,
    Complete,
    /// Cut off by an error or a closed connection.
    Broken,
}

/// The recorded bytes of a message, as they were on the wire.
#[derive(Debug, Clone, Default)]
pub struct Body {
    pub(crate) data: Vec<u8>,
    /// Bytes seen, including those not kept.
    pub size: u64,
    pub state: BodyState,
    /// The content was removed later to free memory.
    pub evicted: bool,
    /// `Content-Encoding` was already undone, as in every HAR file.
    pub decoded: bool,
    /// The file this came from did not hold everything.
    pub missing: bool,
}

impl Body {
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Whether some of the content was not kept.
    pub fn is_partial(&self) -> bool {
        self.evicted || self.missing || (!self.decoded && self.data.len() as u64 != self.size)
    }

    /// Returns how many bytes were kept.
    pub(crate) fn push(&mut self, chunk: &[u8], limit: usize) -> usize {
        self.size += chunk.len() as u64;
        // Once something was left out, later bytes would not follow on.
        let contiguous = !self.evicted && self.data.len() as u64 + chunk.len() as u64 == self.size;
        let kept = if contiguous {
            chunk.len().min(limit.saturating_sub(self.data.len()))
        } else {
            0
        };
        self.data.extend_from_slice(&chunk[..kept]);
        kept
    }

    /// Returns how many bytes were freed.
    pub(crate) fn evict(&mut self) -> usize {
        let freed = self.data.len();
        if freed > 0 {
            self.data = Vec::new();
            self.evicted = true;
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_keeps_only_a_contiguous_start() {
        let mut body = Body::default();
        assert_eq!(body.push(b"abc", 5), 3);
        assert_eq!(body.push(b"def", 5), 2);
        assert_eq!(body.push(b"g", 5), 0);
        assert_eq!((body.data(), body.size), (&b"abcde"[..], 7));
        assert!(body.is_partial());

        let mut body = Body::default();
        body.push(b"abc", 5);
        assert_eq!(body.evict(), 3);
        assert_eq!(body.push(b"d", 5), 0, "the start is gone");
        assert_eq!(body.size, 4);
    }
}
