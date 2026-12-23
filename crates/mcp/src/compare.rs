//! What is different between two requests, without what is the same.

use std::{collections::BTreeMap, time::Duration};

use peekwire_engine::{Direction, Header};
use serde_json::{Map, Value, json};
use similar::TextDiff;

use crate::{
    seen::{Messages, Seen},
    view::{MAX_CONTENT, Shown, cut, row, text},
};

const MAX_CHANGES: usize = 60;
const MAX_VALUE: usize = 200;
const MAX_LINES: usize = 4_000;
/// Texts with little in common take long. After this, the result is only rougher.
const PATIENCE: Duration = Duration::from_millis(500);

pub(crate) fn compare(first: &Seen, second: &Seen) -> Value {
    let mut request = side(first, second, Direction::ToServer);
    let query = named(&query(&first.url), &query(&second.url));
    if !query.is_empty() {
        request["query"] = query.into();
    }
    json!({
        "first": row(first),
        "second": row(second),
        "request": same_if_empty(request),
        "response": same_if_empty(side(first, second, Direction::ToClient)),
        "note": "Only differences are listed, as [first, second]. Hidden credentials look the same even if they differ.",
    })
}

fn same_if_empty(side: Value) -> Value {
    if side == json!({}) {
        "the same".into()
    } else {
        side
    }
}

fn side(first: &Seen, second: &Seen, direction: Direction) -> Value {
    let mut out = json!({});
    let headers = |flow: &Seen| pairs(flow.headers(direction));
    let headers = named(&headers(first), &headers(second));
    if !headers.is_empty() {
        out["headers"] = headers.into();
    }
    if let Some(body) = bodies(first, second, direction) {
        out["body"] = body;
    }
    out
}

fn pairs(headers: &[Header]) -> Vec<(String, String)> {
    let value = |header: &Header| String::from_utf8_lossy(&header.value).into_owned();
    headers
        .iter()
        .map(|header| (header.name.to_ascii_lowercase(), value(header)))
        .collect()
}

fn query(url: &str) -> Vec<(String, String)> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let query = query.split('#').next().unwrap_or(query);
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| part.split_once('=').unwrap_or((part, "")))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// Names whose values differ. Their order means nothing.
fn named(first: &[(String, String)], second: &[(String, String)]) -> Map<String, Value> {
    let mut all: BTreeMap<&str, [Vec<&str>; 2]> = BTreeMap::new();
    for (index, pairs) in [first, second].into_iter().enumerate() {
        for (name, value) in pairs {
            all.entry(name).or_default()[index].push(value);
        }
    }
    let shown = |values: &[&str]| match values {
        [] => Value::Null,
        values => cut(&values.join(", "), MAX_VALUE).into(),
    };
    all.into_iter()
        .filter(|(_, [first, second])| first != second)
        .map(|(name, [first, second])| (name.to_owned(), json!([shown(&first), shown(&second)])))
        .collect()
}

fn bodies(first: &Seen, second: &Seen, direction: Direction) -> Option<Value> {
    let read = |flow: &Seen| match flow.messages(direction) {
        Some(messages) => Shown::Text(Messages::text(messages)),
        None => text(flow, direction, MAX_CONTENT),
    };
    let (first_text, second_text) = match (read(first), read(second)) {
        (Shown::Text(first), Shown::Text(second)) => (first, second),
        (Shown::None(first), Shown::None(second)) if first == second => return None,
        (Shown::Binary, Shown::Binary)
            if first.body(direction).data() == second.body(direction).data() =>
        {
            return None;
        }
        (first, second) => {
            let name = |shown| match shown {
                Shown::Text(text) => cut(&text, MAX_VALUE),
                Shown::Binary => "binary".to_owned(),
                Shown::None(why) => why.to_owned(),
            };
            return Some(json!([name(first), name(second)]));
        }
    };
    if first_text == second_text {
        return None;
    }
    let json = |text: &str| serde_json::from_str::<Value>(text).ok();
    if let (Some(first), Some(second)) = (json(&first_text), json(&second_text)) {
        let mut changes = Changes::default();
        changes.find(&first, &second, &mut String::new());
        if changes.count == 0 {
            return None;
        }
        let mut out = json!({"changes": changes.list});
        if changes.count > MAX_CHANGES {
            out["more_changes"] = (changes.count - MAX_CHANGES).into();
        }
        return Some(out);
    }
    let mut config = TextDiff::configure();
    let diff = config
        .timeout(PATIENCE)
        .diff_lines(&first_text, &second_text);
    let lines = diff.unified_diff().context_radius(2).to_string();
    Some(json!({"diff": cut(&lines, MAX_LINES)}))
}

/// Differences between JSON values, by the place that `read_body` accepts.
#[derive(Default)]
struct Changes {
    list: Map<String, Value>,
    count: usize,
}

impl Changes {
    fn find(&mut self, first: &Value, second: &Value, at: &mut String) {
        if first == second {
            return;
        }
        let length = at.len();
        match (first, second) {
            (Value::Object(a), Value::Object(b)) => {
                let new = b.keys().filter(|name| !a.contains_key(*name));
                for name in a.keys().chain(new) {
                    at.push('/');
                    at.push_str(&name.replace('~', "~0").replace('/', "~1"));
                    self.step(a.get(name), b.get(name), at);
                    at.truncate(length);
                }
            }
            (Value::Array(a), Value::Array(b)) => {
                for index in 0..a.len().max(b.len()) {
                    at.push('/');
                    at.push_str(&index.to_string());
                    self.step(a.get(index), b.get(index), at);
                    at.truncate(length);
                }
            }
            _ => self.add(Some(first), Some(second), at),
        }
    }

    fn step(&mut self, first: Option<&Value>, second: Option<&Value>, at: &mut String) {
        match (first, second) {
            (Some(first), Some(second)) => self.find(first, second, at),
            _ => self.add(first, second, at),
        }
    }

    fn add(&mut self, first: Option<&Value>, second: Option<&Value>, at: &str) {
        self.count += 1;
        if self.count > MAX_CHANGES {
            return;
        }
        let shown = |value: Option<&Value>| match value {
            None => "(missing)".into(),
            Some(value @ (Value::Array(_) | Value::Object(_) | Value::String(_))) => {
                let text = value.to_string();
                if text.chars().count() > MAX_VALUE {
                    cut(&text, MAX_VALUE).into()
                } else {
                    value.clone()
                }
            }
            Some(value) => value.clone(),
        };
        let place = if at.is_empty() { "/" } else { at };
        self.list
            .insert(place.to_owned(), json!([shown(first), shown(second)]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_compared_by_place() {
        let mut changes = Changes::default();
        changes.find(
            &json!({"a": 1, "b/c": [1, 2], "same": {"x": null}, "old": true}),
            &json!({"b/c": [1, 3, 4], "a": 1, "same": {"x": null}, "new": "n"}),
            &mut String::new(),
        );
        let found = json!({
            "/b~1c/1": [2, 3],
            "/b~1c/2": ["(missing)", 4],
            "/new": ["(missing)", "n"],
            "/old": [true, "(missing)"],
        });
        assert_eq!((Value::from(changes.list), changes.count), (found, 4));

        let mut many = Changes::default();
        let (a, b) = (vec![0; 1000], vec![1; 1000]);
        many.find(&json!(a), &json!(b), &mut String::new());
        assert_eq!((many.list.len(), many.count), (MAX_CHANGES, 1000));
    }
}
