//! The fake agent binary. All of it lives in `kevin::fake`.
#![forbid(unsafe_code)]

fn main() {
  let args: Vec<String> = std::env::args().skip(1).collect();
  std::process::exit(kevin::fake::run(&args));
}
