mod args;
mod ask;
mod show;

use std::{
    env,
    error::Error,
    ffi::OsString,
    path::{Path, PathBuf},
    process::{ExitCode, ExitStatus},
    sync::Arc,
    time::{Duration, Instant},
};

use clap::Parser;
use peekwire_core::{Action, Compiled, RuleSet};
use peekwire_engine::{HostList, RuleBook, Rules};
use peekwire_session::{
    Headless, Session,
    settings::AiSettings,
    traffic::{self, Format, Saving},
};
use tokio::time::sleep;

use crate::{
    args::{Cli, Command, Output, Traffic},
    show::{Follower, Place, clean, follow},
};

type Failure = Box<dyn Error>;

/// Where the app keeps its files.
const APP: &str = "io.github.cosm1cus.peekwire";
const LOOK_AGAIN: Duration = Duration::from_millis(150);
/// For PeekWire itself, apart from what the command returns.
const TROUBLE: u8 = 125;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match start(cli).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("peekwire-cli: {error}");
            ExitCode::from(TROUBLE)
        }
    }
}

async fn start(cli: Cli) -> Result<ExitCode, Failure> {
    let dir = match cli.data_dir {
        Some(dir) => std::path::absolute(dir)?,
        None => dirs::data_dir()
            .ok_or("this computer has no folder for data. Choose one with --data-dir")?
            .join(APP),
    };
    match cli.command {
        Command::Run {
            traffic,
            fail_on_error,
            command,
        } => {
            let wanted = headless(&dir, &traffic, 0, &[])?;
            run(dir, wanted, &traffic, fail_on_error, &command).await
        }
        Command::Serve {
            traffic,
            port,
            reverse,
            ai_host,
            ai_port,
        } => {
            // An AI client can only continue what the person here allows.
            let is_person = ask::is_person_here();
            let can_continue = if is_person { &ai_host[..] } else { &[] };
            let mut wanted = headless(&dir, &traffic, port, can_continue)?;
            wanted.reverse = reverse;
            wanted.ai = AiSettings {
                enabled: !ai_host.is_empty(),
                port: ai_port,
                hosts: ai_host,
            };
            serve(dir, wanted, &traffic).await
        }
        Command::Show {
            file,
            failed,
            output,
        } => show(&file, failed, output),
        Command::Convert {
            from,
            to,
            with_secrets,
        } => convert(&from, &to, with_secrets),
        Command::Rules { file } => check_rules(&file.unwrap_or_else(|| RuleBook::file(&dir))),
    }
}

/// What the options ask for. Breakpoints only stay for the hosts in
/// `can_continue`. Fails before anything is started.
fn headless(
    dir: &Path,
    traffic: &Traffic,
    port: u16,
    can_continue: &[String],
) -> Result<Headless, Failure> {
    if let Some(path) = &traffic.save {
        format_of(path)?;
    }
    let mut rules = match &traffic.rules {
        _ if traffic.no_rules => RuleSet::default(),
        Some(file) => load_rules(file)?,
        None => load_rules_of_app(dir)?,
    };
    if leave_out_breakpoints(&mut rules, can_continue) && rules.enabled {
        eprintln!("peekwire-cli: breakpoints are left out, because nobody could continue");
    }
    Ok(Headless {
        port,
        rules,
        bypass: traffic.bypass.clone(),
        reverse: Vec::new(),
        ai: AiSettings::default(),
    })
}

/// Switch off breakpoints that could stop requests to other hosts than these.
/// Returns whether there were any.
fn leave_out_breakpoints(rules: &mut RuleSet, hosts: &[String]) -> bool {
    let list = HostList::default();
    list.set(hosts.iter().cloned());
    let mut found = false;
    for rule in rules.rules.iter_mut().filter(|rule| rule.enabled) {
        if !matches!(rule.action, Action::Breakpoint { .. }) {
            continue;
        }
        let compiled = Compiled::new(rule.clone());
        let host = compiled.as_ref().ok().and_then(Compiled::host);
        if !list.contains(host.unwrap_or("*")) {
            rule.enabled = false;
            found = true;
        }
    }
    found
}

fn load_rules_of_app(dir: &Path) -> Result<RuleSet, Failure> {
    let file = RuleBook::file(dir);
    if file.exists() {
        load_rules(&file)
    } else {
        Ok(RuleSet::default())
    }
}

/// A test must not pass because a rule was left out without a word.
fn load_rules(file: &Path) -> Result<RuleSet, Failure> {
    let name = file.display();
    let text = std::fs::read(file).map_err(|error| format!("cannot read {name}: {error}"))?;
    let set = RuleSet::parse(&text).map_err(|error| format!("cannot use {name}: {error}"))?;
    for rule in set.rules.iter().filter(|rule| rule.enabled) {
        Rules::check(rule).map_err(|error| format!("rule {} in {name}: {error}", rule.id))?;
    }
    Ok(set)
}

fn format_of(path: &Path) -> Result<Format, String> {
    Format::of(path)
        .ok_or_else(|| format!("{}: the name must end in .har or .peekwire", path.display()))
}

async fn open(dir: PathBuf, wanted: Headless) -> Result<Arc<Session>, Failure> {
    let session = Arc::new(Session::headless(dir, wanted)?);
    session.start_proxy().await;
    session.proxy_addr()?;
    Ok(session)
}

/// Save the traffic, if that was asked for.
fn finish(session: &Session, traffic: &Traffic) -> Result<(), Failure> {
    let Some(path) = &traffic.save else {
        return Ok(());
    };
    let saving = Saving {
        format: format_of(path)?,
        ids: None,
        hide_secrets: !traffic.output.with_secrets,
    };
    let count = traffic::write(path, &session.store, &saving)?;
    eprintln!("peekwire-cli: saved {count} requests to {}", path.display());
    Ok(())
}

fn listed(traffic: &Traffic) -> Option<Output> {
    (!traffic.quiet).then_some(traffic.output)
}

async fn run(
    dir: PathBuf,
    wanted: Headless,
    traffic: &Traffic,
    fail_on_error: bool,
    command: &[String],
) -> Result<ExitCode, Failure> {
    let session = open(dir, wanted).await?;
    let asking = session.clone();
    let variables = tokio::task::spawn_blocking(move || {
        let launcher = asking.launcher()?;
        launcher.environment().map_err(|error| error.to_string())
    })
    .await??;
    let mut child = tokio::process::Command::new(program(&command[0]))
        .args(&command[1..])
        .envs(variables)
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", command[0]))?;

    let mut follower = Follower::default();
    let output = listed(traffic);
    let mut end = std::pin::pin!(ending());
    let status = loop {
        tokio::select! {
            status = child.wait() => break status?,
            // Ctrl+C reaches the command, too, which then ends in its own way.
            is_forced = &mut end => {
                if is_forced {
                    child.start_kill()?;
                }
                end.set(ending());
            }
            () = sleep(LOOK_AGAIN) => follow(&session, &mut follower, output, Place::Errors, false),
        }
    };
    // What the last connections still had to say.
    let since = Instant::now();
    while follower.is_waiting(&session.store) && since.elapsed() < Duration::from_secs(2) {
        sleep(Duration::from_millis(20)).await;
    }
    follow(&session, &mut follower, output, Place::Errors, true);
    finish(&session, traffic)?;
    let failures = follower.failures;
    if fail_on_error && status.success() && failures > 0 {
        eprintln!("peekwire-cli: failed requests: {failures}");
        return Ok(ExitCode::FAILURE);
    }
    Ok(code(status))
}

async fn serve(dir: PathBuf, wanted: Headless, traffic: &Traffic) -> Result<ExitCode, Failure> {
    let ports: Vec<u16> = wanted.reverse.iter().map(|reverse| reverse.port).collect();
    let token = dir.join("ai-token");
    let certificate = dir.join("ca.pem");
    let session = open(dir, wanted).await?;
    for (port, error) in ports.iter().zip(session.reverse_errors()) {
        if let Some(error) = error {
            return Err(format!("cannot use the port {port}: {error}").into());
        }
    }
    session.start_ai().await;
    let ai = session.ai_server().transpose()?;
    eprintln!(
        "PeekWire listens on {}. Its certificate is {}",
        session.proxy_addr()?,
        certificate.display()
    );
    if let Some((url, _)) = ai {
        // The token itself could end up in a log.
        eprintln!("AI clients use {url} with the token in {}", token.display());
        ask::answer_questions(session.clone());
    }
    eprintln!("Ctrl+C ends it.");

    let mut follower = Follower::default();
    let output = listed(traffic);
    let mut end = std::pin::pin!(ending());
    loop {
        tokio::select! {
            _ = &mut end => break,
            () = sleep(LOOK_AGAIN) => follow(&session, &mut follower, output, Place::Output, false),
        }
    }
    follow(&session, &mut follower, output, Place::Output, true);
    finish(&session, traffic)?;
    Ok(ExitCode::SUCCESS)
}

/// Wait until somebody wants this process to end. Returns whether the request
/// was only made to this process, and not to those that it started.
async fn ending() -> bool {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => false,
            _ = terminate.recv() => true,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        false
    }
}

fn code(status: ExitStatus) -> ExitCode {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        // As shells do.
        return ExitCode::from(128 + signal as u8);
    }
    match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from),
        None => ExitCode::FAILURE,
    }
}

/// On Windows, many commands such as `npm` are scripts, which only a shell finds.
fn program(name: &str) -> OsString {
    let is_found = |path: &PathBuf| path.is_file();
    if !cfg!(windows) || Path::new(name).components().count() != 1 {
        return name.into();
    }
    let folders = env::var_os("PATH").unwrap_or_default();
    let endings = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    let has_ending = Path::new(name).extension().is_some();
    let mut found = env::split_paths(&folders).flat_map(|folder| {
        let whole = has_ending.then(|| folder.join(name));
        let others = endings
            .split(';')
            .map(|end| folder.join(format!("{name}{end}")));
        whole.into_iter().chain(others.collect::<Vec<_>>())
    });
    found
        .find(is_found)
        .map_or(name.into(), PathBuf::into_os_string)
}

fn show(file: &Path, only_failed: bool, output: Output) -> Result<ExitCode, Failure> {
    let mut lines = Vec::new();
    let is_whole = traffic::read_flows(file, |flow| {
        let row = flow.summary();
        if !only_failed || show::failed(&row) {
            let _ = show::print(&mut lines, &row, output);
        }
    })?;
    // Such as `| head`, which has seen enough.
    let _ = std::io::Write::write_all(&mut std::io::stdout(), &lines);
    if !is_whole {
        eprintln!("peekwire-cli: the end of this file is missing");
    }
    Ok(ExitCode::SUCCESS)
}

fn convert(from: &Path, to: &Path, with_secrets: bool) -> Result<ExitCode, Failure> {
    let format = format_of(to)?;
    let mut flows = Vec::new();
    let is_whole = traffic::read_flows(from, |flow| flows.push(flow))?;
    let count = flows.len();
    let flows = flows.into_iter().map(|mut flow| {
        if !with_secrets {
            peekwire_store::secret::hide(&mut flow);
        }
        flow
    });
    let count = traffic::write_flows(to, format, flows)?.unwrap_or(count);
    eprintln!("peekwire-cli: saved {count} requests to {}", to.display());
    if !is_whole {
        eprintln!("peekwire-cli: the end of {} is missing", from.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn check_rules(file: &Path) -> Result<ExitCode, Failure> {
    let set = load_rules(file)?;
    if !set.enabled {
        println!("All rules are switched off.");
    }
    for rule in &set.rules {
        let state = if rule.enabled { "on " } else { "off" };
        let name = clean(&rule.name);
        println!(
            "{state} {:<12} {}  {name}",
            rule.action.name(),
            clean(&rule.matcher.url)
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use peekwire_core::{Matcher, Rule};

    use super::*;

    #[test]
    fn breakpoints_stay_where_they_can_be_continued() {
        let left = |hosts: &[&str]| {
            let rule = |(url, regex): (&str, bool)| Rule {
                id: 1,
                name: String::new(),
                enabled: true,
                matcher: Matcher {
                    url: url.into(),
                    regex,
                    ..Matcher::default()
                },
                by_ai: false,
                action: Action::Breakpoint {
                    request: true,
                    response: false,
                },
            };
            let patterns = [
                ("https://API.shop.example/x", false),
                ("*.shop.example", false),
                ("api.other.example", false),
                ("shop", true),
            ];
            let mut set = RuleSet {
                rules: patterns.map(rule).into(),
                ..RuleSet::default()
            };
            let hosts: Vec<_> = hosts.iter().map(|host| (*host).to_owned()).collect();
            let found = leave_out_breakpoints(&mut set, &hosts);
            assert_eq!(found, set.rules.iter().any(|rule| !rule.enabled));
            set.rules
                .iter()
                .map(|rule| rule.enabled)
                .collect::<Vec<_>>()
        };
        assert_eq!(left(&[]), [false; 4]);
        assert_eq!(left(&["api.shop.example"]), [true, false, false, false]);
        assert_eq!(left(&["*.shop.example"]), [true, true, false, false]);
        assert_eq!(left(&["*"]), [true; 4]);
    }
}
