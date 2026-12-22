/// The parts of an `http://` or `https://` address that a request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url<'a> {
    pub secure: bool,
    /// The host, with a port if one was written.
    pub authority: &'a str,
    pub host: &'a str,
    pub port: u16,
    /// With the query. Starts with a slash.
    pub path: String,
}

impl<'a> Url<'a> {
    pub fn parse(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let rest = rest.split('#').next()?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
            _ => (authority, if secure { 443 } else { 80 }),
        };
        let unusual = |c: char| c.is_whitespace() || c.is_control() || !c.is_ascii();
        if host.is_empty() || url.contains(unusual) || authority.contains('@') {
            return None;
        }
        Some(Self {
            secure,
            authority,
            host,
            port,
            path: if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            },
        })
    }

    /// Whether both addresses are reached over the same kind of connection to
    /// the same place.
    pub fn same_origin(&self, other: &Url<'_>) -> bool {
        self.secure == other.secure
            && self.port == other.port
            && self.host.eq_ignore_ascii_case(other.host)
    }

    pub fn scheme(&self) -> &'static str {
        if self.secure { "https" } else { "http" }
    }

    /// The path without the query, and the query without its question mark.
    pub fn path_and_query(&self) -> (&str, Option<&str>) {
        match self.path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (&self.path, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let parse = |url| {
            let url: Url = Url::parse(url)?;
            Some((url.secure, url.host.to_owned(), url.port, url.path))
        };
        let expect = |secure, host: &str, port, path: &str| {
            Some((secure, host.to_owned(), port, path.to_owned()))
        };
        assert_eq!(parse("https://a.b"), expect(true, "a.b", 443, "/"));
        assert_eq!(parse("HTTP://a:8?x#y"), expect(false, "a", 8, "/?x"));
        assert_eq!(
            parse("https://[::1]:8443/p?q=a:b"),
            expect(true, "[::1]", 8443, "/p?q=a:b")
        );
        for bad in [
            "a.b/c",
            "ftp://a",
            "https://",
            "https://a:x/",
            "https://a/b c",
            "https://a/b\r\nX: y",
            "https://user:pass@a/",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
