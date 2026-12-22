//! Tools that change something. Each waits until the user agrees.

use std::{fmt::Write, future::Future, time::Duration};

use http::request::Parts;
use peekwire_core::{
    Action, Compiled, Header, LocalBody, Matcher, Request, Response, Rule, Url, remove, set,
};
use peekwire_engine::{Decision, OutgoingRequest, Paused};
use peekwire_store::{Draft, secret};
use rmcp::{
    handler::server::{common::Extension, wrapper::Parameters},
    schemars, tool, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    approval::Approval,
    tools::{Access, Reply, Tools, agent, flow, reply},
    view::{cut, detail},
};

/// Many clients give up after a minute.
const WAIT: Duration = Duration::from_secs(50);
/// For the response to a request that was sent.
const RESPONSE_WAIT: Duration = Duration::from_secs(30);
/// Of a paused body.
const MAX_BODY: usize = 20_000;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SaveRule {
    /// The rule to replace, from list_rules. Leave it out to add a rule.
    id: Option<u64>,
    /// A short name that tells the user what the rule is for.
    name: String,
    /// The requests it is about: an address without its query, in which * stands
    /// for any characters, such as "api.example.com/users/*". Scheme, port and path
    /// can be left out and then match anything.
    url: String,
    /// Only requests with these methods. All, if left out.
    #[serde(default)]
    methods: Vec<String>,
    /// False keeps the rule without using it.
    enabled: Option<bool>,
    action: Action,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RuleId {
    /// From list_rules.
    id: u64,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
struct NewHeader {
    name: String,
    value: String,
}

/// Changes to a message. Whatever is left out stays as it is.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(default)]
struct Changes {
    /// Headers to set. Others stay, including those that you see as HIDDEN.
    set_headers: Vec<NewHeader>,
    /// Names of headers to remove.
    remove_headers: Vec<String>,
    /// A new body as text, in full.
    body: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Resume {
    /// Go on, with changes if there are any.
    Continue,
    /// Answer a paused request without sending it to the server. Needs a status.
    Answer,
    /// Fail the request. The application gets an error.
    Stop,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ResumeRequest {
    /// The pause_id from paused_requests.
    pause_id: u64,
    action: Resume,
    /// For a paused request: another address on the same server.
    url: Option<String>,
    /// For a paused request.
    method: Option<String>,
    /// For a paused response or an answer.
    status: Option<u16>,
    #[serde(flatten)]
    changes: Changes,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SendRequest {
    /// Repeat this recorded request, with its credentials. The other fields then
    /// change it. Leave it out to write a request from scratch.
    repeat_id: Option<u64>,
    /// GET by default.
    method: Option<String>,
    /// The whole address. A repeated request must stay on the same server.
    url: Option<String>,
    #[serde(flatten)]
    changes: Changes,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AwaitApproval {
    /// From the tool that asked for it.
    approval_id: u64,
}

fn is_loopback(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn no_placeholder(texts: &[&str]) -> Result<(), String> {
    if texts.iter().any(|text| text.contains(secret::HIDDEN)) {
        return Err(format!(
            "{0} stands for a value that you may not see, so it cannot be sent. Leave such headers out of set_headers and they stay as they are. A body with a hidden value can only be kept whole.",
            secret::HIDDEN
        ));
    }
    Ok(())
}

impl Changes {
    fn check(&self) -> Result<(), String> {
        for header in &self.set_headers {
            peekwire_core::check_header(&header.name, &header.value)?;
            no_placeholder(&[&header.value])?;
        }
        no_placeholder(&[self.body.as_deref().unwrap_or_default()])
    }

    fn apply(&self, headers: &mut Vec<Header>, body: &mut Option<String>) {
        for name in &self.remove_headers {
            remove(headers, name);
        }
        for header in &self.set_headers {
            set(headers, &header.name, &header.value);
        }
        if let Some(new) = &self.body {
            *body = Some(new.clone());
        }
    }

    fn describe(&self, out: &mut String) {
        for header in &self.set_headers {
            let _ = writeln!(out, "Set header {}: {}", header.name, header.value);
        }
        for name in &self.remove_headers {
            let _ = writeln!(out, "Remove header {name}");
        }
        if let Some(body) = &self.body {
            let _ = writeln!(out, "Body:\n{body}");
        }
    }
}

impl Access {
    fn allows(&self, url: &str) -> Result<(), String> {
        let url = Url::parse(url).ok_or("the address must look like https://example.com/path")?;
        if self.hosts.contains(url.host) {
            return Ok(());
        }
        Err(format!(
            "the user has not allowed {} for AI access. Ask them to allow it in PeekWire under AI access",
            url.host
        ))
    }

    /// Whether an AI client may know and change everything about a rule.
    fn may_have(&self, rule: &Rule) -> Result<(), String> {
        let compiled = Compiled::new(rule.clone())?;
        let host = compiled.host().unwrap_or("*");
        if !self.hosts.contains(host) {
            return Err(format!(
                "the user has not allowed {host} for AI access. A rule must name a host that is allowed"
            ));
        }
        match &rule.action {
            Action::MapRemote { to } => {
                let is_local = Url::parse(to).is_some_and(|url| is_loopback(url.host));
                if !is_local {
                    self.allows(to)?;
                }
            }
            Action::MapLocal(answer) => {
                if let LocalBody::File(_) = answer.body {
                    return Err("write the body as text: AI clients cannot serve files".to_owned());
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The rule with this id, if it was made by an AI client.
    fn own_rule(&self, id: u64) -> Result<Rule, String> {
        let rules = self.rules.list().rules;
        let rule = rules.into_iter().find(|rule| rule.id == id && rule.by_ai);
        rule.filter(|rule| self.may_have(rule).is_ok())
            .ok_or_else(|| {
                format!("there is no rule {id} that you may change: only rules made by AI can be")
            })
    }

    fn paused(&self) -> Vec<Paused> {
        let mut paused = self.rules.active().paused();
        paused.retain(|paused| {
            Url::parse(&paused.request.url).is_some_and(|url| self.hosts.contains(url.host))
        });
        paused
    }

    /// What will be sent. The body is as text if it can be.
    fn prepare(&self, wanted: &SendRequest) -> Result<OutgoingRequest, String> {
        wanted.changes.check()?;
        let url = wanted.url.as_deref().unwrap_or_default();
        no_placeholder(&[url])?;
        let (mut request, mut body) = match wanted.repeat_id {
            Some(id) => {
                // Checks that the client may see it. The secrets are needed here.
                flow(self, id)?;
                let draft = self.store.read(id, |flow| flow.to_draft());
                let (request, draft) = draft.ok_or("this request is gone")??;
                match draft {
                    Draft::Text(text) => (request, Some(text)),
                    Draft::Opaque => (request, None),
                }
            }
            None => {
                let request = OutgoingRequest {
                    method: "GET".to_owned(),
                    url: url.to_owned(),
                    headers: Vec::new(),
                    body: Vec::new().into(),
                    http1_only: false,
                };
                (request, None)
            }
        };
        if let Some(url) = &wanted.url {
            let is_same = match (Url::parse(&request.url), Url::parse(url)) {
                (Some(old), Some(new)) => old.same_origin(&new),
                _ => false,
            };
            if wanted.repeat_id.is_some() && !is_same {
                return Err(
                    "a repeated request must stay on the same server, because it carries credentials"
                        .to_owned(),
                );
            }
            request.url.clone_from(url);
        }
        self.allows(&request.url)?;
        if let Some(method) = &wanted.method {
            request.method.clone_from(method);
        }
        wanted.changes.apply(&mut request.headers, &mut body);
        if let Some(body) = body {
            request.body = body.into_bytes().into();
        }
        Ok(request)
    }

    async fn send(&self, request: OutgoingRequest) -> Reply {
        let sending = (self.sender)()?
            .prepare(request)
            .map_err(|error| error.to_string())?;
        let client = sending.client();
        let mut run = tokio::spawn(sending.run());
        let ended = tokio::time::timeout(RESPONSE_WAIT, &mut run).await;
        match self.store.flow_of(client).map(|id| flow(self, id)) {
            Some(Ok(flow)) => reply(&json!({"sent": true, "request": detail(&flow)})),
            Some(Err(_)) => Ok(
                "It was sent, but a rule of the user led it to a host that you may not see."
                    .to_owned(),
            ),
            None => Err(match ended {
                Ok(Ok(Err(error))) => format!("it could not be sent: {error}"),
                _ => "it was sent, but not recorded".to_owned(),
            }),
        }
    }
}

fn about_rule(rule: &Rule) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "For: {}", rule.matcher.url);
    if !rule.matcher.methods.is_empty() {
        let _ = writeln!(out, "Methods: {}", rule.matcher.methods.join(", "));
    }
    if !rule.enabled {
        let _ = writeln!(out, "Switched off for now");
    }
    match &rule.action {
        Action::Script { source } => _ = write!(out, "Script:\n{source}"),
        Action::MapRemote { to } => _ = write!(out, "Send to: {to}"),
        action => {
            _ = write!(
                out,
                "{}",
                serde_json::to_string_pretty(action).unwrap_or_default()
            )
        }
    }
    out
}

fn warning(action: &Action) -> Option<String> {
    let text = match action {
        Action::Script { .. } => {
            "A script sees everything in the requests it is about, including passwords and tokens that are otherwise hidden from AI. Read it before you allow it."
        }
        Action::Allow => "Everything that no Allow rule matches will be blocked, on all hosts.",
        Action::Breakpoint { .. } => {
            "Applications will wait until each matching request is continued."
        }
        Action::Dns { .. } => "Applications will connect to another computer for this host.",
        _ => return None,
    };
    Some(text.to_owned())
}

fn label(rule: &Rule) -> String {
    Compiled::new(rule.clone()).map_or_else(|error| error, |rule| rule.label())
}

fn show_message(headers: &[Header], body: Option<&String>, opaque: bool) -> Value {
    let kind = peekwire_core::find(headers, "content-type");
    let kind = kind.map_or("".into(), |h| String::from_utf8_lossy(&h.value));
    let lines: Vec<_> = secret::hide_headers(headers)
        .iter()
        .map(|h| format!("{}: {}", h.name, String::from_utf8_lossy(&h.value)))
        .collect();
    json!({
        "headers": lines,
        "body": match body {
            Some(body) => cut(&secret::hide_text(body, &kind), MAX_BODY),
            None if opaque => "binary or too large, and can only be replaced".to_owned(),
            None => String::new(),
        },
    })
}

#[tool_router(router = acting, vis = "pub(crate)")]
impl Tools {
    #[tool(
        description = "List the rules that change traffic, in the order in which rules of one kind are used. Requests pass Allow and Block, then Map Remote or Map Local, No Caching, Rewrite, Script and Breakpoint. Rules made by the user are shown without details.",
        annotations(title = "List rules", read_only_hint = true)
    )]
    async fn list_rules(&self) -> Reply {
        let access = &self.0;
        let set = access.rules.list();
        let wrong = access.rules.wrong();
        let (mut shown, mut others) = (Vec::new(), 0);
        for rule in &set.rules {
            let compiled = Compiled::new(rule.clone());
            let host = compiled.as_ref().ok().and_then(Compiled::host);
            if !access.hosts.contains(host.unwrap_or("*")) {
                others += 1;
                continue;
            }
            let mut row = if rule.by_ai && access.may_have(rule).is_ok() {
                json!(rule)
            } else {
                json!({
                    "id": rule.id,
                    "enabled": rule.enabled,
                    "rule": label(rule),
                    "url": secret::hide_url(&rule.matcher.url),
                    "made_by": "the user",
                })
            };
            if let Some((_, reason)) = wrong.iter().find(|(id, _)| *id == rule.id) {
                row["does_not_work"] = reason.as_str().into();
            }
            shown.push(row);
        }
        let mut out = json!({"rules_are_on": set.enabled, "rules": shown});
        if others > 0 {
            out["note"] =
                format!("{others} more rules are about hosts that you may not see.").into();
        }
        reply(&out)
    }

    #[tool(
        description = "Add a rule that changes traffic, or replace one that was made by AI. The user must allow it. Kinds: block, allow, mapRemote (send to another server), mapLocal (answer with a fixed text), noCache, rewrite (change headers, body, address or status), script (JavaScript with onRequest(request) and onResponse(response, request), which change the object they get), breakpoint, dns and throttle.",
        annotations(title = "Save rule", destructive_hint = true, idempotent_hint = false)
    )]
    async fn save_rule(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(wanted): Parameters<SaveRule>,
    ) -> Reply {
        let access = &self.0;
        let rule = Rule {
            id: wanted.id.unwrap_or(0),
            name: cut(wanted.name.trim(), 80),
            enabled: wanted.enabled.unwrap_or(true),
            matcher: Matcher {
                url: wanted.url,
                regex: false,
                methods: wanted.methods,
            },
            by_ai: true,
            action: wanted.action,
        };
        peekwire_engine::Rules::check(&rule)?;
        access.may_have(&rule)?;
        let mut details = about_rule(&rule);
        let verb = match wanted.id {
            Some(id) => {
                let old = about_rule(&access.own_rule(id)?);
                details = format!("{details}\n\nIt replaces this rule:\n{old}");
                "Change"
            }
            None => "Add",
        };
        let approval = Approval {
            id: 0,
            client: agent(&parts),
            title: format!("{verb} the rule {}", label(&rule)),
            details,
            warning: warning(&rule.action),
        };
        let access = access.clone();
        self.ask(approval, async move {
            // Things may have changed while the user was thinking.
            access.may_have(&rule)?;
            if rule.id != 0 {
                access.own_rule(rule.id)?;
            }
            let id = access.rules.save(rule)?;
            let mut out = json!({"saved": true, "id": id});
            if !access.rules.list().enabled {
                out["note"] = "The user has turned all rules off, so it does nothing yet.".into();
            }
            reply(&out)
        })
        .await
    }

    #[tool(
        description = "Delete a rule that was made by AI. The user must allow it.",
        annotations(title = "Delete rule", destructive_hint = true)
    )]
    async fn delete_rule(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(RuleId { id }): Parameters<RuleId>,
    ) -> Reply {
        let rule = self.0.own_rule(id)?;
        let approval = Approval {
            id: 0,
            client: agent(&parts),
            title: format!("Delete the rule {}", label(&rule)),
            details: about_rule(&rule),
            warning: None,
        };
        let access = self.0.clone();
        self.ask(approval, async move {
            access.own_rule(id)?;
            access.rules.delete(id)?;
            reply(&json!({"deleted": true}))
        })
        .await
    }

    #[tool(
        description = "Show the requests and responses that wait at a breakpoint.",
        annotations(title = "Paused requests", read_only_hint = true)
    )]
    async fn paused_requests(&self) -> Reply {
        let show = |paused: &Paused| {
            let request = &paused.request;
            let mut row = json!({
                "pause_id": paused.id,
                "request_id": paused.flow.0,
                "breakpoint": paused.rule,
                "waiting_seconds": paused.since.elapsed().unwrap_or_default().as_secs(),
                "waits": if paused.response.is_some() { "response" } else { "request" },
                "method": request.method,
                "url": secret::hide_url(&request.url),
            });
            let message = match &paused.response {
                Some(response) => {
                    row["status"] = response.status.into();
                    show_message(
                        &response.headers,
                        response.body.as_ref(),
                        paused.opaque_body,
                    )
                }
                None => show_message(&request.headers, request.body.as_ref(), paused.opaque_body),
            };
            row["message"] = message;
            row
        };
        let paused: Vec<_> = self.0.paused().iter().map(show).collect();
        reply(&json!({"paused": paused}))
    }

    #[tool(
        description = "Let a request or response that waits at a breakpoint go on, changed or not, answer it, or stop it. The user must allow it.",
        annotations(title = "Resume request", destructive_hint = true)
    )]
    async fn resume_request(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(wanted): Parameters<ResumeRequest>,
    ) -> Reply {
        let access = &self.0;
        let paused = access.paused();
        let paused = paused.iter().find(|paused| paused.id == wanted.pause_id);
        let paused = paused.ok_or("nothing with this pause_id is waiting")?;
        let decision = decision(paused, &wanted)?;
        // The title ends up in the log.
        let url = secret::hide_url(&paused.request.url);
        let what = match paused.response {
            Some(_) => "response from",
            None => "request to",
        };
        let verb = match wanted.action {
            Resume::Continue => "Continue",
            Resume::Answer => "Answer",
            Resume::Stop => "Stop",
        };
        let mut details = String::new();
        for (name, value) in [("Method", &wanted.method), ("Address", &wanted.url)] {
            if let Some(value) = value {
                let _ = writeln!(details, "{name}: {value}");
            }
        }
        if let Some(status) = wanted.status {
            let _ = writeln!(details, "Status: {status}");
        }
        wanted.changes.describe(&mut details);
        if details.is_empty() {
            details = "Without changes".to_owned();
        }
        let approval = Approval {
            id: 0,
            client: agent(&parts),
            title: format!("{verb} the paused {what} {}", cut(&url, 200)),
            details,
            warning: None,
        };
        let access = access.clone();
        self.ask(approval, async move {
            access.rules.active().resume(wanted.pause_id, decision)?;
            reply(&json!({"resumed": true}))
        })
        .await
    }

    #[tool(
        description = "Send a request through PeekWire: a recorded one again, changed or not, or a new one. The user must allow it. Returns the recorded result.",
        annotations(
            title = "Send request",
            destructive_hint = true,
            open_world_hint = true
        )
    )]
    async fn send_request(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(wanted): Parameters<SendRequest>,
    ) -> Reply {
        let request = self.0.prepare(&wanted)?;
        let mut details = format!("{} {}\n", request.method, request.url);
        if let Some(id) = wanted.repeat_id {
            let _ = writeln!(details, "Request {id} again, with its headers and body");
        }
        wanted.changes.describe(&mut details);
        let host = Url::parse(&request.url)
            .map_or("", |url| url.host)
            .to_owned();
        let approval = Approval {
            id: 0,
            client: agent(&parts),
            title: format!("Send a {} request to {host}", request.method),
            details,
            warning: wanted.repeat_id.map(|_| {
                "It is sent as you, with the cookies and tokens of the recorded request.".to_owned()
            }),
        };
        let access = self.0.clone();
        self.ask(approval, async move {
            access.allows(&request.url)?;
            access.send(request).await
        })
        .await
    }

    #[tool(
        description = "Wait for the user to decide about an action, and get its result.",
        annotations(title = "Await approval", read_only_hint = true)
    )]
    async fn await_approval(
        &self,
        Parameters(AwaitApproval { approval_id }): Parameters<AwaitApproval>,
    ) -> Reply {
        self.outcome(approval_id).await
    }
}

impl Tools {
    async fn ask(
        &self,
        approval: Approval,
        work: impl Future<Output = Reply> + Send + 'static,
    ) -> Reply {
        let id = self.0.approvals.ask(approval, work)?;
        self.outcome(id).await
    }

    async fn outcome(&self, id: u64) -> Reply {
        match self.0.approvals.outcome(id, WAIT).await {
            Some(outcome) => outcome,
            None => reply(&json!({
                "done": false,
                "approval_id": id,
                "note": "PeekWire asks the user, who has not decided yet. Tell them to look at the PeekWire window, then call await_approval with this id.",
            })),
        }
    }
}

fn decision(paused: &Paused, wanted: &ResumeRequest) -> Result<Decision, String> {
    wanted.changes.check()?;
    let has_changes = !wanted.changes.set_headers.is_empty()
        || !wanted.changes.remove_headers.is_empty()
        || wanted.changes.body.is_some()
        || wanted.url.is_some()
        || wanted.method.is_some()
        || wanted.status.is_some();
    match (wanted.action, &paused.response) {
        (Resume::Stop, _) => Ok(Decision::Stop),
        (Resume::Continue, _) if !has_changes => Ok(Decision::Continue),
        (Resume::Answer, Some(_)) => {
            Err("the server has already answered: use continue with changes".to_owned())
        }
        (Resume::Answer, None) => {
            let mut answer = Response {
                status: wanted.status.ok_or("an answer needs a status")?,
                headers: Vec::new(),
                body: None,
            };
            wanted.changes.apply(&mut answer.headers, &mut answer.body);
            Ok(Decision::Response(answer))
        }
        (Resume::Continue, Some(response)) => {
            if wanted.url.is_some() || wanted.method.is_some() {
                return Err("the request was already sent".to_owned());
            }
            let mut response = response.clone();
            response.status = wanted.status.unwrap_or(response.status);
            wanted
                .changes
                .apply(&mut response.headers, &mut response.body);
            Ok(Decision::Response(response))
        }
        (Resume::Continue, None) => {
            if wanted.status.is_some() {
                return Err("a request has no status: use answer to reply yourself".to_owned());
            }
            let mut request: Request = paused.request.clone();
            if let Some(url) = &wanted.url {
                no_placeholder(&[url])?;
                let (old, new) = (Url::parse(&request.url), Url::parse(url));
                if !old.zip(new).is_some_and(|(old, new)| old.same_origin(&new)) {
                    return Err("the request must stay on the same server".to_owned());
                }
                request.url.clone_from(url);
            }
            if let Some(method) = &wanted.method {
                request.method.clone_from(method);
            }
            wanted
                .changes
                .apply(&mut request.headers, &mut request.body);
            Ok(Decision::Request(request))
        }
    }
}
