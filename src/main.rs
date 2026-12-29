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
        Command::Mcp | Command::Doctor => {
          eprintln!("kevin: {command:?} is not built yet");
          1
        }
        client => kevin::cli::run(client, &loaded),
      }
    }
  }
}
