//! One plain error type for the whole program: a message for a person to read.

use std::fmt;

/// An error with a message. It deliberately does not implement
/// `std::error::Error`, so that any standard error converts into it with `?`.
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
  pub fn msg(text: impl fmt::Display) -> Self {
    Error(text.to_string())
  }
}

impl fmt::Display for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl fmt::Debug for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl<E: std::error::Error> From<E> for Error {
  fn from(e: E) -> Self {
    Error(e.to_string())
  }
}

/// Adds "what was being done" in front of an error.
pub trait Context<T> {
  fn context(self, what: impl fmt::Display) -> Result<T>;
}

impl<T, E: fmt::Display> Context<T> for std::result::Result<T, E> {
  fn context(self, what: impl fmt::Display) -> Result<T> {
    self.map_err(|e| Error(format!("{what}: {e}")))
  }
}

/// Returns early with a formatted [`Error`].
#[macro_export]
macro_rules! fail {
  ($($arg:tt)*) => {
    return Err($crate::error::Error::msg(format!($($arg)*)))
  };
}
