//! `text/event-stream`.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ServerEvent {
    /// `message` unless the server named it.
    pub event: Option<String>,
    pub id: Option<String>,
    pub data: String,
    /// The stream ended, or has not gone on yet, before the end of this event.
    pub unfinished: bool,
}

/// The events of a stream, at most `limit` of them.
pub fn parse(text: &str, limit: usize) -> Vec<ServerEvent> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut events = Vec::new();
    let mut event = ServerEvent::default();
    // Whether the event has any data, even if that is empty.
    let mut has_data = false;
    for line in lines(text) {
        if line.is_empty() {
            if has_data {
                events.push(std::mem::take(&mut event));
                if events.len() == limit {
                    return events;
                }
            }
            event = ServerEvent::default();
            has_data = false;
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => event.event = Some(value.to_owned()),
            "id" => event.id = Some(value.to_owned()),
            "data" => {
                if has_data {
                    event.data.push('\n');
                }
                event.data.push_str(value);
                has_data = true;
            }
            // Comments keep connections open, `retry` is about reconnecting.
            _ => {}
        }
    }
    if has_data {
        event.unfinished = true;
        events.push(event);
    }
    events
}

/// Lines end with `\r\n`, `\n` or `\r`.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        let Some(end) = text.find(['\r', '\n']) else {
            rest = None;
            // What follows the last line break is only a line if there is something.
            return (!text.is_empty()).then_some(text);
        };
        let after = &text[end..];
        let length = if after.starts_with("\r\n") { 2 } else { 1 };
        rest = Some(&after[length..]);
        Some(&text[..end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_follow_the_standard() {
        let text = "\u{feff}: hello\n\ndata: one\ndata:two\nid: 7\n\nevent: add\r\ndata: {\"a\":1}\r\n\r\nevent: empty\n\ndata\n\ndata: cut";
        let events = parse(text, 100);
        let short: Vec<_> = events
            .iter()
            .map(|e| (e.event.as_deref(), e.data.as_str(), e.unfinished))
            .collect();
        assert_eq!(
            short,
            [
                (None, "one\ntwo", false),
                (Some("add"), "{\"a\":1}", false),
                (None, "", false),
                (None, "cut", true),
            ]
        );
        assert_eq!(events[0].id.as_deref(), Some("7"));
        assert_eq!(parse(text, 2).len(), 2);
    }
}
