//! Scripts that change messages.
//!
//! A script defines `onRequest(request)`, `onResponse(response, request)` or
//! both. Each call starts afresh, in an interpreter of its own that can reach
//! neither files nor the network.

use std::time::{Duration, Instant};

use peekwire_core::{Header, Request, Response, Side};
use rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime, context::EvalOptions};
use serde::{Deserialize, Serialize};

const PRELUDE: &str = include_str!("prelude.js");
const FILE: &str = "script";
const TIME_LIMIT: Duration = Duration::from_secs(1);
const MEMORY_LIMIT: usize = 256 * 1024 * 1024;
const STACK_LIMIT: usize = 512 * 1024;

/// A script without mistakes in its spelling.
#[derive(Debug, Clone)]
pub struct Script {
    source: String,
    on_request: bool,
    on_response: bool,
}

/// What a call left behind.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Lines written with `console.log`.
    pub log: Vec<String>,
    /// If the script failed, the message is unchanged.
    pub error: Option<String>,
    /// Returned by `onRequest` to answer without the server.
    pub answer: Option<Response>,
}

#[derive(Serialize)]
struct Input {
    request: Message,
    response: Option<Message>,
}

#[derive(Deserialize)]
struct Output {
    message: Option<Message>,
    answer: Option<Message>,
    log: Vec<String>,
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Message {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<f64>,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

impl Script {
    /// Check a script. The error is meant for its author.
    pub fn new(source: &str) -> Result<Self, String> {
        let mut script = Self {
            source: source.to_owned(),
            on_request: false,
            on_response: false,
        };
        (script.on_request, script.on_response) = script.run(|cx| {
            let is_function = |name: &str| {
                cx.eval::<bool, _>(format!("typeof {name} === 'function'"))
                    .catch(cx)
                    .map_err(|e| explain(&e))
            };
            Ok((is_function("onRequest")?, is_function("onResponse")?))
        })?;
        if !script.on_request && !script.on_response {
            return Err("define a function onRequest(request) or onResponse(response)".to_owned());
        }
        Ok(script)
    }

    pub fn handles(&self, side: Side) -> bool {
        match side {
            Side::Request => self.on_request,
            Side::Response => self.on_response,
        }
    }

    /// Blocks for up to a second.
    pub fn on_request(&self, request: &mut Request) -> Outcome {
        let input = Input {
            request: from_request(request),
            response: None,
        };
        self.call("onRequest", &input, |message| {
            *request = Request {
                method: message.method.ok_or("the method is missing")?,
                url: message.url.ok_or("the url is missing")?,
                headers: headers(message.headers, &request.headers)?,
                body: message.body,
            };
            Ok(())
        })
    }

    /// Blocks for up to a second.
    pub fn on_response(&self, request: &Request, response: &mut Response) -> Outcome {
        let input = Input {
            request: from_request(request),
            response: Some(Message {
                method: None,
                url: None,
                status: Some(response.status.into()),
                headers: pairs(&response.headers),
                body: response.body.clone(),
            }),
        };
        self.call("onResponse", &input, |message| {
            *response = to_response(message, &response.headers)?;
            Ok(())
        })
    }

    fn call(
        &self,
        handler: &str,
        input: &Input,
        apply: impl FnOnce(Message) -> Result<(), String>,
    ) -> Outcome {
        let output = self.run(|cx| {
            let failed = |e| explain(&e);
            let run: Function = cx.globals().get("__run").catch(cx).map_err(failed)?;
            cx.globals().remove("__run").catch(cx).map_err(failed)?;
            let handler: Function = cx.eval(handler).catch(cx).map_err(failed)?;
            let input = serde_json::to_string(input).map_err(|e| e.to_string())?;
            let output: String = run.call((handler, input)).catch(cx).map_err(failed)?;
            serde_json::from_str::<Output>(&output)
                .map_err(|e| format!("the script left something that is not a message: {e}"))
        });
        let mut outcome = Outcome::default();
        let result = output.and_then(|output| {
            outcome.log = output.log;
            if let Some(error) = output.error {
                return Err(tidy(&error));
            }
            // Before the message is changed, because a mistake must change nothing.
            let answer = output.answer.map(|answer| to_response(answer, &[]));
            let answer = answer.transpose()?;
            if let Some(message) = output.message {
                apply(message)?;
            }
            outcome.answer = answer;
            Ok(())
        });
        outcome.error = result.err();
        outcome
    }

    /// Start an interpreter, load the script and work with it.
    fn run<T>(&self, work: impl FnOnce(&Ctx<'_>) -> Result<T, String>) -> Result<T, String> {
        let broken = |e: rquickjs::Error| format!("the interpreter cannot start: {e}");
        let runtime = Runtime::new().map_err(broken)?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        runtime.set_max_stack_size(STACK_LIMIT);
        let started = Instant::now();
        runtime.set_interrupt_handler(Some(Box::new(move || started.elapsed() > TIME_LIMIT)));
        let context = Context::full(&runtime).map_err(broken)?;
        let result = context.with(|cx| {
            let run: Function = cx.eval(PRELUDE).map_err(broken)?;
            cx.globals().set("__run", run).map_err(broken)?;
            let mut options = EvalOptions::default();
            options.filename = Some(FILE.to_owned());
            cx.eval_with_options::<(), _>(self.source.as_str(), options)
                .catch(&cx)
                .map_err(|e| explain(&e))?;
            work(&cx)
        });
        if result.is_err() && started.elapsed() > TIME_LIMIT {
            return Err("the script took longer than a second and was stopped".to_owned());
        }
        result
    }
}

fn from_request(request: &Request) -> Message {
    Message {
        method: Some(request.method.clone()),
        url: Some(request.url.clone()),
        status: None,
        headers: pairs(&request.headers),
        body: request.body.clone(),
    }
}

fn to_response(message: Message, before: &[Header]) -> Result<Response, String> {
    let status = message.status.filter(|s| s.fract() == 0.0);
    let status = status.filter(|s| (200.0..600.0).contains(s) || *s == 101.0);
    Ok(Response {
        status: status.ok_or("the status must be a number from 200 to 599")? as u16,
        headers: headers(message.headers, before)?,
        body: message.body,
    })
}

fn pairs(headers: &[Header]) -> Vec<(String, String)> {
    let text = |h: &Header| String::from_utf8_lossy(&h.value).into_owned();
    headers.iter().map(|h| (h.name.clone(), text(h))).collect()
}

fn headers(pairs: Vec<(String, String)>, before: &[Header]) -> Result<Vec<Header>, String> {
    let convert = |(name, value): (String, String)| {
        // A value that is not text must survive if the script left it alone.
        let same = |h: &&Header| h.name == name && String::from_utf8_lossy(&h.value) == value;
        if let Some(header) = before.iter().find(same) {
            return Ok(header.clone());
        }
        peekwire_core::check_header(&name, &value)?;
        Ok(Header::new(name, value))
    };
    pairs.into_iter().map(convert).collect()
}

fn explain(error: &rquickjs::CaughtError<'_>) -> String {
    match error {
        rquickjs::CaughtError::Exception(e) => {
            let name: String = e.get("name").unwrap_or_else(|_| "Error".to_owned());
            let message = e.message().unwrap_or_default();
            tidy(&format!(
                "{name}: {message}\n{}",
                e.stack().unwrap_or_default()
            ))
        }
        other => other.to_string(),
    }
}

/// The message, and the line of the script it is about.
fn tidy(error: &str) -> String {
    let (message, stack) = error.split_once('\n').unwrap_or((error, ""));
    let place = stack.split_once(&format!("{FILE}:")).map(|(_, rest)| rest);
    let line = place.map(|p| p.split(|c: char| !c.is_ascii_digit()).next().unwrap_or(""));
    match line.filter(|line| !line.is_empty()) {
        Some(line) => format!("{message} (line {line})"),
        None => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            method: "POST".into(),
            url: "https://a.b/x".into(),
            headers: vec![
                Header::new("Accept", "*/*"),
                Header {
                    name: "X-Raw".into(),
                    value: vec![0xff, b'a'].into(),
                },
            ],
            body: Some(r#"{"n":1}"#.into()),
        }
    }

    #[test]
    fn requests_are_changed() {
        let script = Script::new(
            r#"function onRequest(request) {
                const body = JSON.parse(request.body);
                body.n++;
                request.body = body;
                request.headers.set("accept", "text/html");
                request.headers.append("X-New", 5);
                request.url += "?y";
                console.log("saw", body);
            }"#,
        )
        .unwrap();
        assert!(script.handles(Side::Request) && !script.handles(Side::Response));
        let mut changed = request();
        let outcome = script.on_request(&mut changed);
        assert_eq!(outcome.error, None);
        assert_eq!(outcome.log, [r#"saw {"n":2}"#]);
        assert_eq!(changed.url, "https://a.b/x?y");
        assert_eq!(changed.body.as_deref(), Some(r#"{"n":2}"#));
        let raw = request().headers.remove(1);
        let expected = [
            Header::new("Accept", "text/html"),
            raw,
            Header::new("X-New", "5"),
        ];
        assert_eq!(changed.headers, expected);
    }

    #[test]
    fn requests_can_be_answered_and_responses_changed() {
        let script = Script::new(
            r#"const onRequest = () => ({ status: 418, headers: { "X-A": "1" }, body: { tea: true } });
            const onResponse = (response, request) => {
                response.status = 201;
                response.body = request.method + response.body;
            };"#,
        )
        .unwrap();
        let answer = script.on_request(&mut request()).answer.unwrap();
        assert_eq!(answer.status, 418);
        assert_eq!(answer.headers, [Header::new("X-A", "1")]);
        assert_eq!(answer.body.as_deref(), Some(r#"{"tea":true}"#));

        let mut response = answer.clone();
        assert!(
            script
                .on_response(&request(), &mut response)
                .error
                .is_none()
        );
        assert_eq!(response.status, 201);
        assert_eq!(response.body.as_deref(), Some(r#"POST{"tea":true}"#));
    }

    #[test]
    fn mistakes_name_their_line_and_change_nothing() {
        let error = Script::new("\nfunction onRequest( {").unwrap_err();
        assert!(
            error.contains("SyntaxError") && error.contains("line 2"),
            "{error}"
        );
        assert!(Script::new("let x = 1").unwrap_err().contains("onRequest"));

        for (source, expected) in [
            (
                "function onRequest(r) {\n r.url = 'x';\n nothing();\n}",
                "line 3",
            ),
            ("async function onRequest(r) { r.url = 'x' }", "async"),
            (
                "function onRequest(r) { r.headers.set('a b', 1) }",
                "header",
            ),
            ("function onRequest(r) { return { status: 9 } }", "status"),
            (
                "function onRequest(r) { r.url = 'https://c.d/'; return { status: 99 } }",
                "status",
            ),
            ("function onRequest(r) { return 5 }", "return an object"),
        ] {
            let mut same = request();
            let error = Script::new(source).unwrap().on_request(&mut same).error;
            assert!(error.as_ref().unwrap().contains(expected), "{error:?}");
            assert_eq!(same, request(), "{source}");
        }
    }

    #[test]
    fn a_character_cut_in_half_does_no_harm() {
        let script = Script::new(
            r#"function onRequest(request) {
                console.log("x".repeat(1999) + "\u{1f600}");
                request.body = "a\u{1f600}".slice(0, 2);
            }"#,
        )
        .unwrap();
        let mut changed = request();
        let outcome = script.on_request(&mut changed);
        assert_eq!(outcome.error, None);
        assert_eq!(outcome.log, ["x".repeat(1999) + "\u{fffd}"]);
        assert_eq!(changed.body.as_deref(), Some("a\u{fffd}"));
    }

    #[test]
    fn time_and_memory_are_limited() {
        let run = |source: &str| {
            let script = Script::new(source).unwrap();
            script.on_request(&mut request()).error.unwrap()
        };
        let error = run("function onRequest() { while (true) {} }");
        assert!(error.contains("longer than a second"), "{error}");
        let error = run(
            "function onRequest() { const a = []; while (true) a.push('x'.repeat(1e7) + a.length); }",
        );
        assert!(!error.is_empty());
        let error = run("function onRequest() { onRequest(); }");
        assert!(
            error.contains("stack") || error.contains("recursion"),
            "{error}"
        );
        for name in ["require", "fetch", "process", "std", "os"] {
            let error = run(&format!("function onRequest() {{ {name}; }}"));
            assert!(error.contains("not defined"), "{error}");
        }
    }
}
