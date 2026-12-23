use std::{
    fs,
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    edit::{self, Edit, ReadyEdit, Side, check_header, check_method, check_status},
    message::{Request, Response, remove, set},
    pattern::Pattern,
    url::Url,
};

/// Raised when older programs could no longer read the file.
const FORMAT_VERSION: u32 = 1;

/// The rules of the user, in the order in which rules of one kind are applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSet {
    pub format_version: u32,
    /// Off means that no rule does anything.
    pub enabled: bool,
    pub rules: Vec<Rule>,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            enabled: true,
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RuleFileError {
    #[error("the rules were made by a newer PeekWire. Update PeekWire to use them")]
    Newer,
    #[error("the rules cannot be read: {0}")]
    Damaged(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl RuleSet {
    pub fn parse(text: &[u8]) -> Result<Self, RuleFileError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Head {
            format_version: u32,
        }
        // Before the rest, which a newer version may write in another way.
        let head: Head = serde_json::from_slice(text)?;
        if head.format_version > FORMAT_VERSION {
            return Err(RuleFileError::Newer);
        }
        Ok(serde_json::from_slice(text)?)
    }

    /// Without a file, there are no rules yet.
    pub fn load(path: &Path) -> Result<Self, RuleFileError> {
        match fs::read(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let new = path.with_extension("new");
        let mut file = fs::File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        // Or a power cut could leave an empty file under the new name.
        file.sync_all()?;
        drop(file);
        fs::rename(new, path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: u64,
    /// May be empty.
    #[serde(default)]
    pub name: String,
    pub enabled: bool,
    #[serde(rename = "match")]
    pub matcher: Matcher,
    /// Made by an AI client, after the user agreed.
    #[serde(default)]
    pub by_ai: bool,
    #[serde(flatten)]
    pub action: Action,
}

/// Which requests a rule is about.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Matcher {
    /// An address in which `*` stands for any characters.
    pub url: String,
    /// `url` is a regular expression for the whole address instead.
    pub regex: bool,
    /// Any, if empty.
    pub methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    /// As soon as there is such a rule, everything that matches none is blocked.
    Allow,
    Block,
    /// Send the request to another address. Without a path, only the server
    /// changes. With a regular expression, `$1` stands for its first group.
    MapRemote {
        to: String,
    },
    /// Answer without asking the server.
    MapLocal(Answer),
    /// Make sure that nothing comes from a cache.
    NoCache,
    Rewrite {
        edits: Vec<Edit>,
    },
    Script {
        source: String,
    },
    /// Wait until the user has looked at the message.
    Breakpoint {
        request: bool,
        response: bool,
    },
    /// Reach the host at this address.
    Dns {
        address: String,
    },
    /// Zero stands for no limit.
    Throttle {
        delay_ms: u32,
        /// In kilobits per second, shared by all requests that match.
        download_kbps: u32,
        upload_kbps: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: LocalBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum LocalBody {
    Text(String),
    /// A file, or a folder in which the open part of the path is looked up.
    File(PathBuf),
}

impl Action {
    /// As the window calls it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Allow => "Allow",
            Self::Block => "Block",
            Self::MapRemote { .. } => "Map Remote",
            Self::MapLocal(_) => "Map Local",
            Self::NoCache => "No Caching",
            Self::Rewrite { .. } => "Rewrite",
            Self::Script { .. } => "Script",
            Self::Breakpoint { .. } => "Breakpoint",
            Self::Dns { .. } => "DNS",
            Self::Throttle { .. } => "Throttle",
        }
    }

    /// Whether requests can be answered or sent elsewhere, even if the server
    /// that the application asked for cannot be reached.
    pub fn works_without_server(&self) -> bool {
        !matches!(
            self,
            Self::NoCache | Self::Dns { .. } | Self::Throttle { .. }
        )
    }
}

/// A rule that was checked and is ready to be used.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub rule: Rule,
    pattern: Pattern,
    edits: Vec<ReadyEdit>,
}

impl Compiled {
    /// The error is meant for the user.
    pub fn new(rule: Rule) -> Result<Self, String> {
        let Matcher {
            url,
            regex,
            methods,
        } = &rule.matcher;
        let pattern = if *regex {
            Pattern::regex(url)?
        } else {
            Pattern::parse(url)?
        };
        methods.iter().try_for_each(|m| check_method(m))?;
        let mut edits = Vec::new();
        match &rule.action {
            Action::MapRemote { to } => {
                if !regex && Url::parse(to).is_none() {
                    return Err(
                        "the new address must look like http://localhost:3000 or https://example.com/path"
                            .to_owned(),
                    );
                }
                if to.is_empty() {
                    return Err("enter the new address".to_owned());
                }
            }
            Action::MapLocal(answer) => {
                check_status(answer.status)?;
                for (name, value) in &answer.headers {
                    check_header(name, value)?;
                }
                if matches!(&answer.body, LocalBody::File(path) if !path.is_absolute()) {
                    return Err("choose a file or a folder".to_owned());
                }
            }
            Action::Rewrite { edits: list } => {
                if list.is_empty() {
                    return Err("add at least one change".to_owned());
                }
                for edit in list {
                    edits.push(ReadyEdit::new(edit.clone())?);
                }
            }
            Action::Breakpoint {
                request: false,
                response: false,
            } => return Err("choose whether to stop the request, the response or both".to_owned()),
            Action::Dns { address } => {
                if address.parse::<IpAddr>().is_err() {
                    return Err("the address must be an IP address, such as 127.0.0.1".to_owned());
                }
                let host_only = matches!(&pattern, Pattern::Parts { path: None, .. });
                if !host_only || !methods.is_empty() {
                    return Err(
                        "this kind of rule works for a whole host, such as api.example.com, \
                         because the address is needed before the request is known"
                            .to_owned(),
                    );
                }
            }
            _ => {}
        }
        Ok(Self {
            rule,
            pattern,
            edits,
        })
    }

    pub fn matches(&self, method: &str, url: &str) -> bool {
        let methods = &self.rule.matcher.methods;
        (methods.is_empty() || methods.iter().any(|m| m.eq_ignore_ascii_case(method)))
            && self.pattern.matches(url)
    }

    /// Whether some request to this host could match.
    pub fn may_match(&self, host: &str) -> bool {
        self.pattern.may_match(host)
    }

    /// The hosts that this rule is about, as a pattern. `None` if they are not
    /// known.
    pub fn host(&self) -> Option<&str> {
        match &self.pattern {
            Pattern::Parts { host, .. } => Some(host),
            Pattern::Regex(_) => None,
        }
    }

    /// Whether no request to this place will ever need its server.
    pub fn replaces(&self, host: &str, port: u16) -> bool {
        matches!(
            self.rule.action,
            Action::Block | Action::MapLocal(_) | Action::MapRemote { .. }
        ) && self.rule.matcher.methods.is_empty()
            && self.pattern.covers(host, port)
    }

    /// How messages call this rule.
    pub fn label(&self) -> String {
        let kind = self.rule.action.name();
        match self.rule.name.trim() {
            "" => kind.to_owned(),
            name => format!("{kind} \u{201c}{name}\u{201d}"),
        }
    }

    pub fn needs_body(&self, side: Side) -> bool {
        match &self.rule.action {
            Action::Rewrite { .. } => self
                .edits
                .iter()
                .any(|e| e.edit.on == side && e.needs_body()),
            Action::Breakpoint { request, response } => match side {
                Side::Request => *request,
                Side::Response => *response,
            },
            _ => false,
        }
    }

    /// For [`Action::MapRemote`]: where the request goes instead.
    pub fn redirect(&self, url: &str) -> Option<String> {
        let Action::MapRemote { to } = &self.rule.action else {
            return None;
        };
        if let Pattern::Regex(regex) = &self.pattern {
            return Some(edit::redirect(regex, url, to));
        }
        let from = Url::parse(url)?;
        let target = Url::parse(to)?;
        let server = format!("{}://{}", target.scheme(), target.authority);
        let (path, query) = target.path_and_query();
        if path == "/" && query.is_none() {
            return Some(server + &from.path);
        }
        let path = path.trim_end_matches('*');
        let rest = self.pattern.open_path(&from)?;
        let path = match rest.strip_prefix('/') {
            Some(rest) if path.ends_with('/') => format!("{path}{rest}"),
            // A single page keeps its address without a slash at the end.
            Some("") => path.to_owned(),
            _ => format!("{path}{rest}"),
        };
        let query = query.or(from.path_and_query().1);
        let query = query.map(|q| format!("?{q}")).unwrap_or_default();
        Some(format!("{server}{path}{query}"))
    }

    /// For [`LocalBody::File`] with a folder: the file inside it. `None` if the
    /// address tries to leave the folder.
    pub fn file_in(&self, folder: &Path, url: &str) -> Option<PathBuf> {
        let url = Url::parse(url)?;
        let open = match self.pattern {
            Pattern::Regex(_) => url.path_and_query().0.to_owned(),
            Pattern::Parts { .. } => self.pattern.open_path(&url)?,
        };
        let mut path = folder.to_owned();
        let is_folder = open.is_empty() || open.ends_with('/');
        for part in decode_percent(&open)?.split('/') {
            match part {
                "" | "." => {}
                ".." => return None,
                part if part.contains(['\\', ':', '\0']) => return None,
                part => path.push(part),
            }
        }
        if is_folder {
            path.push("index.html");
        }
        Some(path)
    }

    /// For [`Action::Rewrite`].
    pub fn edit_request(&self, request: &mut Request) {
        for ready in self.edits.iter().filter(|e| e.edit.on == Side::Request) {
            ready.apply_to_request(request);
        }
    }

    /// For [`Action::Rewrite`].
    pub fn edit_response(&self, response: &mut Response) {
        for ready in self.edits.iter().filter(|e| e.edit.on == Side::Response) {
            ready.apply_to_response(response);
        }
    }
}

impl Request {
    /// For [`Action::NoCache`]: ask for a fresh copy.
    pub fn without_cache(&mut self) {
        for name in ["If-None-Match", "If-Modified-Since", "If-Range"] {
            remove(&mut self.headers, name);
        }
        set(&mut self.headers, "Cache-Control", "no-cache");
        set(&mut self.headers, "Pragma", "no-cache");
    }
}

impl Response {
    /// For [`Action::NoCache`]: keep the application from storing it.
    pub fn without_cache(&mut self) {
        for name in ["ETag", "Last-Modified", "Expires", "Age"] {
            remove(&mut self.headers, name);
        }
        set(&mut self.headers, "Cache-Control", "no-store");
    }
}

fn decode_percent(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let digit = |b: Option<u8>| char::from(b?).to_digit(16);
            (digit(bytes.next())? * 16 + digit(bytes.next())?) as u8
        } else {
            byte
        });
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Header, find};

    fn rule(url: &str, regex: bool, action: Action) -> Result<Compiled, String> {
        Compiled::new(Rule {
            id: 1,
            name: String::new(),
            enabled: true,
            matcher: Matcher {
                url: url.into(),
                regex,
                methods: vec!["GET".into()],
            },
            by_ai: false,
            action,
        })
    }

    #[test]
    fn requests_are_sent_to_the_mapped_address() {
        for (url, to, from, expected) in [
            (
                "a.b",
                "http://localhost:3000",
                "https://a.b/x?y=1",
                "http://localhost:3000/x?y=1",
            ),
            (
                "a.b",
                "http://c/api",
                "https://a.b/x?y=1",
                "http://c/api/x?y=1",
            ),
            ("a.b", "http://c/api/", "https://a.b/x", "http://c/api/x"),
            (
                "a.b/v1/*",
                "http://c/v2",
                "https://a.b/v1/x/y",
                "http://c/v2/x/y",
            ),
            (
                "a.b/v1/*",
                "http://c/v2/*",
                "https://a.b/v1/x",
                "http://c/v2/x",
            ),
            (
                "a.b/v1*",
                "http://c/v2",
                "https://a.b/v1.5/x",
                "http://c/v2.5/x",
            ),
            (
                "a.b/one",
                "http://c/two",
                "https://a.b/one?q",
                "http://c/two?q",
            ),
            (
                "a.b/one",
                "http://c/two?z",
                "https://a.b/one?q",
                "http://c/two?z",
            ),
            (
                "a.b/search?q=*",
                "http://c/mock",
                "https://a.b/search?q=shoes",
                "http://c/mock?q=shoes",
            ),
            (
                "a.b/search?from=/*",
                "http://c/mock",
                "https://a.b/search?from=/x",
                "http://c/mock?from=/x",
            ),
            (
                "a.b/v1/*?q=*",
                "http://c/v2",
                "https://a.b/v1/x?q=1",
                "http://c/v2/x?q=1",
            ),
            (
                "a.b/шлях/*",
                "http://c/v2",
                "https://a.b/шлях/я",
                "http://c/v2/%D1%8F",
            ),
        ] {
            let compiled = rule(url, false, Action::MapRemote { to: to.into() }).unwrap();
            assert!(compiled.matches("get", from) && !compiled.matches("POST", from));
            assert_eq!(compiled.redirect(from).unwrap(), expected, "{url} {to}");
        }
        let to = "http://$1.test/".to_owned();
        let compiled = rule(r"^https://(\w+)\.b/", true, Action::MapRemote { to }).unwrap();
        assert_eq!(
            compiled.redirect("https://a.b/x").unwrap(),
            "http://a.test/x"
        );
    }

    #[test]
    fn files_stay_inside_their_folder() {
        let answer = Answer {
            status: 200,
            headers: Vec::new(),
            body: LocalBody::Text(String::new()),
        };
        let search = rule("a.b/s?q=*", false, Action::MapLocal(answer.clone())).unwrap();
        assert_eq!(
            search.file_in(Path::new("dir"), "https://a.b/s?q=x"),
            Some(Path::new("dir").join("index.html"))
        );
        let compiled = rule("a.b/s/*", false, Action::MapLocal(answer)).unwrap();
        let file = |url: &str| {
            let path = compiled.file_in(Path::new("dir"), url)?;
            Some(path.to_string_lossy().replace('\\', "/"))
        };
        assert_eq!(
            file("https://a.b/s/x%20y/z.js?v=1").unwrap(),
            "dir/x y/z.js"
        );
        assert_eq!(file("https://a.b/s/").unwrap(), "dir/index.html");
        assert_eq!(file("https://a.b/s/я.js").unwrap(), "dir/я.js");
        for bad in ["../x", "a/%2e%2e/%2e%2e/x", "..%5Cx", "C:/x", "%00", "%zz"] {
            assert_eq!(file(&format!("https://a.b/s/{bad}")), None, "{bad}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        let dns = |address: &str| Action::Dns {
            address: address.into(),
        };
        assert!(rule("a.b", false, dns("1.2.3.4")).is_err(), "has a method");
        assert!(rule("a.b/x", false, Action::Block).is_ok());
        assert!(rule("", false, Action::Block).is_err());
        assert!(rule("(", true, Action::Block).is_err());
        let to = |to: &str| Action::MapRemote { to: to.into() };
        assert!(rule("a.b", false, to("localhost:3000")).is_err());
        assert!(rule("a.b", false, Action::Rewrite { edits: vec![] }).is_err());
    }

    #[test]
    fn caches_are_avoided_on_both_sides() {
        let mut response = Response {
            status: 200,
            headers: vec![
                Header::new("etag", "x"),
                Header::new("cache-control", "max-age=1"),
            ],
            body: None,
        };
        response.without_cache();
        assert_eq!(response.headers, [Header::new("cache-control", "no-store")]);
        let mut request = Request {
            method: "GET".into(),
            url: "http://a/".into(),
            headers: vec![Header::new("if-none-match", "x")],
            body: None,
        };
        request.without_cache();
        assert!(find(&request.headers, "If-None-Match").is_none());
        assert!(find(&request.headers, "pragma").is_some());
    }

    #[test]
    fn the_file_keeps_its_meaning() {
        let text = r#"{"formatVersion":1,"enabled":true,"rules":[
            {"id":1,"name":"dev","enabled":true,"match":{"url":"a.b"},"kind":"mapRemote","to":"http://c"},
            {"id":2,"enabled":false,"match":{"url":"a","regex":true,"methods":["GET"]},"kind":"rewrite",
             "edits":[{"on":"response","change":"setStatus","status":500},
                      {"on":"request","change":"replaceInUrl","find":"a","value":"b"}]},
            {"id":3,"enabled":true,"match":{"url":"a.b"},"kind":"mapLocal","status":200,
             "headers":[["X","1"]],"body":{"text":"hi"}},
            {"id":4,"enabled":true,"byAi":true,"match":{"url":"a.b"},"kind":"throttle",
             "delayMs":1,"downloadKbps":2,"uploadKbps":0}]}"#;
        let set = RuleSet::parse(text.as_bytes()).unwrap();
        assert_eq!(set.rules.len(), 4);
        assert!(set.rules.iter().all(|r| Compiled::new(r.clone()).is_ok()));
        let again = serde_json::to_vec(&set).unwrap();
        assert_eq!(RuleSet::parse(&again).unwrap(), set);

        let newer = br#"{"formatVersion":2,"somethingElse":[]}"#;
        assert!(matches!(RuleSet::parse(newer), Err(RuleFileError::Newer)));
        assert!(matches!(
            RuleSet::parse(b"{"),
            Err(RuleFileError::Damaged(_))
        ));
    }
}
