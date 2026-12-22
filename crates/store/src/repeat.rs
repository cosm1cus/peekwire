//! Turning a recorded request back into one that can be sent.

use peekwire_engine::{Direction, Header, OutgoingRequest};

use crate::flow::{ContentNote, Flow, FlowKind};

/// Larger bodies cannot be edited as text.
const MAX_EDITABLE: usize = 4 * 1024 * 1024;

/// The body of a request that is about to be edited.
#[derive(Debug, PartialEq, Eq)]
pub enum Draft {
    /// Decoded. `Content-Encoding` is gone from the headers.
    Text(String),
    /// Can only be sent as it is.
    Opaque,
}

impl Flow {
    /// The same request again.
    pub fn to_request(&self) -> Result<OutgoingRequest, String> {
        if self.kind != FlowKind::Http {
            return Err("only HTTP requests can be sent again".to_owned());
        }
        if self.request_body.is_partial() {
            return Err("the body of this request was not kept in full".to_owned());
        }
        Ok(OutgoingRequest {
            method: self.method.clone(),
            url: self.url.clone(),
            headers: if self.request_body.decoded {
                without_encoding(&self.request_headers)
            } else {
                self.request_headers.clone()
            },
            body: self.request_body.data().to_vec().into(),
            http1_only: self.request_version.starts_with("HTTP/1"),
        })
    }

    /// The same request, ready to be edited.
    pub fn to_draft(&self) -> Result<(OutgoingRequest, Draft), String> {
        let mut request = self.to_request()?;
        let content = self.raw_content(Direction::ToServer).decode(MAX_EDITABLE);
        let text = String::from_utf8(content.data).ok();
        Ok(match text.filter(|_| content.note == ContentNote::Whole) {
            Some(text) => {
                request.headers = without_encoding(&request.headers);
                (request, Draft::Text(text))
            }
            None => (request, Draft::Opaque),
        })
    }
}

fn without_encoding(headers: &[Header]) -> Vec<Header> {
    let is_other = |h: &&Header| !h.name.eq_ignore_ascii_case("content-encoding");
    headers.iter().filter(is_other).cloned().collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use peekwire_engine::FlowId;

    use super::*;

    #[test]
    fn compressed_bodies_are_edited_as_text_and_repeated_as_they_were() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        encoder.write_all(b"hi").unwrap();
        let data = encoder.finish().unwrap();
        let mut flow = Flow::new(FlowId(1), FlowKind::Http, "POST", "https://a.b/".into());
        flow.request_headers = vec![Header {
            name: "Content-Encoding".into(),
            value: "gzip".into(),
        }];
        flow.request_body.push(&data, 1000);

        let again = flow.to_request().unwrap();
        assert_eq!((again.body.as_ref(), again.headers.len()), (&data[..], 1));
        let (draft, body) = flow.to_draft().unwrap();
        assert_eq!((draft.headers.len(), body), (0, Draft::Text("hi".into())));

        flow.request_headers.clear();
        assert_eq!(flow.to_draft().unwrap().1, Draft::Opaque);
        flow.request_body.push(b"more", 0);
        assert!(flow.to_request().is_err());
    }
}
