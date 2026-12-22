use bytes::Bytes;

/// One header line, spelled as it was on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: Bytes,
}

impl Header {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: Bytes::from(value.into()),
        }
    }

    fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }
}

/// A request while rules work on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// Absolute.
    pub url: String,
    pub headers: Vec<Header>,
    /// Decoded text. `None` stands for a body that is passed on as it is:
    /// because nobody asked for it, or because it is binary or too large.
    pub body: Option<String>,
}

/// A response while rules work on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<Header>,
    /// As in [`Request`].
    pub body: Option<String>,
}

pub fn find<'a>(headers: &'a [Header], name: &str) -> Option<&'a Header> {
    headers.iter().find(|h| h.is(name))
}

/// Give a header one value. It keeps its place, and its spelling if only the
/// case differs.
pub fn set(headers: &mut Vec<Header>, name: &str, value: &str) {
    let value = Bytes::copy_from_slice(value.as_bytes());
    let Some(at) = headers.iter().position(|h| h.is(name)) else {
        headers.push(Header {
            name: name.to_owned(),
            value,
        });
        return;
    };
    headers[at].value = value;
    let mut index = 0;
    headers.retain(|h| {
        index += 1;
        index - 1 <= at || !h.is(name)
    });
}

pub fn remove(headers: &mut Vec<Header>, name: &str) {
    headers.retain(|h| !h.is(name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_a_header_keeps_its_place_and_drops_repeats() {
        let mut headers = vec![
            Header::new("X-A", "1"),
            Header::new("b", "2"),
            Header::new("x-a", "3"),
        ];
        set(&mut headers, "x-a", "new");
        set(&mut headers, "C", "4");
        assert_eq!(
            headers,
            [
                Header::new("X-A", "new"),
                Header::new("b", "2"),
                Header::new("C", "4")
            ]
        );
        remove(&mut headers, "B");
        assert!(find(&headers, "b").is_none());
    }
}
