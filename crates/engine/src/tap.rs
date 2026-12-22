use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
};

use bytes::Bytes;
use rama::{
    error::BoxError,
    http::{
        Body,
        body::{Frame, SizeHint, StreamingBody},
    },
};

use crate::{
    change::headers,
    event::{BodyOutcome, Direction, Event, FlowId, Recorder},
};

/// Passes a body on unchanged and records its content and its end.
///
/// HTTP implementations stop reading once they know that nothing follows, so
/// the end is recorded as soon as it is known, not only when it is read.
pub(crate) struct Tap {
    inner: Body,
    recorder: Arc<dyn Recorder>,
    id: FlowId,
    direction: Direction,
    ended: bool,
}

impl Tap {
    pub(crate) fn new(
        inner: Body,
        recorder: Arc<dyn Recorder>,
        id: FlowId,
        direction: Direction,
    ) -> Self {
        let mut tap = Self {
            inner,
            recorder,
            id,
            direction,
            ended: false,
        };
        tap.end_if_known();
        tap
    }

    fn end_if_known(&mut self) {
        if self.inner.is_end_stream() {
            self.end(BodyOutcome::Complete);
        }
    }

    fn end(&mut self, outcome: BodyOutcome) {
        if !self.ended {
            self.ended = true;
            self.recorder.record(Event::BodyEnd {
                id: self.id,
                direction: self.direction,
                outcome,
            });
        }
    }
}

impl StreamingBody for Tap {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let frame = ready!(Pin::new(&mut self.inner).poll_frame(cx));
        match &frame {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    self.recorder.record(Event::BodyChunk {
                        id: self.id,
                        direction: self.direction,
                        data: data.clone(),
                    });
                }
                if let Some(trailers) = frame.trailers_ref() {
                    self.recorder.record(Event::Trailers {
                        id: self.id,
                        direction: self.direction,
                        headers: headers(trailers),
                    });
                }
                self.end_if_known();
            }
            Some(Err(_)) => self.end(BodyOutcome::Error),
            None => self.end(BodyOutcome::Complete),
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.end(BodyOutcome::Aborted);
    }
}
