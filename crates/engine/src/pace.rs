use std::{
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, ready},
    time::Duration,
};

use bytes::Bytes;
use rama::{
    error::BoxError,
    http::{
        Body,
        body::{Frame, SizeHint, StreamingBody},
    },
};
use tokio::time::{Instant, Sleep, sleep_until};

/// Passed on at once. Small enough for progress to look steady.
const PIECE: usize = 4 * 1024;

/// A speed that several bodies share.
#[derive(Clone)]
pub(crate) struct Pace {
    /// Kilobits per second, which is bits per millisecond. Zero for no limit.
    kbps: u32,
    /// When everything promised so far has passed.
    free: Arc<Mutex<Instant>>,
}

impl Pace {
    pub(crate) fn new(kbps: u32) -> Self {
        Self {
            kbps,
            free: Arc::new(Mutex::new(Instant::now())),
        }
    }

    /// When a piece of this size has arrived.
    fn reserve(&self, bytes: usize) -> Instant {
        let time = Duration::from_secs_f64(bytes as f64 * 8.0 / f64::from(self.kbps) / 1000.0);
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        *free = (*free).max(Instant::now()) + time;
        *free
    }

    pub(crate) fn apply(&self, body: Body) -> Body {
        if self.kbps == 0 {
            return body;
        }
        Body::new(Paced {
            inner: body,
            pace: self.clone(),
            held: Bytes::new(),
            piece: None,
        })
    }
}

/// A body that arrives at a limited speed.
struct Paced {
    inner: Body,
    pace: Pace,
    /// Was read, but is not due yet.
    held: Bytes,
    piece: Option<(Bytes, Pin<Box<Sleep>>)>,
}

impl StreamingBody for Paced {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        loop {
            if let Some((_, due)) = &mut self.piece {
                ready!(due.as_mut().poll(cx));
                let piece = self.piece.take().map(|(data, _)| Ok(Frame::data(data)));
                return Poll::Ready(piece);
            }
            if !self.held.is_empty() {
                let end = self.held.len().min(PIECE);
                let piece = self.held.split_to(end);
                let due = self.pace.reserve(piece.len());
                self.piece = Some((piece, Box::pin(sleep_until(due))));
                continue;
            }
            match ready!(Pin::new(&mut self.inner).poll_frame(cx)) {
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(data) => self.held = data,
                    Err(other) => return Poll::Ready(Some(Ok(other))),
                },
                other => return Poll::Ready(other),
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.held.is_empty() && self.piece.is_none() && self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let waiting = self.held.len() + self.piece.as_ref().map_or(0, |(data, _)| data.len());
        crate::held::longer(self.inner.size_hint(), waiting as u64)
    }
}
