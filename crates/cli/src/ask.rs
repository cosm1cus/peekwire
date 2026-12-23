//! Asking the person at the terminal whether an AI client may do something.

use std::{
    io::{BufRead, IsTerminal, Write},
    sync::Arc,
    thread,
    time::Duration,
};

use peekwire_session::Session;

use crate::show::clean;

pub fn is_person_here() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Look for questions until the process ends. Without a terminal, the answer
/// is no.
pub fn answer_questions(session: Arc<Session>) {
    let is_person = is_person_here();
    thread::spawn(move || {
        loop {
            let waiting = session.approvals.waiting();
            if let Some(approval) = waiting.first() {
                let mut text = format!(
                    "\n{} asks for permission: {}\n",
                    clean(&approval.client),
                    clean(&approval.title)
                );
                for line in approval.details.lines() {
                    text += &format!("  | {}\n", clean(line));
                }
                if let Some(warning) = &approval.warning {
                    text += &format!("  ! {}\n", clean(warning));
                }
                let allow = if is_person {
                    text += "Allow it? Type yes: ";
                    say(&text);
                    let mut reply = String::new();
                    let _ = std::io::stdin().lock().read_line(&mut reply);
                    reply.trim().eq_ignore_ascii_case("yes")
                } else {
                    say(&(text + "Refused, because nobody is here to allow it.\n"));
                    false
                };
                if let Err(error) = session.decide(approval.id, allow) {
                    say(&format!("{error}\n"));
                }
            }
            thread::sleep(Duration::from_millis(200));
        }
    });
}

fn say(text: &str) {
    let mut errors = std::io::stderr().lock();
    let _ = errors.write_all(text.as_bytes());
    let _ = errors.flush();
}
