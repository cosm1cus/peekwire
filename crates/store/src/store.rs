use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Bound,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use peekwire_engine::{
    BodyOutcome, ClientId, Direction, Event, FlowId, Opened, Recorder, ServerUse, Target, TlsSide,
};
use serde::Serialize;

use crate::flow::{Flow, FlowKind, Message, Summary, Timing, header, message_cost};

/// The application behind a client connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub name: String,
    pub pid: u32,
    pub path: Option<PathBuf>,
}

impl ClientInfo {
    /// This program itself.
    pub fn own() -> Self {
        Self {
            name: "PeekWire".to_owned(),
            pid: std::process::id(),
            path: std::env::current_exe().ok(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Of a single request or response body.
    pub body: usize,
    /// Of all bodies and messages together. The oldest are removed first,
    /// while their flows stay listed.
    pub content: usize,
    /// Of URLs and headers. Past this, the oldest flows are removed.
    pub metadata: usize,
    pub flows: usize,
}

impl Default for Limits {
    fn default() -> Self {
        const MIB: usize = 1024 * 1024;
        Self {
            body: 64 * MIB,
            content: 512 * MIB,
            metadata: 256 * MIB,
            flows: 200_000,
        }
    }
}

/// Clients whose application is remembered for flows still to come.
const MAX_CLIENTS: usize = 20_000;
/// How far back to look for a flow that just began.
const MAX_LOOK_BACK: usize = 10_000;

/// What happened since an earlier look.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changes {
    /// Pass to the next call.
    pub revision: u64,
    /// Changes when everything was cleared: forget all flows seen before.
    pub generation: u64,
    /// Flows with a lower id were removed.
    pub oldest: u64,
    pub flows: Vec<Summary>,
    /// Another call would return more right away.
    pub more: bool,
}

#[derive(Default)]
struct State {
    flows: BTreeMap<u64, Flow>,
    /// The flow last changed at each revision.
    by_revision: BTreeMap<u64, u64>,
    revision: u64,
    generation: u64,
    /// Flows up to this one belong to an earlier generation.
    cleared: u64,
    paused: bool,
    content: usize,
    metadata: usize,
    /// Content is removed starting after this flow.
    evicted: u64,
    clients: BTreeMap<u64, Arc<ClientInfo>>,
    /// Flows seen before their application was known.
    waiting: HashMap<u64, Vec<u64>>,
    /// Connections made by this program for the user.
    own: BTreeSet<u64>,
}

/// Records traffic in memory and never exceeds its limits for long.
#[derive(Default)]
pub struct Store {
    limits: Limits,
    state: Mutex<State>,
}

impl Store {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic mid-update can only leave a counter or one flow behind.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// While paused, new flows are ignored. Those already listed go on.
    pub fn set_paused(&self, paused: bool) {
        self.lock().paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.lock().paused
    }

    pub fn clear(&self) {
        let mut state = self.lock();
        state.cleared = state
            .flows
            .last_key_value()
            .map_or(state.cleared, |(id, _)| *id);
        state.flows.clear();
        state.by_revision.clear();
        state.waiting.clear();
        state.content = 0;
        state.metadata = 0;
        state.generation += 1;
        state.revision += 1;
    }

    /// Read one flow. Keep `read` short: the proxy waits for it.
    pub fn read<T>(&self, id: u64, read: impl FnOnce(&Flow) -> T) -> Option<T> {
        self.lock().flows.get(&id).map(read)
    }

    /// The ids of all flows, oldest first.
    pub fn ids(&self) -> Vec<u64> {
        self.lock().flows.keys().copied().collect()
    }

    /// The first flow of a connection.
    pub fn flow_of(&self, client: ClientId) -> Option<u64> {
        let state = self.lock();
        let mut newest = state.flows.values().rev().take(MAX_LOOK_BACK);
        newest
            .find(|flow| flow.client == Some(client))
            .map(|flow| flow.id.0)
    }

    /// Add a flow that was not recorded here, even while paused.
    pub fn add(&self, mut flow: Flow) {
        flow.recognise(Direction::ToServer);
        flow.recognise(Direction::ToClient);
        let mut state = self.lock();
        state.content += flow.content_size();
        state.list(flow);
        state.enforce(&self.limits);
    }

    pub fn len(&self) -> usize {
        self.lock().flows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Flows changed after `revision`, at most `limit` of them.
    pub fn changes(&self, revision: u64, limit: usize) -> Changes {
        let state = self.lock();
        let mut changed = state
            .by_revision
            .range((Bound::Excluded(revision), Bound::Unbounded));
        let mut last = revision;
        let mut flows = Vec::new();
        for (at, id) in changed.by_ref().take(limit) {
            last = *at;
            flows.extend(state.flows.get(id).map(Flow::summary));
        }
        let more = changed.next().is_some();
        Changes {
            revision: if more { last } else { state.revision },
            generation: state.generation,
            oldest: state
                .flows
                .first_key_value()
                .map_or(state.cleared + 1, |(id, _)| *id),
            flows,
            more,
        }
    }

    /// Name the application behind a connection reported by
    /// [`Event::ClientConnected`].
    pub fn set_client(&self, client: ClientId, info: ClientInfo) {
        let mut state = self.lock();
        let info = Arc::new(info);
        for id in state.waiting.remove(&client.0).unwrap_or_default() {
            state.update(FlowId(id), |flow| flow.app = Some(info.clone()));
        }
        state.clients.insert(client.0, info);
        if state.clients.len() > MAX_CLIENTS {
            state.clients.pop_first();
        }
    }

    fn apply(&self, event: Event) {
        let mut state = self.lock();
        match event {
            Event::ClientConnected { client, own, .. } => {
                if own {
                    state.own.insert(client.0);
                    let info = Arc::new(ClientInfo::own());
                    state.clients.insert(client.0, info);
                }
                return;
            }
            Event::HostRejected { .. } => return,
            Event::Request {
                id,
                client,
                method,
                uri,
                version,
                headers,
            } => {
                let mut flow = Flow::new(id, FlowKind::Http, &method, uri);
                flow.request_version = version;
                flow.request_headers = headers;
                state.insert(flow, client);
            }
            Event::Response {
                id,
                status,
                version,
                headers,
                server,
            } => state.update(id, |flow| {
                let elapsed = flow.timing.clock.elapsed();
                flow.timing.response_started = Some(elapsed);
                flow.status = Some(status);
                flow.response_version = version;
                flow.response_headers = headers;
                flow.server = server;
                let upgraded = header(&flow.response_headers, "upgrade")
                    .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
                if status == 101 && upgraded {
                    flow.kind = FlowKind::WebSocket;
                }
            }),
            Event::Failed { id, error, server } => state.update(id, |flow| {
                flow.error = Some(error);
                flow.server = server;
                flow.finish();
            }),
            Event::RequestChanged {
                id,
                method,
                uri,
                headers,
            } => state.update(id, |flow| flow.change(method, uri, headers)),
            Event::RuleApplied { id, rule } => state.update(id, |flow| flow.add_rule(rule)),
            Event::Note { id, text } => state.update(id, |flow| flow.add_note(text)),
            Event::Paused { id, side } => state.update(id, |flow| flow.paused = Some(side)),
            Event::Resumed { id } => state.update(id, |flow| flow.paused = None),
            Event::BodyChunk {
                id,
                direction,
                data,
            } => {
                let mut kept = 0;
                state.update(id, |flow| {
                    kept = flow.body_mut(direction).push(&data, self.limits.body);
                });
                state.content += kept;
            }
            Event::Trailers {
                id,
                direction,
                headers,
            } => state.update(id, |flow| flow.set_trailers(direction, headers)),
            Event::BodyEnd {
                id,
                direction,
                outcome,
            } => state.update(id, |flow| {
                flow.end_body(direction, outcome == BodyOutcome::Complete);
            }),
            Event::WebSocketMessage {
                id,
                direction,
                payload,
            } => {
                let Some(id) = id else { return };
                let mut kept = 0;
                state.update(id, |flow| {
                    let message = Message {
                        direction,
                        payload,
                        at: flow.timing.clock.elapsed(),
                    };
                    kept = message_cost(&message);
                    let size = message.size() as u64;
                    flow.body_mut(direction).size += size;
                    flow.kind = FlowKind::WebSocket;
                    flow.messages.push_back(message);
                });
                state.content += kept;
            }
            Event::WebSocketClosed { id } => state.update(id, Flow::finish),
            Event::ConnectFailed {
                id,
                client,
                target,
                error,
                elapsed,
            } => {
                let flow = failed(id, FlowKind::ConnectFailed, &target, error, elapsed);
                state.insert(flow, client);
            }
            Event::TlsFailed {
                id,
                client,
                target,
                side,
                error,
                elapsed,
            } => {
                let kind = match side {
                    TlsSide::Client => FlowKind::ClientTlsFailed,
                    TlsSide::Server => FlowKind::ServerTlsFailed,
                };
                state.insert(failed(id, kind, &target, error, elapsed), client);
            }
            Event::TunnelOpened {
                id,
                client,
                target,
                reason,
                server,
            } => {
                let mut flow = Flow::new(id, FlowKind::Tunnel, "CONNECT", address(&target));
                flow.tunnel = Some(reason);
                flow.server = server.map(|connection| ServerUse {
                    connection,
                    opened: Opened::Before,
                });
                state.insert(flow, client);
            }
            Event::TunnelClosed {
                id,
                to_server,
                to_client,
            } => state.update(id, |flow| {
                flow.request_body.size = to_server;
                flow.response_body.size = to_client;
                if to_server == 0 && to_client == 0 {
                    flow.kind = FlowKind::Unused;
                }
                flow.finish();
            }),
        }
        state.enforce(&self.limits);
    }
}

impl Recorder for Store {
    fn record(&self, event: Event) {
        self.apply(event);
    }
}

fn address(target: &Target) -> String {
    format!("{}:{}", target.host, target.port)
}

fn failed(id: FlowId, kind: FlowKind, target: &Target, error: String, elapsed: Duration) -> Flow {
    let mut flow = Flow::new(id, kind, "CONNECT", address(target));
    flow.error = Some(error);
    flow.timing = Timing::over(elapsed);
    flow
}

impl State {
    fn insert(&mut self, mut flow: Flow, client: Option<ClientId>) {
        let own = client.is_some_and(|client| self.own.remove(&client.0));
        // Whoever sends a request wants to see what came of it.
        if self.paused && !own {
            return;
        }
        let id = flow.id.0;
        flow.client = client;
        if let Some(ClientId(client)) = client {
            flow.app = self.clients.get(&client).cloned();
            if flow.app.is_none() {
                self.waiting.entry(client).or_default().push(id);
            }
        }
        self.list(flow);
    }

    fn list(&mut self, mut flow: Flow) {
        let id = flow.id.0;
        self.revision += 1;
        flow.revision = self.revision;
        self.by_revision.insert(self.revision, id);
        self.metadata += flow.metadata_size();
        self.flows.insert(id, flow);
    }

    /// Change a flow, unless it was never recorded or is gone.
    fn update(&mut self, id: FlowId, change: impl FnOnce(&mut Flow)) {
        let Some(flow) = self.flows.get_mut(&id.0) else {
            return;
        };
        let before = flow.metadata_size();
        change(flow);
        self.metadata = self.metadata + flow.metadata_size() - before;
        self.by_revision.remove(&flow.revision);
        self.revision += 1;
        flow.revision = self.revision;
        self.by_revision.insert(self.revision, id.0);
    }

    fn enforce(&mut self, limits: &Limits) {
        while self.flows.len() > limits.flows || self.metadata > limits.metadata {
            let Some((_, flow)) = self.flows.pop_first() else {
                break;
            };
            self.by_revision.remove(&flow.revision);
            self.metadata -= flow.metadata_size();
            self.content -= flow.content_size();
            if let Some(ClientId(client)) = flow.client {
                self.waiting.remove(&client);
            }
        }
        // A second pass reaches open flows that grew after the first one.
        let mut passes = 0;
        while self.content > limits.content && passes < 2 {
            let next = self
                .flows
                .range((Bound::Excluded(self.evicted), Bound::Unbounded))
                .next()
                .map(|(id, _)| *id);
            let Some(id) = next else {
                self.evicted = 0;
                passes += 1;
                continue;
            };
            self.evicted = id;
            let mut freed = 0;
            let evict = |flow: &mut Flow| {
                freed = flow.content_size();
                flow.request_body.evict();
                flow.response_body.evict();
                flow.messages_evicted += flow.messages.len() as u64;
                flow.messages.clear();
            };
            if self.flows.get(&id).is_some_and(|f| f.content_size() > 0) {
                self.update(FlowId(id), evict);
            }
            self.content -= freed;
        }
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use peekwire_engine::{Header, Payload, Side};

    use super::*;
    use crate::body::BodyState;

    fn request(id: u64) -> Event {
        Event::Request {
            id: FlowId(id),
            client: Some(ClientId(id)),
            method: "GET".into(),
            uri: format!("https://example.com/{id}"),
            version: "HTTP/1.1".into(),
            headers: vec![],
        }
    }

    fn response(id: u64, headers: &[(&str, &str)]) -> Event {
        Event::Response {
            id: FlowId(id),
            status: 200,
            version: "HTTP/1.1".into(),
            headers: headers
                .iter()
                .map(|(name, value)| Header {
                    name: (*name).into(),
                    value: Bytes::copy_from_slice(value.as_bytes()),
                })
                .collect(),
            server: None,
        }
    }

    fn chunk(id: u64, size: usize) -> Event {
        Event::BodyChunk {
            id: FlowId(id),
            direction: Direction::ToClient,
            data: Bytes::from(vec![b'x'; size]),
        }
    }

    fn end(id: u64, outcome: BodyOutcome) -> Event {
        Event::BodyEnd {
            id: FlowId(id),
            direction: Direction::ToClient,
            outcome,
        }
    }

    fn ids(changes: &Changes) -> Vec<u64> {
        changes.flows.iter().map(|flow| flow.id).collect()
    }

    #[test]
    fn failures_and_empty_tunnels() {
        let store = Store::new(Limits::default());
        let target = Target {
            host: "example.com".into(),
            port: 443,
        };
        store.record(Event::ConnectFailed {
            id: FlowId(1),
            client: None,
            target: target.clone(),
            error: "refused".into(),
            elapsed: Duration::from_millis(250),
        });
        for (id, to_server) in [(2, 0), (3, 10)] {
            store.record(Event::TunnelOpened {
                id: FlowId(id),
                client: None,
                target: target.clone(),
                reason: peekwire_engine::TunnelReason::NotHttp,
                server: None,
            });
            store.record(Event::TunnelClosed {
                id: FlowId(id),
                to_server,
                to_client: 0,
            });
        }
        let flows = store.changes(0, 10).flows;
        assert_eq!(flows[0].duration, Some(250.0));
        let kinds: Vec<_> = flows.iter().map(|flow| flow.kind).collect();
        assert_eq!(
            kinds,
            [FlowKind::ConnectFailed, FlowKind::Unused, FlowKind::Tunnel]
        );
    }

    #[test]
    fn failures_inside_successful_answers_are_noticed() {
        let store = Store::default();
        let post = |id: u64, url: &str, kind: &str, body: &'static str| {
            let direction = Direction::ToServer;
            store.record(Event::Request {
                id: FlowId(id),
                client: None,
                method: "POST".into(),
                uri: url.into(),
                version: "HTTP/2.0".into(),
                headers: vec![Header::new("content-type", kind)],
            });
            store.record(Event::BodyChunk {
                id: FlowId(id),
                direction,
                data: body.into(),
            });
            store.record(Event::BodyEnd {
                id: FlowId(id),
                direction,
                outcome: BodyOutcome::Complete,
            });
        };
        let answer = r#"{"errors":[{"message":"No access"}]}"#;
        post(
            1,
            "https://a/graphql",
            "application/json",
            r#"{"query":"query Me{me}"}"#,
        );
        store.record(response(1, &[("content-type", "application/json")]));
        store.record(Event::BodyChunk {
            id: FlowId(1),
            direction: Direction::ToClient,
            data: answer.into(),
        });
        store.record(end(1, BodyOutcome::Complete));

        post(2, "https://a/shop.Cart/Add", "application/grpc", "");
        store.record(response(2, &[("content-type", "application/grpc")]));
        store.record(end(2, BodyOutcome::Complete));
        // These come last, whatever the order of events.
        store.record(Event::Trailers {
            id: FlowId(2),
            direction: Direction::ToClient,
            headers: vec![Header::new("grpc-status", "5")],
        });
        // An ordinary answer that has errors as well.
        post(3, "https://a/", "application/json", "{}");
        store.record(response(3, &[("content-type", "application/json")]));
        store.record(Event::BodyChunk {
            id: FlowId(3),
            direction: Direction::ToClient,
            data: answer.into(),
        });
        store.record(end(3, BodyOutcome::Complete));

        let flows = store.changes(0, 10).flows;
        let found: Vec<_> = flows
            .iter()
            .map(|flow| (flow.operation.as_deref(), flow.problem.as_deref()))
            .collect();
        let expected = [
            (Some("query Me"), Some("No access")),
            (None, Some("NOT_FOUND")),
            (None, None),
        ];
        assert_eq!(found, expected);
        check(&store);
    }

    /// The counters must agree with what is really stored.
    fn check(store: &Store) {
        let state = store.lock();
        let content: usize = state.flows.values().map(Flow::content_size).sum();
        let metadata: usize = state.flows.values().map(Flow::metadata_size).sum();
        assert_eq!((state.content, state.metadata), (content, metadata));
        assert_eq!(state.by_revision.len(), state.flows.len());
        assert!(state.content <= store.limits.content);
    }

    #[test]
    fn an_exchange_is_summarised() {
        let store = Store::default();
        store.record(request(1));
        store.record(response(1, &[("Content-Type", "Text/HTML; charset=utf-8")]));
        store.record(chunk(1, 5));
        assert_eq!(store.changes(0, 10).flows[0].duration, None);
        store.record(end(1, BodyOutcome::Complete));
        let summary = store.changes(0, 10).flows.remove(0);
        assert_eq!(summary.host, "example.com");
        assert_eq!(summary.status, Some(200));
        assert_eq!(summary.mime.as_deref(), Some("text/html"));
        assert_eq!(summary.response_size, 5);
        assert!(summary.duration.is_some());
        check(&store);
    }

    #[test]
    fn what_rules_did_is_kept() {
        let store = Store::default();
        store.record(request(1));
        let id = FlowId(1);
        for _ in 0..2 {
            store.record(Event::RuleApplied {
                id,
                rule: "Rewrite".into(),
            });
        }
        store.record(Event::Note {
            id,
            text: "hello".into(),
        });
        store.record(Event::Paused {
            id,
            side: Side::Request,
        });
        for host in ["b.test", "c.test"] {
            store.record(Event::RequestChanged {
                id,
                method: "GET".into(),
                uri: format!("http://{host}/"),
                headers: Vec::new(),
            });
        }
        let summary = store.changes(0, 10).flows.remove(0);
        assert_eq!(summary.host, "c.test");
        assert!(summary.by_rules && summary.paused);
        store.record(Event::Resumed { id });
        assert!(!store.changes(0, 10).flows[0].paused);
        store.read(1, |flow| {
            assert_eq!((flow.rules.len(), flow.notes.len()), (1, 1));
            assert!(flow.asked.as_ref().unwrap().url.contains("example.com"));
        });
        check(&store);
    }

    #[test]
    fn each_change_is_reported_once() {
        let store = Store::default();
        for id in 1..=5 {
            store.record(request(id));
        }
        let first = store.changes(0, 3);
        assert_eq!((ids(&first), first.more), (vec![1, 2, 3], true));
        let second = store.changes(first.revision, 3);
        assert_eq!((ids(&second), second.more), (vec![4, 5], false));
        assert!(store.changes(second.revision, 3).flows.is_empty());
        store.record(response(2, &[]));
        store.record(chunk(2, 1));
        let third = store.changes(second.revision, 3);
        assert_eq!(ids(&third), [2]);
    }

    #[test]
    fn clearing_starts_a_new_generation() {
        let store = Store::default();
        store.record(request(1));
        let before = store.changes(0, 10);
        store.clear();
        store.record(chunk(1, 5));
        let after = store.changes(before.revision, 10);
        assert_ne!(after.generation, before.generation);
        assert!(after.flows.is_empty() && after.oldest > 1);
        store.record(request(2));
        assert_eq!(ids(&store.changes(after.revision, 10)), [2]);
        check(&store);
    }

    #[test]
    fn old_content_goes_first_and_flows_stay() {
        let store = Store::new(Limits {
            content: 250,
            ..Limits::default()
        });
        for id in 1..=4 {
            store.record(request(id));
            store.record(chunk(id, 100));
            check(&store);
        }
        let kept = |id| store.read(id, |f| f.response_body.data().len()).unwrap();
        assert_eq!([kept(1), kept(2), kept(3), kept(4)], [0, 0, 100, 100]);
        assert!(store.read(1, |f| f.response_body.evicted).unwrap());
        assert_eq!(store.read(1, |f| f.response_body.size), Some(100));
        assert_eq!(store.len(), 4);
    }

    #[test]
    fn a_growing_socket_cannot_exceed_the_limit() {
        let store = Store::new(Limits {
            content: 10_000,
            ..Limits::default()
        });
        store.record(request(1));
        store.record(request(2));
        for _ in 0..1000 {
            store.record(Event::WebSocketMessage {
                id: Some(FlowId(1)),
                direction: Direction::ToClient,
                payload: Payload::Text("x".repeat(100)),
            });
            check(&store);
        }
        let summary = store.changes(0, 10).flows.remove(1);
        assert_eq!((summary.id, summary.messages), (1, 1000));
        assert_eq!(summary.response_size, 100_000);
    }

    #[test]
    fn the_oldest_flows_are_removed_past_the_limit() {
        let store = Store::new(Limits {
            flows: 3,
            ..Limits::default()
        });
        for id in 1..=5 {
            store.record(request(id));
            store.record(chunk(id, 10));
        }
        check(&store);
        let changes = store.changes(0, 10);
        assert_eq!((ids(&changes), changes.oldest), (vec![3, 4, 5], 3));
        assert!(store.lock().waiting.len() <= 3);
    }

    #[test]
    fn applications_are_named_late_or_early() {
        let store = Store::default();
        let info = |name: &str| ClientInfo {
            name: name.into(),
            pid: 1,
            path: None,
        };
        store.record(request(1));
        store.set_client(ClientId(1), info("late"));
        store.set_client(ClientId(2), info("early"));
        store.record(request(2));
        let apps: Vec<_> = store
            .changes(0, 10)
            .flows
            .into_iter()
            .map(|f| f.app)
            .collect();
        assert_eq!(apps, [Some("late".to_owned()), Some("early".to_owned())]);
    }

    #[test]
    fn pausing_ignores_new_flows_only() {
        let store = Store::default();
        store.record(request(1));
        store.set_paused(true);
        store.record(request(2));
        store.record(response(1, &[]));
        store.set_paused(false);
        store.record(response(2, &[]));
        let changes = store.changes(0, 10);
        assert_eq!(ids(&changes), [1]);
        assert_eq!(changes.flows[0].status, Some(200));
    }

    #[test]
    fn a_body_cut_short_is_broken_unless_it_was_all_there() {
        let store = Store::default();
        for (id, length) in [(1, "5"), (2, "9")] {
            store.record(request(id));
            store.record(response(id, &[("content-length", length)]));
            store.record(chunk(id, 5));
            store.record(end(id, BodyOutcome::Aborted));
        }
        let state = |id| store.read(id, |f| f.response_body.state).unwrap();
        assert_eq!(state(1), BodyState::Complete);
        assert_eq!(state(2), BodyState::Broken);
    }
}
