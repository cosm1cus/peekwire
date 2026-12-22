use regex::{NoExpand, Regex};
use serde::{Deserialize, Serialize};

use crate::{
    message::{Header, Request, Response, remove, set},
    pattern,
    url::Url,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Request,
    Response,
}

/// One change that a rewrite rule makes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Edit {
    pub on: Side,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(tag = "change", rename_all = "camelCase")]
pub enum Change {
    SetHeader {
        name: String,
        value: String,
    },
    /// Keeps headers of the same name.
    AddHeader {
        name: String,
        value: String,
    },
    RemoveHeader {
        name: String,
    },
    SetMethod {
        value: String,
    },
    SetQuery {
        name: String,
        value: String,
    },
    RemoveQuery {
        name: String,
    },
    ReplaceInUrl {
        find: String,
        value: String,
        #[serde(default)]
        regex: bool,
    },
    SetStatus {
        status: u16,
    },
    SetBody {
        value: String,
    },
    ReplaceInBody {
        find: String,
        value: String,
        #[serde(default)]
        regex: bool,
    },
}

/// An edit whose regular expression is ready to use.
#[derive(Debug, Clone)]
pub(crate) struct ReadyEdit {
    pub(crate) edit: Edit,
    finder: Option<Finder>,
}

#[derive(Debug, Clone)]
enum Finder {
    Text(String),
    Regex(Regex),
}

impl Finder {
    fn new(find: &str, is_regex: bool) -> Result<Self, String> {
        if find.is_empty() {
            return Err("enter the text to replace".to_owned());
        }
        Ok(if is_regex {
            Self::Regex(pattern::regex(find)?)
        } else {
            Self::Text(find.to_owned())
        })
    }

    fn replace(&self, text: &str, value: &str) -> String {
        match self {
            Self::Text(find) => text.replace(find, value),
            Self::Regex(regex) => regex.replace_all(text, value).into_owned(),
        }
    }
}

/// Whether a header can be sent. The error is meant for the user.
pub fn check_header(name: &str, value: &str) -> Result<(), String> {
    let is_token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    if name.is_empty() || !name.bytes().all(is_token) {
        return Err(format!("{name:?} is not a valid header name"));
    }
    if value.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
        return Err(format!("the value of {name} must be a single line"));
    }
    Ok(())
}

pub(crate) fn check_method(method: &str) -> Result<(), String> {
    if check_header(method, "").is_err() || method.eq_ignore_ascii_case("connect") {
        return Err(format!("{method:?} is not a method that can be used here"));
    }
    Ok(())
}

pub(crate) fn check_status(status: u16) -> Result<(), String> {
    if !(200..=599).contains(&status) {
        return Err("the status must be a number from 200 to 599".to_owned());
    }
    Ok(())
}

impl ReadyEdit {
    pub(crate) fn new(edit: Edit) -> Result<Self, String> {
        let mut finder = None;
        match &edit.change {
            Change::SetHeader { name, value } | Change::AddHeader { name, value } => {
                check_header(name, value)?;
            }
            Change::RemoveHeader { name } => check_header(name, "")?,
            Change::SetMethod { value } => check_method(value)?,
            Change::SetStatus { status } => check_status(*status)?,
            Change::SetQuery { name, .. } | Change::RemoveQuery { name } if name.is_empty() => {
                return Err("enter the name of the parameter".to_owned());
            }
            Change::ReplaceInUrl { find, regex, .. }
            | Change::ReplaceInBody { find, regex, .. } => {
                finder = Some(Finder::new(find, *regex)?);
            }
            Change::SetQuery { .. } | Change::RemoveQuery { .. } | Change::SetBody { .. } => {}
        }
        let fits = match edit.change {
            Change::SetMethod { .. }
            | Change::SetQuery { .. }
            | Change::RemoveQuery { .. }
            | Change::ReplaceInUrl { .. } => edit.on == Side::Request,
            Change::SetStatus { .. } => edit.on == Side::Response,
            _ => true,
        };
        if !fits {
            return Err("this change does not fit this side of the exchange".to_owned());
        }
        Ok(Self { edit, finder })
    }

    pub(crate) fn needs_body(&self) -> bool {
        matches!(self.edit.change, Change::ReplaceInBody { .. })
    }

    pub(crate) fn apply_to_request(&self, request: &mut Request) {
        match &self.edit.change {
            Change::SetMethod { value } => request.method = value.to_ascii_uppercase(),
            Change::SetQuery { name, value } => {
                request.url = with_query(&request.url, name, Some(value));
            }
            Change::RemoveQuery { name } => request.url = with_query(&request.url, name, None),
            Change::ReplaceInUrl { value, .. } => {
                request.url = self.replace(&request.url, value);
            }
            _ => self.apply_to_both(&mut request.headers, &mut request.body),
        }
    }

    pub(crate) fn apply_to_response(&self, response: &mut Response) {
        match &self.edit.change {
            Change::SetStatus { status } => response.status = *status,
            _ => self.apply_to_both(&mut response.headers, &mut response.body),
        }
    }

    fn apply_to_both(&self, headers: &mut Vec<Header>, body: &mut Option<String>) {
        match &self.edit.change {
            Change::SetHeader { name, value } => set(headers, name, value),
            Change::AddHeader { name, value } => headers.push(Header::new(name, value.as_str())),
            Change::RemoveHeader { name } => remove(headers, name),
            Change::SetBody { value } => *body = Some(value.clone()),
            Change::ReplaceInBody { value, .. } => {
                if let Some(text) = body {
                    *text = self.replace(text, value);
                }
            }
            _ => {}
        }
    }

    fn replace(&self, text: &str, value: &str) -> String {
        match &self.finder {
            Some(finder) => finder.replace(text, value),
            None => text.to_owned(),
        }
    }
}

/// Set or remove a query parameter, leaving the others as they are written.
fn with_query(url: &str, name: &str, value: Option<&str>) -> String {
    let Some(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let (path, query) = parsed.path_and_query();
    let encoded = encode(name);
    let is_it = |pair: &&str| {
        let key = pair.split('=').next().unwrap_or_default();
        key == name || key == encoded
    };
    let new = value.map(|value| format!("{encoded}={}", encode(value)));
    let mut new = new.as_deref();
    let mut pairs = Vec::new();
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
    {
        if is_it(&pair) {
            pairs.extend(new.take());
        } else {
            pairs.push(pair);
        }
    }
    pairs.extend(new);
    let mark = if pairs.is_empty() { "" } else { "?" };
    let (scheme, authority) = (parsed.scheme(), parsed.authority);
    format!("{scheme}://{authority}{path}{mark}{}", pairs.join("&"))
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte.into());
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Replace the first match only, for whole addresses.
pub(crate) fn redirect(regex: &Regex, url: &str, to: &str) -> String {
    if to.contains('$') {
        regex.replace(url, to).into_owned()
    } else {
        regex.replace(url, NoExpand(to)).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            method: "GET".into(),
            url: "https://a.b/x?one=1&two=2&one=3".into(),
            headers: vec![Header::new("Accept", "*/*")],
            body: Some("price: 10, price: 20".into()),
        }
    }

    fn apply(change: Change) -> Request {
        let edit = Edit {
            on: Side::Request,
            change,
        };
        let mut request = request();
        ReadyEdit::new(edit).unwrap().apply_to_request(&mut request);
        request
    }

    #[test]
    fn queries_change_without_touching_the_rest() {
        let set = |name: &str, value: &str| {
            apply(Change::SetQuery {
                name: name.into(),
                value: value.into(),
            })
            .url
        };
        assert_eq!(set("one", "a b"), "https://a.b/x?one=a%20b&two=2");
        assert_eq!(set("new", "&"), "https://a.b/x?one=1&two=2&one=3&new=%26");
        let removed = apply(Change::RemoveQuery { name: "one".into() });
        assert_eq!(removed.url, "https://a.b/x?two=2");
        assert_eq!(with_query("http://a", "q", Some("1")), "http://a/?q=1");
        assert_eq!(with_query("http://a/?q=1", "q", None), "http://a/");
    }

    #[test]
    fn text_is_replaced_literally_or_by_regex() {
        let replace = |find: &str, value: &str, regex| {
            let change = Change::ReplaceInBody {
                find: find.into(),
                value: value.into(),
                regex,
            };
            apply(change).body.unwrap()
        };
        assert_eq!(replace("price: 1", "$1", false), "$10, price: 20");
        assert_eq!(
            replace(r"price: (\d+)", "cost ${1}0", true),
            "cost 100, cost 200"
        );
    }

    #[test]
    fn mistakes_are_found_before_a_rule_is_used() {
        let edit = |on, change| ReadyEdit::new(Edit { on, change }).is_err();
        let header = |name: &str, value: &str| Change::SetHeader {
            name: name.into(),
            value: value.into(),
        };
        assert!(edit(Side::Request, header("a b", "")));
        assert!(edit(Side::Request, header("a", "x\r\ny")));
        assert!(edit(Side::Request, Change::SetStatus { status: 200 }));
        assert!(edit(Side::Response, Change::SetStatus { status: 99 }));
        let find = |find: &str| Change::ReplaceInBody {
            find: find.into(),
            value: String::new(),
            regex: true,
        };
        assert!(edit(Side::Response, find("(")));
        assert!(edit(Side::Response, find("")));
    }
}
