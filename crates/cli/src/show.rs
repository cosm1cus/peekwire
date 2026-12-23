//! One line for each request.

use std::{
    collections::{BTreeSet, HashSet},
    io::Write,
};

use peekwire_session::Session;
use peekwire_store::{Flow, FlowKind, Store, Summary, secret};

use crate::args::Output;

/// Rows read at once.
const ROWS: usize = 5_000;

/// Characters that move the cursor or change colors must not reach a terminal
/// from the traffic, nor pretend to be something else.
pub fn clean(text: &str) -> String {
    let hidden = |c: &char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}');
    text.chars()
        .map(|c| match c {
            '\n' | '\t' => ' ',
            c if c.is_control() || hidden(&c) => '\u{fffd}',
            c => c,
        })
        .collect()
}

pub fn failed(row: &Summary) -> bool {
    let is_connection = matches!(row.kind, FlowKind::Tunnel | FlowKind::Unused);
    !is_connection
        && (row.error.is_some()
            || row.problem.is_some()
            || row.status.is_some_and(|status| status >= 400))
}

pub fn print(to: &mut impl Write, row: &Summary, output: Output) -> std::io::Result<()> {
    let mut row = row.clone();
    if !output.with_secrets {
        row.url = secret::hide_url(&row.url);
        // Servers repeat tokens in what they say about them.
        for reason in [&mut row.error, &mut row.problem].into_iter().flatten() {
            *reason = secret::hide_text(reason, "");
        }
    }
    if output.json {
        return writeln!(to, "{}", serde_json::to_string(&row)?);
    }
    let status = match (row.status, &row.error, row.kind) {
        (Some(status), ..) => status.to_string(),
        (None, Some(_), _) => "ERR".to_owned(),
        (None, None, FlowKind::Tunnel) => "TLS".to_owned(),
        _ => "-".to_owned(),
    };
    let time = row
        .duration
        .map_or("...".to_owned(), |ms| format!("{ms:.0} ms"));
    write!(
        to,
        "{status:>4} {:<7} {}  {time}",
        clean(&row.method),
        clean(&row.url)
    )?;
    if let Some(operation) = &row.operation {
        write!(to, "  {}", clean(operation))?;
    }
    if row.by_rules {
        write!(to, "  [rule]")?;
    }
    if let Some(app) = &row.app {
        write!(to, "  ({})", clean(app))?;
    }
    writeln!(to)?;
    match row.error.as_ref().or(row.problem.as_ref()) {
        Some(reason) => writeln!(to, "     {}", clean(reason)),
        None => Ok(()),
    }
}

/// Lists requests once they are finished.
#[derive(Default)]
pub struct Follower {
    revision: u64,
    /// Not finished when they were last seen.
    open: BTreeSet<u64>,
    /// Finished at the last look. The name of the application may come late.
    ready: Vec<u64>,
    listed: HashSet<u64>,
    pub failures: usize,
}

impl Follower {
    /// Whether something is still on its way.
    pub fn is_waiting(&self, store: &Store) -> bool {
        store.ids().iter().any(|id| {
            let is_open = |flow: &Flow| {
                matches!(flow.kind, FlowKind::Http) && flow.summary().duration.is_none()
            };
            store.read(*id, is_open).unwrap_or(false)
        })
    }

    /// What was finished before the last call. `is_end` includes everything.
    pub fn next(&mut self, store: &Store, is_end: bool) -> Vec<Summary> {
        let mut now = std::mem::take(&mut self.ready);
        loop {
            let changes = store.changes(self.revision, ROWS);
            self.revision = changes.revision;
            for row in changes.flows {
                if row.duration.is_none() {
                    self.open.insert(row.id);
                } else if self.listed.insert(row.id) {
                    self.open.remove(&row.id);
                    self.ready.push(row.id);
                }
            }
            if !changes.more {
                break;
            }
        }
        if is_end {
            now.append(&mut self.ready);
            now.extend(std::mem::take(&mut self.open));
        }
        let rows = now.iter().filter_map(|id| store.read(*id, |f| f.summary()));
        let rows: Vec<_> = rows.collect();
        self.failures += rows.iter().filter(|row| failed(row)).count();
        rows
    }
}

/// Where the lines go.
#[derive(Clone, Copy)]
pub enum Place {
    /// The output of the command stays clean.
    Errors,
    Output,
}

/// Print what is new. Nobody has to be listening.
pub fn follow(
    session: &Session,
    follower: &mut Follower,
    output: Option<Output>,
    to: Place,
    is_end: bool,
) {
    let rows = follower.next(&session.store, is_end);
    let Some(output) = output else { return };
    let mut text = Vec::new();
    for row in rows {
        let _ = print(&mut text, &row, output);
    }
    let _ = match to {
        Place::Errors => std::io::stderr().write_all(&text),
        Place::Output => std::io::stdout().write_all(&text),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_do_not_reveal_tokens() {
        let token = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.c2lnbmF0dXJl";
        let row = |error: Option<String>, problem| Summary {
            id: 1,
            kind: FlowKind::Http,
            method: "POST".into(),
            url: "https://a.example/graphql".into(),
            host: "a.example".into(),
            app: None,
            status: Some(200),
            mime: None,
            request_size: 0,
            response_size: 0,
            messages: 0,
            started: 0,
            duration: Some(1.0),
            error,
            operation: None,
            problem,
            source: None,
            by_rules: false,
            paused: false,
        };
        let text = Some(format!("invalid token {token}"));
        for row in [row(text.clone(), None), row(None, text)] {
            for json in [false, true] {
                for with_secrets in [false, true] {
                    let mut out = Vec::new();
                    let output = Output { json, with_secrets };
                    print(&mut out, &row, output).unwrap();
                    let out = String::from_utf8(out).unwrap();
                    assert!(out.contains("invalid token"), "{out}");
                    assert_eq!(out.contains(token), with_secrets, "{out}");
                }
            }
        }
    }

    #[test]
    fn traffic_cannot_control_the_terminal() {
        assert_eq!(clean("a\u{1b}[2Jb\nc\u{202e}d"), "a\u{fffd}[2Jb c\u{fffd}d");
        assert_eq!(clean("/чай?q=1"), "/чай?q=1");
    }
}
