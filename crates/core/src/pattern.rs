use regex::Regex;

use crate::url::{Url, encode_non_ascii};

/// Match `text` against a pattern in which `*` stands for any characters.
/// Returns what the first `*` and everything after it stood for, so that a
/// part of an address can be carried over. Without a `*`, nothing is left.
pub fn wildcard<'t>(pattern: &str, text: &'t str) -> Option<&'t str> {
    let Some((prefix, rest)) = pattern.split_once('*') else {
        return (pattern == text).then_some("");
    };
    let tail = text.strip_prefix(prefix)?;
    let mut left = tail;
    // Taking the earliest match of each middle part leaves the most for the rest.
    let mut parts = rest.split('*').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return left.ends_with(part).then_some(tail);
        }
        left = &left[left.find(part)? + part.len()..];
    }
    Some(tail)
}

/// Which addresses a rule is about.
///
/// What the user leaves out can be anything: `example.com` covers every port
/// and path of both `http://` and `https://`. A query only counts if the
/// pattern has one.
#[derive(Debug, Clone)]
pub(crate) enum Pattern {
    Parts {
        secure: Option<bool>,
        host: String,
        port: Option<u16>,
        path: Option<String>,
    },
    Regex(Regex),
}

impl Pattern {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (scheme, rest) = text.split_once("://").unwrap_or(("*", text));
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" | "wss" => Some(true),
            "http" | "ws" => Some(false),
            "*" => None,
            _ => return Err("the address must start with http:// or https://".to_owned()),
        };
        let rest = rest.split('#').next().unwrap_or_default();
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, "*")) => (host, None),
            Some((host, port)) if !port.contains(']') => {
                let port = port.parse();
                (host, Some(port.map_err(|_| "the port must be a number")?))
            }
            _ => (authority, None),
        };
        if host.is_empty() {
            return Err("enter an address, such as api.example.com/users/*".to_owned());
        }
        if text.contains(char::is_whitespace) {
            return Err("an address has no spaces".to_owned());
        }
        Ok(Self::Parts {
            secure,
            host: host.to_ascii_lowercase(),
            port,
            path: match encode_non_ascii(path) {
                path if path.is_empty() => None,
                path if path.starts_with('?') => Some(format!("/{path}")),
                path => Some(path.into_owned()),
            },
        })
    }

    pub(crate) fn regex(text: &str) -> Result<Self, String> {
        if text.is_empty() {
            return Err("enter a regular expression".to_owned());
        }
        Ok(Self::Regex(regex(text)?))
    }

    pub(crate) fn matches(&self, url: &str) -> bool {
        match self {
            Self::Parts { .. } => Url::parse(url).is_some_and(|url| self.rest(&url).is_some()),
            Self::Regex(regex) => regex.is_match(url),
        }
    }

    /// Whether any address at this host could match.
    pub(crate) fn may_match(&self, host: &str) -> bool {
        match self {
            Self::Parts { host: pattern, .. } => {
                wildcard(pattern, &host.to_ascii_lowercase()).is_some()
            }
            Self::Regex(_) => true,
        }
    }

    /// Whether everything that is asked for in a tunnel to this place matches.
    pub(crate) fn covers(&self, host: &str, port: u16) -> bool {
        match self {
            Self::Parts {
                secure,
                port: only,
                path,
                ..
            } => {
                // Tunnels hardly ever carry anything but TLS.
                *secure != Some(false)
                    && only.is_none_or(|only| only == port)
                    && path.as_deref().is_none_or(|path| path == "/*")
                    && self.may_match(host)
            }
            Self::Regex(_) => false,
        }
    }

    /// If the address matches, the part of its path that the pattern left open.
    fn rest(&self, url: &Url<'_>) -> Option<String> {
        let Self::Parts {
            secure,
            host,
            port,
            path,
        } = self
        else {
            return None;
        };
        if secure.is_some_and(|secure| secure != url.secure)
            || port.is_some_and(|port| port != url.port)
        {
            return None;
        }
        wildcard(host, &url.host.to_ascii_lowercase())?;
        let (plain, _) = url.path_and_query();
        match path {
            None => Some(plain.to_owned()),
            Some(path) if path.contains('?') => {
                let rest = wildcard(path, &url.path)?;
                let is_in_path = path.find('*') < path.find('?');
                // What a `*` in the query stands for is not a part of the path.
                let rest = if is_in_path { rest } else { "" };
                Some(rest.split('?').next().unwrap_or_default().to_owned())
            }
            Some(path) => wildcard(path, plain).map(str::to_owned),
        }
    }

    /// The open part of the path, starting with a slash if it is a path of its
    /// own rather than the end of a name.
    pub(crate) fn open_path(&self, url: &Url<'_>) -> Option<String> {
        let rest = self.rest(url)?;
        let Self::Parts { path, .. } = self else {
            return None;
        };
        let path = path.as_deref().and_then(|path| path.split('?').next());
        let before = path.and_then(|path| path.split_once('*'));
        let at_slash = before.is_some_and(|(before, _)| before.ends_with('/'));
        Some(if at_slash { format!("/{rest}") } else { rest })
    }
}

pub(crate) fn regex(text: &str) -> Result<Regex, String> {
    Regex::new(text).map_err(|error| {
        let text = error.to_string();
        let last = text.lines().last().unwrap_or_default();
        let reason = last.trim_start_matches("error: ");
        format!("this regular expression is not valid: {reason}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        for (pattern, text, expected) in [
            ("example.com", "example.com", Some("")),
            ("example.com", "www.example.com", None),
            ("*.example.com", "a.b.example.com", Some("a.b.example.com")),
            ("*.example.com", "example.com", None),
            ("*.example.com", "badexample.com", None),
            (
                "api-*.example.com",
                "api-1.example.com",
                Some("1.example.com"),
            ),
            (
                "api-*.example.com",
                "api-.example.com",
                Some(".example.com"),
            ),
            ("*a*b", "xaab", Some("xaab")),
            ("*a*b", "xb", None),
            ("a*a", "a", None),
            ("*", "anything", Some("anything")),
        ] {
            assert_eq!(wildcard(pattern, text), expected, "{pattern:?} {text:?}");
        }
    }

    #[test]
    fn addresses() {
        for (pattern, url, expected) in [
            ("example.com", "https://example.com/a?b", true),
            ("example.com", "http://EXAMPLE.com:8080/", true),
            ("https://example.com", "http://example.com/", false),
            ("wss://example.com", "https://example.com/", true),
            ("example.com:8080", "http://example.com/", false),
            ("example.com:443", "https://example.com/", true),
            ("example.com:*", "https://example.com:1/", true),
            ("example.com/", "https://example.com/a", false),
            ("example.com/", "https://example.com", true),
            ("example.com/a", "https://example.com/a?b=1", true),
            ("example.com/A", "https://example.com/a", false),
            ("example.com/a/*", "https://example.com/a/b/c?d", true),
            ("example.com/a/*", "https://example.com/a", false),
            ("example.com/a?b=*", "https://example.com/a?b=1", true),
            ("example.com/a?b=*", "https://example.com/a?c=1", false),
            ("example.com?b=1", "https://example.com/?b=1", true),
            ("*/users/*", "https://a.b/users/1", true),
            ("[::1]:80/x", "http://[::1]/x", true),
            ("a.b", "https://a.b/шлях", true),
            ("a.b/шлях", "https://a.b/шлях", true),
            ("a.b/шлях", "https://a.b/%D1%88%D0%BB%D1%8F%D1%85", true),
            ("a.b/%D1%88*", "https://a.b/шлях?q=ї", true),
            ("a.b/шлях", "https://a.b/шлюз", false),
        ] {
            let parsed = Pattern::parse(pattern).unwrap();
            assert_eq!(parsed.matches(url), expected, "{pattern} {url}");
        }
        for bad in ["", "  ", "/path", "ftp://a", "a:x/", "a b"] {
            assert!(Pattern::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_wrong_regex_is_explained_in_one_line() {
        let error = Pattern::regex("a(").unwrap_err();
        assert!(error.contains("unclosed group"), "{error}");
        assert!(!error.contains('\n'));
    }
}
