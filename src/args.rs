//! The command line, parsed by hand. Nine subcommands and a handful of flags.

use std::path::PathBuf;

pub const USAGE: &str = "\
kevin: a terminal manager for background coding-agent sessions

Usage:
  kevin                    start the manager (TUI) in this terminal
  kevin mcp                run as the stdio MCP shim (started by the agent CLI)
  kevin spawn [--name N] [--claim PATH]... <task...>
  kevin list [--json]
  kevin result <name>
  kevin close <name>
  kevin send <name> <text> write text to an agent's terminal (tests and scripting)
  kevin dump <name>        print an agent's current Screen as plain text (for tuning patterns)
  kevin doctor             check config, socket, agent_cmd on PATH, findings dir writable

Options:
  --config <path>          use this config file
  --headless               run the manager without a terminal UI (tests)
  --size <COLS>x<ROWS>     terminal size agents get in headless mode (default 120x40)
  -h, --help               show this help
  -V, --version            show the version

In `kevin send`, the text may use \\r \\n \\t \\e \\\\ and \\xHH.
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
  Manager {
    headless: bool,
    size: Option<(u16, u16)>,
  },
  Mcp,
  Spawn {
    name: Option<String>,
    claims: Vec<String>,
    task: String,
  },
  List {
    json: bool,
  },
  Result {
    name: String,
  },
  Close {
    name: String,
  },
  Send {
    name: String,
    text: String,
  },
  Dump {
    name: String,
  },
  Doctor,
  Help,
  Version,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
  pub config: Option<PathBuf>,
  pub command: Command,
}

/// Parses the arguments after the program name.
pub fn parse(args: &[String]) -> Result<Cli, String> {
  let mut config = None;
  let mut headless = false;
  let mut size = None;
  let mut rest: Vec<&str> = Vec::new();
  let mut i = 0;
  // Global flags may come before the subcommand. After the subcommand
  // everything belongs to it, so a task can contain any words.
  while i < args.len() {
    let arg = args[i].as_str();
    match arg {
      "--config" => {
        i += 1;
        config = Some(PathBuf::from(args.get(i).ok_or("--config needs a path")?));
      }
      "--headless" => headless = true,
      "--size" => {
        i += 1;
        size = Some(parse_size(
          args.get(i).ok_or("--size needs a value like 120x40")?,
        )?);
      }
      "-h" | "--help" => {
        return Ok(Cli {
          config,
          command: Command::Help,
        });
      }
      "-V" | "--version" => {
        return Ok(Cli {
          config,
          command: Command::Version,
        });
      }
      _ if arg.starts_with("--config=") => config = Some(PathBuf::from(&arg["--config=".len()..])),
      _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
      _ => {
        rest = args[i..].iter().map(String::as_str).collect();
        break;
      }
    }
    i += 1;
  }

  let Some((&sub, sub_args)) = rest.split_first() else {
    return Ok(Cli {
      config,
      command: Command::Manager { headless, size },
    });
  };
  if headless || size.is_some() {
    return Err("--headless and --size only apply when starting the manager".to_string());
  }
  let command = match sub {
    "mcp" => {
      no_args(sub, sub_args)?;
      Command::Mcp
    }
    "doctor" => {
      no_args(sub, sub_args)?;
      Command::Doctor
    }
    "help" => Command::Help,
    "list" => match sub_args {
      [] => Command::List { json: false },
      ["--json"] => Command::List { json: true },
      _ => return Err("usage: kevin list [--json]".to_string()),
    },
    "result" => Command::Result {
      name: one_name(sub, sub_args)?,
    },
    "close" => Command::Close {
      name: one_name(sub, sub_args)?,
    },
    "dump" => Command::Dump {
      name: one_name(sub, sub_args)?,
    },
    "send" => match sub_args {
      [name, text @ ..] if !text.is_empty() => Command::Send {
        name: name.to_string(),
        text: unescape(&text.join(" "))?,
      },
      _ => return Err("usage: kevin send <name> <text>".to_string()),
    },
    "spawn" => parse_spawn(sub_args)?,
    other => return Err(format!("unknown command {other}")),
  };
  Ok(Cli { config, command })
}

fn parse_spawn(args: &[&str]) -> Result<Command, String> {
  let mut name = None;
  let mut claims = Vec::new();
  let mut i = 0;
  while i < args.len() {
    match args[i] {
      "--name" => {
        i += 1;
        name = Some(args.get(i).ok_or("--name needs a value")?.to_string());
      }
      "--claim" => {
        i += 1;
        claims.push(args.get(i).ok_or("--claim needs a path")?.to_string());
      }
      "--" => {
        i += 1;
        break;
      }
      _ => break,
    }
    i += 1;
  }
  let task = args[i.min(args.len())..].join(" ");
  if task.trim().is_empty() {
    return Err("usage: kevin spawn [--name N] [--claim PATH]... <task...>".to_string());
  }
  Ok(Command::Spawn { name, claims, task })
}

fn no_args(sub: &str, args: &[&str]) -> Result<(), String> {
  if args.is_empty() {
    Ok(())
  } else {
    Err(format!("kevin {sub} takes no arguments"))
  }
}

fn one_name(sub: &str, args: &[&str]) -> Result<String, String> {
  match args {
    [name] => Ok(name.to_string()),
    _ => Err(format!("usage: kevin {sub} <name>")),
  }
}

fn parse_size(text: &str) -> Result<(u16, u16), String> {
  let bad = || format!("bad size {text:?}, expected something like 120x40");
  let (cols, rows) = text.split_once(['x', 'X']).ok_or_else(bad)?;
  let cols: u16 = cols.parse().map_err(|_| bad())?;
  let rows: u16 = rows.parse().map_err(|_| bad())?;
  if cols == 0 || rows == 0 {
    return Err(bad());
  }
  Ok((cols, rows))
}

/// Turns `\r`, `\n`, `\t`, `\e`, `\\` and `\xHH` into the bytes they name.
pub fn unescape(text: &str) -> Result<String, String> {
  let mut out = String::with_capacity(text.len());
  let mut chars = text.chars();
  while let Some(c) = chars.next() {
    if c != '\\' {
      out.push(c);
      continue;
    }
    match chars.next() {
      Some('r') => out.push('\r'),
      Some('n') => out.push('\n'),
      Some('t') => out.push('\t'),
      Some('e') => out.push('\x1b'),
      Some('\\') => out.push('\\'),
      Some('x') => {
        let hex: String = chars.by_ref().take(2).collect();
        let byte = u8::from_str_radix(&hex, 16).map_err(|_| format!("bad escape \\x{hex}"))?;
        if byte > 0x7f {
          return Err(format!("\\x{hex} is not a single-byte character"));
        }
        out.push(byte as char);
      }
      Some(other) => {
        out.push('\\');
        out.push(other);
      }
      None => out.push('\\'),
    }
  }
  Ok(out)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn p(line: &str) -> Result<Cli, String> {
    let args: Vec<String> = line.split_whitespace().map(String::from).collect();
    parse(&args)
  }

  #[test]
  fn manager_forms() {
    assert_eq!(
      p("").unwrap().command,
      Command::Manager {
        headless: false,
        size: None
      }
    );
    assert_eq!(
      p("--headless --size 100x30").unwrap().command,
      Command::Manager {
        headless: true,
        size: Some((100, 30))
      }
    );
    let cli = p("--config /tmp/k.toml list --json").unwrap();
    assert_eq!(cli.config, Some(PathBuf::from("/tmp/k.toml")));
    assert_eq!(cli.command, Command::List { json: true });
    assert!(p("--size 0x10").is_err());
    assert!(p("--headless list").is_err());
  }

  #[test]
  fn subcommands() {
    assert_eq!(p("mcp").unwrap().command, Command::Mcp);
    assert_eq!(p("doctor").unwrap().command, Command::Doctor);
    assert_eq!(
      p("result uart").unwrap().command,
      Command::Result {
        name: "uart".into()
      }
    );
    assert_eq!(
      p("close uart").unwrap().command,
      Command::Close {
        name: "uart".into()
      }
    );
    assert_eq!(
      p("dump uart").unwrap().command,
      Command::Dump {
        name: "uart".into()
      }
    );
    assert_eq!(p("--help").unwrap().command, Command::Help);
    assert_eq!(p("-V").unwrap().command, Command::Version);
    assert!(p("result").is_err());
    assert!(p("frobnicate").is_err());
    assert!(p("--frob").is_err());
    assert!(p("mcp extra").is_err());
  }

  #[test]
  fn spawn_takes_flags_then_the_task() {
    assert_eq!(
      p("spawn --name uart --claim a.md --claim b.md Trace the --timeout flag")
        .unwrap()
        .command,
      Command::Spawn {
        name: Some("uart".into()),
        claims: vec!["a.md".into(), "b.md".into()],
        task: "Trace the --timeout flag".into()
      }
    );
    assert_eq!(
      p("spawn -- --name is just a word here").unwrap().command,
      Command::Spawn {
        name: None,
        claims: vec![],
        task: "--name is just a word here".into()
      }
    );
    assert!(p("spawn").is_err());
    assert!(p("spawn --name x").is_err());
  }

  #[test]
  fn send_understands_escapes() {
    assert_eq!(
      p(r"send uart 3\r").unwrap().command,
      Command::Send {
        name: "uart".into(),
        text: "3\r".into()
      }
    );
    assert_eq!(
      unescape(r"a\tb\n\e[A\\\x1d\q").unwrap(),
      "a\tb\n\x1b[A\\\x1d\\q"
    );
    assert!(unescape(r"\xzz").is_err());
    assert!(p("send uart").is_err());
  }
}
