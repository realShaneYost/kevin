//! The `kevin` binary: argument parsing and dispatch.
#![forbid(unsafe_code)]

use std::ffi::OsString;

use kevin::args::{self, Command};
use kevin::config::Loaded;
use kevin::manager::{self, Options, pty};

fn main() {
  // The hidden step that starts an agent on its PTY. It must run before
  // anything else looks at the arguments, and it never returns.
  let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
  if raw.first().is_some_and(|a| a == pty::EXEC_STEP) {
    pty::exec_step(&raw[1..]);
  }
  // The hidden step `kevin doctor` uses as a harmless test process.
  if raw.first().is_some_and(|a| a == kevin::doctor::NAP_STEP) {
    let secs = raw
      .get(1)
      .and_then(|s| s.to_str())
      .and_then(|s| s.parse().ok())
      .unwrap_or(1);
    std::thread::sleep(std::time::Duration::from_secs(secs));
    return;
  }

  let words: Vec<String> = raw
    .iter()
    .map(|a| a.to_string_lossy().into_owned())
    .collect();
  let cli = match args::parse(&words) {
    Ok(cli) => cli,
    Err(e) => {
      eprintln!("kevin: {e}\nTry `kevin --help`.");
      std::process::exit(2);
    }
  };
  std::process::exit(run(cli));
}

fn run(cli: args::Cli) -> i32 {
  match cli.command {
    Command::Help => {
      print!("{}", args::USAGE);
      0
    }
    Command::Version => {
      println!("kevin {}", env!("CARGO_PKG_VERSION"));
      0
    }
    Command::Doctor => kevin::doctor::run(cli.config.as_deref()),
    // The shim must come up even with a broken config, so that the main
    // session gets the reason as a tool result.
    Command::Mcp => kevin::mcp::run(Loaded::load(cli.config.as_deref()).map_err(|e| e.to_string())),
    command => {
      let loaded = match Loaded::load(cli.config.as_deref()) {
        Ok(loaded) => loaded,
        Err(e) => {
          eprintln!("kevin: {e}");
          return 2;
        }
      };
      match command {
        Command::Manager { headless, size } => {
          match manager::run(loaded, Options { headless, size }) {
            Ok(code) => code,
            Err(e) => {
              eprintln!("kevin: {e}");
              1
            }
          }
        }
        client => kevin::cli::run(client, &loaded),
      }
    }
  }
}
