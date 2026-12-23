use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rustls::AlertDescription;
use tokio::{sync::Notify, time::timeout};

use crate::event::ClientId;

/// Reached by three clear refusals in a row, or by more unexplained ones.
const LIMIT: u32 = 6;
/// The application said that it does not accept the certificate.
const REFUSED: u32 = 2;
/// The application hung up during the handshake. Some never say why, but it
/// also happens when a connection is no longer needed.
const HUNG_UP: u32 = 1;
/// For the name of an application. It is usually known by the time it matters.
const NAME_WAIT: Duration = Duration::from_millis(300);
/// If only one application is looked into, every connection needs a name.
const LONG_NAME_WAIT: Duration = Duration::from_secs(2);
const MAX_CLIENTS: usize = 20_000;
const MAX_COUNTS: usize = 10_000;

/// A host that an application only talks to with its original certificate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Rejection {
    pub host: String,
    /// `None` if the application is not known.
    pub app: Option<String>,
}

/// Finds applications that accept only their own certificate for a host, and
/// has their connections passed on untouched so that they work again.
///
/// Other applications are still intercepted for the same host.
#[derive(Debug, Default)]
pub struct Rejections {
    state: Mutex<State>,
    named: Notify,
}

#[derive(Debug, Default)]
struct State {
    enabled: bool,
    clients: BTreeMap<u64, String>,
    /// Clients whose name did not come in time. Nobody waits for it again.
    nameless: BTreeSet<u64>,
    counts: HashMap<Rejection, u32>,
    /// In the order they were found.
    found: Vec<Rejection>,
    /// The only application to look into, if the user chose one.
    only: Option<String>,
}

impl Rejections {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Off until the root certificate is trusted: before that, every
    /// application rejects every host.
    pub fn set_enabled(&self, enabled: bool) {
        let mut state = self.lock();
        if state.enabled != enabled {
            state.enabled = enabled;
            state.counts.clear();
        }
    }

    pub fn list(&self) -> Vec<Rejection> {
        self.lock().found.clone()
    }

    /// Replace what was found, for example with what an earlier run found.
    pub fn set(&self, found: Vec<Rejection>) {
        self.lock().found = found;
    }

    /// Intercept again. A few more refusals bring the entry back.
    pub fn forget(&self, rejection: &Rejection) {
        let mut state = self.lock();
        state.found.retain(|found| found != rejection);
        state.counts.remove(rejection);
    }

    /// Pass on the connections of all applications but this one.
    pub fn set_only(&self, app: Option<String>) {
        self.lock().only = app;
    }

    pub fn only(&self) -> Option<String> {
        self.lock().only.clone()
    }

    /// The user chose to look only into another application.
    pub(crate) async fn leaves_out(&self, client: Option<ClientId>) -> bool {
        let Some(only) = self.only() else {
            return false;
        };
        // Asked for every request, not only for every connection.
        let is_nameless = client.is_some_and(|client| self.lock().nameless.contains(&client.0));
        let wait = if is_nameless {
            Duration::ZERO
        } else {
            LONG_NAME_WAIT
        };
        let app = self.app(client, wait).await;
        if let (Some(client), None) = (client, &app) {
            let mut state = self.lock();
            state.nameless.insert(client.0);
            if state.nameless.len() > MAX_CLIENTS {
                state.nameless.pop_first();
            }
        }
        app.as_ref() != Some(&only)
    }

    /// Name the application behind a connection.
    pub fn name_client(&self, client: ClientId, app: String) {
        let mut state = self.lock();
        state.clients.insert(client.0, app);
        if state.clients.len() > MAX_CLIENTS {
            state.clients.pop_first();
        }
        drop(state);
        self.named.notify_waiters();
    }

    async fn app(&self, client: Option<ClientId>, wait: Duration) -> Option<String> {
        let client = client?.0;
        let known = async {
            loop {
                let named = self.named.notified();
                tokio::pin!(named);
                // Registered before looking, so that no name is missed.
                named.as_mut().enable();
                if let Some(app) = self.lock().clients.get(&client) {
                    return app.clone();
                }
                named.await;
            }
        };
        timeout(wait, known).await.ok()
    }

    async fn key(&self, client: Option<ClientId>, host: &str) -> Rejection {
        Rejection {
            host: host.to_ascii_lowercase(),
            app: self.app(client, NAME_WAIT).await,
        }
    }

    /// `trusts` tells whether another device has the certificate. For this
    /// computer it is `None`, because [`Rejections::set_enabled`] is about that.
    pub(crate) async fn contains(
        &self,
        client: Option<ClientId>,
        trusts: Option<bool>,
        host: &str,
    ) -> bool {
        let relevant = {
            let state = self.lock();
            let same_host = |found: &Rejection| found.host.eq_ignore_ascii_case(host);
            trusts.unwrap_or(state.enabled) && state.found.iter().any(same_host)
        };
        if !relevant {
            return false;
        }
        let key = self.key(client, host).await;
        self.lock().found.contains(&key)
    }

    /// Count a failed handshake. Returns the entry that it brought about.
    pub(crate) async fn failed(
        &self,
        client: Option<ClientId>,
        trusts: Option<bool>,
        host: &str,
        error: &io::Error,
    ) -> Option<Rejection> {
        let weight = weight(error)?;
        if !trusts.unwrap_or(self.lock().enabled) {
            return None;
        }
        let key = self.key(client, host).await;
        let mut state = self.lock();
        if state.counts.len() >= MAX_COUNTS {
            state.counts.clear();
        }
        let count = state.counts.entry(key.clone()).or_default();
        *count += weight;
        if *count < LIMIT || state.found.contains(&key) {
            return None;
        }
        state.counts.remove(&key);
        state.found.push(key.clone());
        Some(key)
    }

    pub(crate) async fn succeeded(&self, client: Option<ClientId>, host: &str) {
        let relevant = {
            let state = self.lock();
            let mut counted = state.counts.keys();
            counted.any(|key| key.host.eq_ignore_ascii_case(host))
        };
        if relevant {
            let key = self.key(client, host).await;
            self.lock().counts.remove(&key);
        }
    }
}

/// How much a handshake error says about the certificate, if anything.
fn weight(error: &io::Error) -> Option<u32> {
    use AlertDescription as Alert;
    let tls = error.get_ref().and_then(|e| e.downcast_ref());
    match (tls, error.kind()) {
        (
            Some(rustls::Error::AlertReceived(
                Alert::BadCertificate
                | Alert::UnsupportedCertificate
                | Alert::CertificateRevoked
                | Alert::CertificateExpired
                | Alert::CertificateUnknown
                | Alert::UnknownCA
                | Alert::AccessDenied,
            )),
            _,
        ) => Some(REFUSED),
        (
            None,
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted,
        ) => Some(HUNG_UP),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nobody_waits_twice_for_a_name() {
        let rejections = Rejections::default();
        let client = Some(ClientId(1));
        assert!(!rejections.leaves_out(client).await);
        rejections.set_only(Some("a".to_owned()));
        assert!(rejections.leaves_out(client).await);
        let again = timeout(LONG_NAME_WAIT / 2, rejections.leaves_out(client));
        assert!(again.await.unwrap());
        // It counts even if it comes late.
        rejections.name_client(ClientId(1), "a".to_owned());
        assert!(!rejections.leaves_out(client).await);
    }

    fn refusal() -> io::Error {
        io::Error::other(rustls::Error::AlertReceived(AlertDescription::UnknownCA))
    }

    fn rejections() -> Rejections {
        let rejections = Rejections::default();
        rejections.set_enabled(true);
        rejections.name_client(ClientId(1), "bank".into());
        rejections.name_client(ClientId(2), "browser".into());
        rejections
    }

    #[tokio::test]
    async fn only_repeated_refusals_by_one_application_count() {
        let (bank, browser) = (Some(ClientId(1)), Some(ClientId(2)));
        let list = rejections();
        assert_eq!(list.failed(bank, None, "a.com", &refusal()).await, None);
        assert_eq!(list.failed(bank, None, "a.com", &refusal()).await, None);
        // Neither another application nor another host changes the count.
        list.succeeded(browser, "a.com").await;
        assert_eq!(list.failed(bank, None, "b.com", &refusal()).await, None);
        let found = Rejection {
            host: "a.com".into(),
            app: Some("bank".into()),
        };
        let third = list.failed(bank, None, "A.com", &refusal()).await;
        assert_eq!(third, Some(found.clone()));
        assert!(list.contains(bank, None, "a.com").await);
        assert!(!list.contains(browser, None, "a.com").await);
        assert!(!list.contains(bank, None, "b.com").await);

        list.forget(&found);
        assert!(!list.contains(bank, None, "a.com").await);
        assert_eq!(list.failed(bank, None, "a.com", &refusal()).await, None);
    }

    #[tokio::test]
    async fn success_starts_the_count_again() {
        let list = rejections();
        let client = Some(ClientId(1));
        for _ in 0..3 {
            for _ in 0..2 {
                assert_eq!(list.failed(client, None, "a.com", &refusal()).await, None);
            }
            list.succeeded(client, "a.com").await;
        }
    }

    #[tokio::test]
    async fn nothing_is_counted_without_a_trusted_certificate() {
        let list = rejections();
        list.set_enabled(false);
        for _ in 0..10 {
            let found = list
                .failed(Some(ClientId(1)), None, "a.com", &refusal())
                .await;
            assert_eq!(found, None);
        }
        assert_eq!(list.list(), []);

        // A phone may have the certificate even if this computer does not.
        let (phone, host) = (Some(ClientId(2)), "a.com");
        for _ in 0..2 {
            assert_eq!(list.failed(phone, Some(true), host, &refusal()).await, None);
        }
        let third = list.failed(phone, Some(true), host, &refusal()).await;
        assert!(third.is_some());
        assert!(list.contains(phone, Some(true), host).await);
        assert!(!list.contains(phone, Some(false), host).await);
    }

    #[tokio::test]
    async fn only_the_chosen_application_is_looked_into() {
        let list = rejections();
        let (bank, browser, unknown) = (ClientId(1), ClientId(2), ClientId(3));
        assert!(!list.leaves_out(Some(unknown)).await);
        list.set_only(Some("browser".into()));
        assert!(!list.leaves_out(Some(browser)).await);
        assert!(list.leaves_out(Some(bank)).await);
        assert!(list.leaves_out(Some(unknown)).await);
        assert!(list.leaves_out(None).await);
        list.set_only(None);
        assert!(!list.leaves_out(Some(bank)).await);
    }

    #[test]
    fn other_errors_say_nothing_about_the_certificate() {
        let alert = |alert| io::Error::other(rustls::Error::AlertReceived(alert));
        assert_eq!(weight(&refusal()), Some(REFUSED));
        assert_eq!(weight(&alert(AlertDescription::ProtocolVersion)), None);
        assert_eq!(weight(&io::ErrorKind::UnexpectedEof.into()), Some(HUNG_UP));
        assert_eq!(weight(&io::ErrorKind::TimedOut.into()), None);
    }
}
