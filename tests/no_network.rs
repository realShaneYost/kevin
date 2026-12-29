//! Kevin makes no network connections (docs/PLAN.md section 11).
//!
//! This file inspects the built binaries. The other tests run every process
//! inside a guard that forbids the network (see `common::guarded`).

mod common;

use std::path::Path;
use std::process::Command;

/// Functions that turn a host name into an address. A binary that cannot
/// call any of them has no way to reach a named endpoint.
const NAME_LOOKUP: &[&str] = &[
  "getaddrinfo",
  "gethostbyname",
  "gethostbyname2",
  "gethostbyaddr",
  "getnameinfo",
  "res_init",
  "res_query",
  "res_search",
];

/// Functions for sending and receiving datagrams. Checked on macOS, where
/// the list of what a Unix socket needs is known not to include them.
const DATAGRAM: &[&str] = &["sendto", "sendmsg", "recvfrom", "recvmsg"];

/// The system functions a binary can call, by name.
fn imported_functions(binary: &Path) -> Vec<String> {
  let mut nm = Command::new("nm");
  if cfg!(target_os = "macos") {
    nm.arg("-u");
  } else {
    nm.args(["-D", "--undefined-only"]);
  }
  let output = nm
    .arg(binary)
    .output()
    .expect("`nm` is needed for this test. It comes with the C toolchain (binutils on Linux, the command line tools on macOS)");
  assert!(
    output.status.success(),
    "nm failed: {}",
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout)
    .lines()
    .filter_map(|line| line.split_whitespace().last())
    .map(|name| {
      name
        .split('@')
        .next()
        .unwrap_or(name)
        .trim_start_matches('_')
        .to_string()
    })
    .collect()
}

#[test]
fn the_binaries_cannot_look_up_a_host_name() {
  for binary in [common::kevin_bin(), common::fake_agent_bin()] {
    let imports = imported_functions(&binary);
    assert!(
      imports.len() > 20,
      "nm listed too little for {}: {imports:?}",
      binary.display()
    );
    let mut forbidden: Vec<&str> = NAME_LOOKUP.to_vec();
    if cfg!(target_os = "macos") {
      forbidden.extend_from_slice(DATAGRAM);
    }
    let found: Vec<&String> = imports
      .iter()
      .filter(|name| forbidden.contains(&name.as_str()))
      .collect();
    assert!(
      found.is_empty(),
      "{} can call network functions it must not have: {found:?}",
      binary.display()
    );
  }
}
