//! GraphQL over HTTP.

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Query,
    Mutation,
    Subscription,
}

impl Kind {
    fn of(word: &str) -> Option<Self> {
        match word {
            "query" => Some(Self::Query),
            "mutation" => Some(Self::Mutation),
            "subscription" => Some(Self::Subscription),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Mutation => "mutation",
            Self::Subscription => "subscription",
        }
    }
}

/// One operation that a request asks for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Operation {
    /// Unknown if only the name of a stored query was sent.
    pub kind: Option<Kind>,
    pub name: Option<String>,
    pub query: Option<String>,
    pub variables: Option<Value>,
}

impl Operation {
    /// Such as `mutation AddToCart`.
    pub fn label(&self) -> String {
        let kind = self.kind.map_or("stored query", Kind::name);
        match &self.name {
            Some(name) => format!("{kind} {name}"),
            None => kind.to_owned(),
        }
    }
}

/// The operations in a request, or nothing if it is not GraphQL.
pub fn operations(method: &str, url: &str, content_type: &str, body: &[u8]) -> Vec<Operation> {
    if method.eq_ignore_ascii_case("GET") {
        return in_url(url).into_iter().collect();
    }
    if !method.eq_ignore_ascii_case("POST") {
        return Vec::new();
    }
    if content_type.starts_with("application/graphql") && !content_type.contains("json") {
        let query = String::from_utf8_lossy(body).into_owned();
        return operation(Some(query), None, None, false)
            .into_iter()
            .collect();
    }
    if !body.trim_ascii_start().starts_with(b"{") && !body.trim_ascii_start().starts_with(b"[") {
        return Vec::new();
    }
    match serde_json::from_slice(body) {
        Ok(Value::Array(items)) => {
            let found: Option<Vec<_>> = items.into_iter().map(in_json).collect();
            found.unwrap_or_default()
        }
        Ok(value) => in_json(value).into_iter().collect(),
        Err(_) => Vec::new(),
    }
}

/// How a list of requests calls these operations.
pub fn label(operations: &[Operation]) -> Option<String> {
    let (first, more) = operations.split_first()?;
    let label = first.label();
    Some(match more.len() {
        0 => label,
        more => format!("{label} +{more}"),
    })
}

fn in_json(mut value: Value) -> Option<Operation> {
    let fields = value.as_object_mut()?;
    let mut text = |name: &str| match fields.remove(name) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    };
    let query = text("query").filter(|query| !query.is_empty());
    let name = text("operationName").filter(|name| !name.is_empty());
    let is_stored = fields
        .get("extensions")
        .is_some_and(|extensions| extensions.get("persistedQuery").is_some());
    let variables = fields.remove("variables").filter(|v| !v.is_null());
    operation(query, name, variables, is_stored)
}

fn in_url(url: &str) -> Option<Operation> {
    let (_, query) = url.split_once('?')?;
    let query = query.split('#').next().unwrap_or(query);
    // Most addresses do not get further than this.
    if !query.contains("query=") && !query.contains("persistedQuery") {
        return None;
    }
    let parameter = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| unescape(value))
            .filter(|value| !value.is_empty())
    };
    let variables = parameter("variables").and_then(|text| serde_json::from_str(&text).ok());
    let is_stored =
        parameter("extensions").is_some_and(|extensions| extensions.contains("persistedQuery"));
    operation(
        parameter("query"),
        parameter("operationName"),
        variables,
        is_stored,
    )
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let hex = |byte: Option<u8>| (byte? as char).to_digit(16);
        out.push(match byte {
            b'+' => b' ',
            b'%' => {
                let mut ahead = bytes.clone();
                match (hex(ahead.next()), hex(ahead.next())) {
                    (Some(high), Some(low)) => {
                        bytes = ahead;
                        (high * 16 + low) as u8
                    }
                    _ => b'%',
                }
            }
            byte => byte,
        });
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn operation(
    query: Option<String>,
    name: Option<String>,
    variables: Option<Value>,
    is_stored: bool,
) -> Option<Operation> {
    let Some(query) = query else {
        return is_stored.then_some(Operation {
            kind: None,
            name,
            query: None,
            variables,
        });
    };
    // Many other services have a field called `query`, too.
    let defined = defined(&query)?;
    let chosen = defined
        .iter()
        .find(|(_, defined)| name.is_some() && *defined == name)
        .or(defined.first());
    let (kind, defined) = chosen.cloned()?;
    Some(Operation {
        kind: Some(kind),
        name: name.or(defined),
        query: Some(query),
        variables,
    })
}

/// The operations a document defines. `None` if it is no GraphQL document.
fn defined(document: &str) -> Option<Vec<(Kind, Option<String>)>> {
    let mut found = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    let mut depth = 0_u32;
    let mut rest = document;
    while let Some(c) = rest.chars().next() {
        let mut length = c.len_utf8();
        match c {
            '#' => length = rest.find(['\r', '\n']).unwrap_or(rest.len()),
            '"' => length = string_length(rest),
            '{' | '(' | '[' => {
                // A definition begins with its words, and a query may leave them out.
                if depth == 0 && c != '[' {
                    match words.as_slice() {
                        [] if c == '{' => found.push((Kind::Query, None)),
                        [] => return None,
                        ["fragment", ..] => {}
                        [kind, name @ ..] => {
                            let name = name.first().map(|name| (*name).to_owned());
                            found.push((Kind::of(kind)?, name));
                        }
                    }
                    // What follows variables or directives belongs to the same one.
                    words = vec!["fragment"];
                }
                depth += 1;
            }
            '}' | ')' | ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 && c == '}' {
                    words.clear();
                }
            }
            '_' | 'a'..='z' | 'A'..='Z' => {
                length = rest
                    .find(|c: char| c != '_' && !c.is_ascii_alphanumeric())
                    .unwrap_or(rest.len());
                if depth == 0 {
                    words.push(&rest[..length]);
                }
            }
            _ => {}
        }
        rest = &rest[length..];
    }
    // Without any braces, it is just some words.
    (depth == 0 && !found.is_empty()).then_some(found)
}

/// Of the string at the start of the text, with its quotes.
fn string_length(text: &str) -> usize {
    if let Some(block) = text.strip_prefix("\"\"\"") {
        return block.find("\"\"\"").map_or(text.len(), |end| end + 6);
    }
    let mut is_escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// What went wrong according to a response. GraphQL servers answer with status
/// 200 even then.
pub fn errors(body: &[u8]) -> Vec<String> {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let answers = match value {
        Value::Array(answers) => answers,
        answer => vec![answer],
    };
    let errors = answers.iter().filter_map(|answer| answer.get("errors"));
    errors
        .filter_map(Value::as_array)
        .flatten()
        .map(|error| match error.get("message").and_then(Value::as_str) {
            Some(message) => match error.get("path").and_then(Value::as_array) {
                Some(path) if !path.is_empty() => format!("{message} ({})", at(path)),
                _ => message.to_owned(),
            },
            None => error.to_string(),
        })
        .collect()
}

fn at(path: &[Value]) -> String {
    let parts = path.iter().map(|part| match part {
        Value::String(name) => name.clone(),
        other => other.to_string(),
    });
    parts.collect::<Vec<_>>().join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(body: &str) -> Vec<Operation> {
        operations(
            "POST",
            "https://a/graphql",
            "application/json",
            body.as_bytes(),
        )
    }

    fn label_of(query: &str) -> Option<String> {
        label(&post(&serde_json::json!({"query": query}).to_string()))
    }

    #[test]
    fn documents_name_their_operation() {
        for (query, expected) in [
            ("{ me { id } }", "query"),
            ("query Me { me { id } }", "query Me"),
            (
                "mutation Add($id: ID! = \"}\") @x(a: 1) { add(id: $id) { id } }",
                "mutation Add",
            ),
            (
                "# query No {\n fragment F on User { id } subscription On { on { ...F } }",
                "subscription On",
            ),
            ("query ($a: Int) { a(a: $a) }", "query"),
            (
                "query A { a(t: \"\"\"{ \" \"\"\") } query B { b }",
                "query A",
            ),
        ] {
            assert_eq!(label_of(query).as_deref(), Some(expected), "{query}");
        }
        for query in [
            "shoes",
            "red shoes",
            "a:b AND (c OR d)",
            "(a) {",
            "SELECT { x }",
            "",
        ] {
            assert_eq!(label_of(query), None, "{query}");
        }
    }

    #[test]
    fn requests_come_in_many_forms() {
        let chosen =
            post(r#"{"query":"query A{a} mutation B{b}","operationName":"B","variables":{"x":1}}"#);
        assert_eq!(chosen[0].label(), "mutation B");
        assert_eq!(chosen[0].variables, Some(serde_json::json!({"x": 1})));

        let batch = post(r#"[{"query":"query A{a}"},{"query":"{b}"}]"#);
        assert_eq!(label(&batch).as_deref(), Some("query A +1"));

        let stored =
            post(r#"{"operationName":"Me","extensions":{"persistedQuery":{"version":1}}}"#);
        assert_eq!(stored[0].label(), "stored query Me");

        let url =
            "https://a/graphql?query=query%20Me%7Bme+%7Bid%7D%7D&variables=%7B%22a%22%3A2%7D#x";
        let get = operations("GET", url, "", b"");
        assert_eq!(get[0].query.as_deref(), Some("query Me{me {id}}"));
        assert_eq!(get[0].variables, Some(serde_json::json!({"a": 2})));

        let plain = operations(
            "POST",
            "https://a/",
            "application/graphql",
            b"mutation M{m}",
        );
        assert_eq!(plain[0].label(), "mutation M");

        // Elasticsearch, a search box, and something else entirely.
        for body in [
            r#"{"query":{"match":{}}}"#,
            r#"{"query":"shoes"}"#,
            "[1]",
            "{",
            "a=b",
        ] {
            assert!(post(body).is_empty(), "{body}");
        }
        assert!(operations("GET", "https://a/?query=shoes", "", b"").is_empty());
    }

    #[test]
    fn errors_hide_in_successful_answers() {
        let body = br#"{"data":null,"errors":[{"message":"No access","path":["user",0,"mail"]},{"message":"Late"}]}"#;
        assert_eq!(errors(body), ["No access (user.0.mail)", "Late"]);
        assert!(errors(br#"{"data":{"errors":1}}"#).is_empty());
        assert!(errors(b"<html>").is_empty());
    }
}
