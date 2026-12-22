use std::sync::{PoisonError, RwLock};

use peekwire_core::wildcard;

/// Host patterns that can be changed while they are in use. The proxy passes on
/// the TLS of such hosts untouched.
#[derive(Debug, Default)]
pub struct HostList(RwLock<Vec<String>>);

impl HostList {
    /// Replace the list. `*` in a pattern stands for any characters, so
    /// `*.example.com` covers every subdomain but not `example.com` itself.
    pub fn set(&self, patterns: impl IntoIterator<Item = String>) {
        let patterns = patterns
            .into_iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = patterns;
    }

    pub fn contains(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let patterns = self.0.read().unwrap_or_else(PoisonError::into_inner);
        patterns.iter().any(|p| wildcard(p, &host).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        for (pattern, host, expected) in [
            ("example.com", "example.com", true),
            ("example.com", "EXAMPLE.com.", true),
            ("example.com", "www.example.com", false),
            ("*.example.com", "a.b.example.com", true),
            ("*.example.com", "example.com", false),
            ("*.example.com", "badexample.com", false),
            ("api-*.example.com", "api-1.example.com", true),
            ("api-*.example.com", "api-.example.com", true),
            ("api-*.example.com", "web.example.com", false),
            ("*a*b", "xaab", true),
            ("*a*b", "xb", false),
            ("a*a", "a", false),
            ("*", "anything", true),
            ("", "example.com", false),
            (" Example.COM ", "example.com", true),
        ] {
            let list = HostList::default();
            list.set([pattern.to_owned()]);
            assert_eq!(list.contains(host), expected, "{pattern:?} {host:?}");
        }
    }
}
