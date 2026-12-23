use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use peekwire_session::settings::ReverseSettings;

/// See and change the HTTP(S) traffic of programs, without a window.
///
/// Uses the certificate, the connections and the rules of the PeekWire app, if
/// there are any, and never changes them.
#[derive(Parser)]
#[command(name = "peekwire-cli", version, max_term_width = 100)]
pub struct Cli {
    /// The folder with the certificate, settings and rules [default: that of the app]
    #[arg(long, global = true, env = "PEEKWIRE_DATA_DIR", hide_env = true)]
    pub data_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run a command whose traffic goes through PeekWire
    ///
    /// Ends with the exit code of the command. What it prints is left alone, and
    /// its requests are listed on stderr.
    Run {
        #[command(flatten)]
        traffic: Traffic,
        /// End with code 1 if a request failed, although the command did not:
        /// status 400 or higher, no response, or an error in GraphQL or gRPC
        #[arg(long)]
        fail_on_error: bool,
        /// Such as `npm test`
        #[arg(trailing_var_arg = true, required = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Keep a proxy open until Ctrl+C
    Serve {
        #[command(flatten)]
        traffic: Traffic,
        /// Where programs on this computer reach the proxy
        #[arg(long, default_value_t = 9090)]
        port: u16,
        /// A port that stands in for a server, such as 8000=https://api.example.com
        #[arg(long, value_name = "PORT=URL", value_parser = reverse)]
        reverse: Vec<ReverseSettings>,
        /// Let AI clients see the traffic of this host over MCP, such as `*.example.com`
        ///
        /// Before they change something, you are asked in this terminal. Without
        /// a terminal, they can only read.
        #[arg(long, value_name = "HOST")]
        ai_host: Vec<String>,
        /// Where AI clients connect
        #[arg(long, default_value_t = 9091, requires = "ai_host")]
        ai_port: u16,
    },
    /// List the requests in a file
    Show {
        file: PathBuf,
        /// Only those that failed
        #[arg(long)]
        failed: bool,
        #[command(flatten)]
        output: Output,
    },
    /// Turn a file with traffic into another format, chosen by the name
    Convert {
        from: PathBuf,
        /// A `.har` or `.peekwire` file
        to: PathBuf,
        /// Keep tokens, cookies and passwords
        #[arg(long)]
        with_secrets: bool,
    },
    /// Check a file with rules, and list them
    Rules {
        /// [default: that of the app]
        file: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct Traffic {
    /// Use the rules in this file, such as one that the app saved
    #[arg(long, value_name = "FILE")]
    pub rules: Option<PathBuf>,
    /// Use no rules, not even those of the app
    #[arg(long, conflicts_with = "rules")]
    pub no_rules: bool,
    /// Save the traffic to a `.har` or `.peekwire` file at the end
    #[arg(long, value_name = "FILE")]
    pub save: Option<PathBuf>,
    /// Do not decrypt this host, such as `*.bank.example`
    #[arg(long, value_name = "HOST")]
    pub bypass: Vec<String>,
    /// Do not list the requests
    #[arg(long, short)]
    pub quiet: bool,
    #[command(flatten)]
    pub output: Output,
}

#[derive(Args, Clone, Copy)]
pub struct Output {
    /// One JSON object per request
    #[arg(long)]
    pub json: bool,
    /// Show and save tokens, cookies and passwords, too
    #[arg(long)]
    pub with_secrets: bool,
}

fn reverse(text: &str) -> Result<ReverseSettings, String> {
    let (port, target) = text.split_once('=').ok_or("write it as PORT=URL")?;
    let port = port.parse().map_err(|_| "this port is not a number")?;
    let settings = ReverseSettings {
        port,
        target: target.to_owned(),
    };
    peekwire_engine::Reverse::from(&settings).check()?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_options_make_sense() {
        Cli::command().debug_assert();
        let cli = Cli::parse_from(["x", "run", "--quiet", "npm", "test", "--", "--quiet"]);
        let Command::Run { command, .. } = cli.command else {
            panic!("another command");
        };
        assert_eq!(command, ["npm", "test", "--", "--quiet"]);
        assert!(reverse("8000=https://api.example.com").is_ok());
        for wrong in ["8000", "x=https://a.b", "8000=", "8000=a b"] {
            assert!(reverse(wrong).is_err(), "{wrong}");
        }
    }
}
