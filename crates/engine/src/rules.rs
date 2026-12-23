use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock},
    time::SystemTime,
};

use peekwire_core::{Action, Compiled, Request, Response, Rule, RuleSet, Side};
use peekwire_script::Script;
use tokio::sync::oneshot;

use crate::{
    event::{Event, FlowId, Recorder},
    pace::Pace,
};

/// The rules in use, and the messages that wait at a breakpoint.
///
/// Every rule looks at the address and method that the application asked for,
/// whatever other rules make of them. They work in a fixed order:
///
/// 1. Allow and Block
/// 2. Map Remote and Map Local; the first that matches counts
/// 3. No Caching
/// 4. Rewrite, in the order of the list
/// 5. Script, in the order of the list
/// 6. Breakpoint, so that the user sees the result and has the last word
///
/// The request is then sent at the pace of Throttle and to the address from
/// DNS. The response passes through steps 3 to 6 in the same order.
#[derive(Default)]
pub struct Rules {
    active: RwLock<Arc<Vec<Arc<Ready>>>>,
    waiting: Mutex<BTreeMap<u64, Waiting>>,
}

/// An enabled rule.
pub(crate) struct Ready {
    pub(crate) compiled: Compiled,
    pub(crate) script: Option<Arc<Script>>,
    pub(crate) download: Pace,
    pub(crate) upload: Pace,
}

impl Ready {
    fn new(rule: Rule) -> Result<Self, String> {
        let compiled = Compiled::new(rule)?;
        let (mut script, mut limits) = (None, (0, 0));
        match &compiled.rule.action {
            Action::Script { source } => script = Some(Arc::new(Script::new(source)?)),
            Action::Throttle {
                download_kbps,
                upload_kbps,
                ..
            } => limits = (*download_kbps, *upload_kbps),
            _ => {}
        }
        Ok(Self {
            compiled,
            script,
            download: Pace::new(limits.0),
            upload: Pace::new(limits.1),
        })
    }

    pub(crate) fn action(&self) -> &Action {
        &self.compiled.rule.action
    }

    pub(crate) fn needs_body(&self, side: Side) -> bool {
        match &self.script {
            Some(script) => script.handles(side),
            None => self.compiled.needs_body(side),
        }
    }
}

/// The rules that apply to one exchange.
#[derive(Default)]
pub(crate) struct Plan {
    /// Why the request is blocked.
    pub(crate) blocked: Option<String>,
    pub(crate) map: Option<Arc<Ready>>,
    pub(crate) no_cache: Option<Arc<Ready>>,
    pub(crate) rewrites: Vec<Arc<Ready>>,
    pub(crate) scripts: Vec<Arc<Ready>>,
    pub(crate) breakpoints: Vec<Arc<Ready>>,
    pub(crate) dns: Option<Arc<Ready>>,
    pub(crate) throttle: Option<Arc<Ready>>,
}

impl Plan {
    pub(crate) fn breakpoint(&self, side: Side) -> Option<&Arc<Ready>> {
        self.breakpoints
            .iter()
            .find(|rule| rule.compiled.needs_body(side))
    }

    pub(crate) fn needs_body(&self, side: Side) -> bool {
        let mut all = self.rewrites.iter().chain(&self.scripts);
        all.any(|rule| rule.needs_body(side)) || self.breakpoint(side).is_some()
    }
}

/// What waits at a breakpoint.
#[derive(Debug, Clone)]
pub struct Paused {
    /// Of this stop. The same exchange can stop twice.
    pub id: u64,
    pub flow: FlowId,
    /// The breakpoint.
    pub rule: String,
    pub since: SystemTime,
    pub request: Request,
    /// If this is set, the response waits, not the request.
    pub response: Option<Response>,
    /// There is a body that cannot be shown as text.
    pub opaque_body: bool,
}

/// What happens to a paused message.
#[derive(Debug, Clone)]
pub enum Decision {
    Continue,
    /// Only for a request.
    Request(Request),
    /// For a response, or to answer a request without the server.
    Response(Response),
    /// The application gets an error.
    Stop,
}

struct Waiting {
    paused: Paused,
    answer: oneshot::Sender<Decision>,
}

impl Rules {
    /// Replace the rules. Those that cannot be used are left out and returned
    /// with the reason.
    pub fn set(&self, set: &RuleSet) -> Vec<(u64, String)> {
        let mut wrong = Vec::new();
        let mut active = Vec::new();
        for rule in set.rules.iter().filter(|rule| rule.enabled) {
            match Ready::new(rule.clone()) {
                Ok(ready) if set.enabled => active.push(Arc::new(ready)),
                Ok(_) => {}
                Err(error) => wrong.push((rule.id, error)),
            }
        }
        *self.active.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(active);
        wrong
    }

    /// Whether a rule could be used. The error is meant for the user.
    pub fn check(rule: &Rule) -> Result<(), String> {
        Ready::new(rule.clone()).map(drop)
    }

    fn active(&self) -> Arc<Vec<Arc<Ready>>> {
        let active = self.active.read();
        active.unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn plan(&self, method: &str, url: &str) -> Plan {
        let mut plan = Plan::default();
        let (mut has_allow, mut is_allowed) = (false, false);
        for rule in self.active().iter() {
            let is_allow = matches!(rule.action(), Action::Allow);
            has_allow |= is_allow;
            if !rule.compiled.matches(method, url) {
                continue;
            }
            is_allowed |= is_allow;
            let rule = rule.clone();
            match rule.action() {
                Action::Allow => {}
                Action::Block => _ = plan.blocked.get_or_insert(rule.compiled.label()),
                Action::MapRemote { .. } | Action::MapLocal(_) => _ = plan.map.get_or_insert(rule),
                Action::NoCache => _ = plan.no_cache.get_or_insert(rule),
                Action::Rewrite { .. } => plan.rewrites.push(rule),
                Action::Script { .. } => plan.scripts.push(rule),
                Action::Breakpoint { .. } => plan.breakpoints.push(rule),
                Action::Dns { .. } => _ = plan.dns.get_or_insert(rule),
                Action::Throttle { .. } => _ = plan.throttle.get_or_insert(rule),
            }
        }
        if has_allow && !is_allowed {
            plan.blocked = Some("Allow: no rule allows this address".to_owned());
        }
        plan
    }

    /// Whether a rule could give an answer although the server is unreachable.
    pub(crate) fn may_answer(&self, host: &str) -> bool {
        self.active().iter().any(|rule| {
            matches!(rule.action(), Action::Allow)
                || (rule.action().works_without_server() && rule.compiled.may_match(host))
        })
    }

    /// Whether nothing that is asked of this server will reach it.
    pub(crate) fn replaces(&self, host: &str, port: u16) -> bool {
        let active = self.active();
        active.iter().any(|rule| rule.compiled.replaces(host, port))
    }

    /// The address from a DNS rule.
    pub(crate) fn address_of(&self, host: &str, port: u16) -> Option<IpAddr> {
        // A rule may be about a single port. What will be spoken there is not
        // known yet.
        let urls = ["https", "http"].map(|scheme| format!("{scheme}://{host}:{port}/"));
        self.active().iter().find_map(|rule| match rule.action() {
            Action::Dns { address } if urls.iter().any(|url| rule.compiled.matches("", url)) => {
                address.parse().ok()
            }
            _ => None,
        })
    }

    fn waiting(&self) -> MutexGuard<'_, BTreeMap<u64, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Everything that waits at a breakpoint, oldest first.
    pub fn paused(&self) -> Vec<Paused> {
        let waiting = self.waiting();
        waiting.values().map(|w| w.paused.clone()).collect()
    }

    /// Let a paused message go on. Returns an error for the user if the
    /// decision cannot be carried out; the message then still waits.
    pub fn resume(&self, id: u64, decision: Decision) -> Result<(), String> {
        let mut waiting = self.waiting();
        let paused = &waiting.get(&id).ok_or("it is no longer waiting")?.paused;
        match &decision {
            Decision::Request(request) => {
                if paused.response.is_some() {
                    return Err("the request was already sent".to_owned());
                }
                crate::change::check_request(request, &paused.request)?;
            }
            Decision::Response(response) => crate::change::check_response(response)?,
            Decision::Continue | Decision::Stop => {}
        }
        let Some(waiting) = waiting.remove(&id) else {
            return Ok(());
        };
        // The application may have given up in the meantime.
        let gone = |_| "the application is no longer waiting for it".to_owned();
        waiting.answer.send(decision).map_err(gone)
    }

    pub(crate) async fn pause(
        self: &Arc<Self>,
        paused: Paused,
        recorder: &Arc<dyn Recorder>,
    ) -> Decision {
        let (answer, decided) = oneshot::channel();
        let stop = Stop {
            id: paused.id,
            flow: paused.flow,
            rules: self.clone(),
            recorder: recorder.clone(),
        };
        recorder.record(Event::Paused {
            id: paused.flow,
            side: match paused.response {
                Some(_) => Side::Response,
                None => Side::Request,
            },
        });
        self.waiting().insert(stop.id, Waiting { paused, answer });
        // The sender is only dropped together with the entry.
        let decision = decided.await.unwrap_or(Decision::Stop);
        drop(stop);
        decision
    }
}

/// Cleans up, also if the application goes away while its message waits.
struct Stop {
    id: u64,
    flow: FlowId,
    rules: Arc<Rules>,
    recorder: Arc<dyn Recorder>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.rules.waiting().remove(&self.id);
        self.recorder.record(Event::Resumed { id: self.flow });
    }
}
