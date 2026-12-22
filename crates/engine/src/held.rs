use std::{
    collections::VecDeque,
    pin::Pin,
    task::{Context, Poll},
};

use bytes::Bytes;
use peekwire_core::{Header, decode};
use rama::{
    error::BoxError,
    http::{
        Body,
        body::{Frame, SizeHint, StreamingBody, util::BodyExt},
    },
};

/// Larger bodies are passed on as they are, compressed or not.
const MAX_HELD: usize = 16 * 1024 * 1024;

/// A body that was read ahead so that rules can work on it.
pub(crate) struct Held {
    /// Decoded, if it is text and complete.
    pub(crate) text: Option<String>,
    /// There is content, but not as text.
    pub(crate) opaque: bool,
    pub(crate) too_large: bool,
    /// The body as it came.
    pub(crate) original: Body,
}

impl Held {
    pub(crate) fn untouched(body: Body) -> Self {
        Self {
            text: None,
            opaque: !body.is_end_stream(),
            too_large: false,
            original: body,
        }
    }

    pub(crate) async fn read(mut body: Body, headers: &[Header]) -> Self {
        let mut frames = VecDeque::new();
        let mut data = Vec::new();
        let mut is_whole = false;
        while data.len() <= MAX_HELD {
            let Some(frame) = body.frame().await else {
                is_whole = true;
                break;
            };
            if let Ok(frame) = &frame
                && let Some(part) = frame.data_ref()
            {
                data.extend_from_slice(part);
            }
            let is_error = frame.is_err();
            frames.push_back(frame);
            if is_error {
                break;
            }
        }
        let too_large = data.len() > MAX_HELD;
        let is_empty = is_whole && data.is_empty();
        let text = is_whole.then(|| text(data, headers)).flatten();
        Self {
            opaque: text.is_none() && !is_empty,
            text,
            too_large,
            original: Body::new(Replay {
                frames,
                rest: body,
                is_whole,
            }),
        }
    }
}

fn text(data: Vec<u8>, headers: &[Header]) -> Option<String> {
    let encoding: Vec<_> = headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("content-encoding"))
        .map(|h| String::from_utf8_lossy(&h.value))
        .collect();
    let decoded = decode(&data, &encoding.join(","), MAX_HELD).ok()?;
    if decoded.truncated {
        return None;
    }
    String::from_utf8(decoded.data).ok()
}

/// Gives what was read already, and then the rest.
struct Replay {
    frames: VecDeque<Result<Frame<Bytes>, BoxError>>,
    rest: Body,
    is_whole: bool,
}

impl StreamingBody for Replay {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        if let Some(frame) = self.frames.pop_front() {
            return Poll::Ready(Some(frame));
        }
        if self.is_whole {
            return Poll::Ready(None);
        }
        Pin::new(&mut self.rest).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.frames.is_empty() && (self.is_whole || self.rest.is_end_stream())
    }

    fn size_hint(&self) -> SizeHint {
        let frames = self.frames.iter().flatten();
        let held = frames
            .filter_map(|frame| frame.data_ref())
            .map(|data| data.len() as u64)
            .sum();
        if self.is_whole {
            SizeHint::with_exact(held)
        } else {
            longer(self.rest.size_hint(), held)
        }
    }
}

pub(crate) fn longer(hint: SizeHint, by: u64) -> SizeHint {
    let mut longer = SizeHint::new();
    longer.set_lower(hint.lower() + by);
    if let Some(upper) = hint.upper() {
        longer.set_upper(upper + by);
    }
    longer
}
