//! What kevin knows about one agent over time (spec section 14): lines of
//! output, CPU, memory, and the tokens the agent CLI reports.
//!
//! Nothing here reads a clock, the process table or a file. The manager
//! hands in what it saw and when, so the arithmetic can be tested on its own.
//!
//! "Telemetry" means a display on this machine. Kevin stores none of it on
//! disk and sends nothing anywhere.

use std::collections::VecDeque;
use std::time::Duration;

use serde::Serialize;

use crate::manager::usage::Usage;

/// The length of one bucket of history.
pub const BUCKET_SECS: u64 = 10;
/// How many ten-second buckets are kept: one hour.
pub const FINE_BUCKETS: usize = 360;
/// Ten-second buckets in one of the one-minute buckets kept since the start.
const PER_MINUTE: usize = 6;
/// Ten-second buckets in the dashboard's ten minutes.
pub const TEN_MINUTES: usize = 60;

/// What happened in one stretch of time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bucket {
  /// Newlines in the agent's output.
  pub lines: u32,
  /// CPU samples added up, and the highest one. In percent of one core.
  pub cpu_sum: f32,
  pub cpu_max: f32,
  /// The highest memory sample, in bytes.
  pub rss: u64,
  pub samples: u32,
  /// Tokens in and out since the agent started, as known at the end of the
  /// bucket. Zero before the first figures.
  pub tokens: u64,
  /// How many seconds the bucket covers.
  pub secs: u32,
}

impl Bucket {
  fn empty() -> Bucket {
    Bucket {
      secs: BUCKET_SECS as u32,
      ..Bucket::default()
    }
  }

  /// Several buckets in a row as one.
  fn merged(buckets: impl Iterator<Item = Bucket>) -> Bucket {
    let mut all = Bucket::default();
    for b in buckets {
      all.lines += b.lines;
      all.cpu_sum += b.cpu_sum;
      all.cpu_max = all.cpu_max.max(b.cpu_max);
      all.rss = all.rss.max(b.rss);
      all.samples += b.samples;
      all.tokens = all.tokens.max(b.tokens);
      all.secs += b.secs;
    }
    all
  }

  /// The output rate the spec shows: lines per minute.
  pub fn lines_per_minute(&self) -> f64 {
    if self.secs == 0 {
      return 0.0;
    }
    self.lines as f64 * 60.0 / self.secs as f64
  }

  /// The average CPU over the bucket, when it was sampled.
  pub fn cpu(&self) -> Option<f64> {
    (self.samples > 0).then_some(self.cpu_sum as f64 / self.samples as f64)
  }
}

/// The stretch of time a chart covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Window {
  #[default]
  TenMinutes,
  Hour,
  SinceStart,
}

impl Window {
  pub fn next(self) -> Window {
    match self {
      Window::TenMinutes => Window::Hour,
      Window::Hour => Window::SinceStart,
      Window::SinceStart => Window::TenMinutes,
    }
  }
}

/// The values of one window, oldest first, ready to draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Series {
  /// Lines per minute.
  pub rate: Vec<f64>,
  /// Percent of one core.
  pub cpu: Vec<f64>,
  /// Bytes.
  pub rss: Vec<f64>,
  /// Tokens since the agent started.
  pub tokens: Vec<f64>,
  /// The time the values cover.
  pub secs: u64,
}

/// The numbers the views show for one agent.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Stats {
  /// Lines per minute now, and the highest in the last ten minutes.
  pub rate_now: f64,
  pub rate_peak: f64,
  pub lines_total: u64,
  /// The latest sample. None before the first one and after the end.
  pub cpu: Option<f32>,
  pub rss: Option<u64>,
  pub cpu_peak: f32,
  pub cpu_avg: f32,
  pub rss_peak: u64,
  pub rss_start: Option<u64>,
  /// Processes below the agent's own.
  pub children: u32,
  pub samples: u64,
  /// Tokens in and out together. None until the agent CLI has reported some.
  pub tokens: Option<u64>,
  /// What the agent CLI's export file says the agent used.
  pub usage: Option<Usage>,
  /// True when the agent was started with an export file to report into.
  pub usage_on: bool,
}

pub struct History {
  started: Duration,
  /// Set when the agent ended. Nothing is added after that.
  ended: bool,
  /// Ten-second buckets, oldest first. The last one is in progress.
  fine: VecDeque<Bucket>,
  /// The number of the newest ten-second bucket, counted from the start.
  newest: u64,
  /// One-minute buckets since the start, oldest first. Whole minutes only.
  minutes: Vec<Bucket>,
  lines_total: u64,
  cpu: Option<f32>,
  rss: Option<u64>,
  cpu_peak: f32,
  cpu_sum: f64,
  samples: u64,
  rss_peak: u64,
  rss_start: Option<u64>,
  children: u32,
  usage: Option<Usage>,
  usage_on: bool,
}

impl History {
  pub fn new(started: Duration) -> History {
    History {
      started,
      ended: false,
      fine: VecDeque::from([Bucket::empty()]),
      newest: 0,
      minutes: Vec::new(),
      lines_total: 0,
      cpu: None,
      rss: None,
      cpu_peak: 0.0,
      cpu_sum: 0.0,
      samples: 0,
      rss_peak: 0,
      rss_start: None,
      children: 0,
      usage: None,
      usage_on: false,
    }
  }

  /// The agent was started with an export file, so figures are to come.
  /// What the agent has used, once its export file has been read.
  pub fn usage(&self) -> Option<&Usage> {
    self.usage.as_ref()
  }

  pub fn expect_usage(&mut self) {
    self.usage_on = true;
  }

  /// New figures from the agent's export file. The last ones arrive after
  /// the agent has ended, and still count.
  pub fn set_usage(&mut self, now: Duration, usage: Usage) {
    self.advance(now);
    if let Some(bucket) = self.fine.back_mut() {
      bucket.tokens = bucket.tokens.max(usage.tokens());
    }
    self.usage = Some(usage);
  }

  /// Opens the buckets up to `now`. Called on every tick, so a silent agent
  /// gets its empty buckets too.
  pub fn advance(&mut self, now: Duration) {
    if self.ended {
      return;
    }
    let target = now.saturating_sub(self.started).as_secs() / BUCKET_SECS;
    while self.newest < target {
      self.newest += 1;
      if self.newest.is_multiple_of(PER_MINUTE as u64) {
        let from = self.fine.len().saturating_sub(PER_MINUTE);
        self
          .minutes
          .push(Bucket::merged(self.fine.iter().skip(from).copied()));
      }
      // The running total of tokens goes on into the new bucket.
      let tokens = self.fine.back().map_or(0, |b| b.tokens);
      self.fine.push_back(Bucket {
        tokens,
        ..Bucket::empty()
      });
      if self.fine.len() > FINE_BUCKETS {
        self.fine.pop_front();
      }
    }
  }

  fn current(&mut self, now: Duration) -> Option<&mut Bucket> {
    self.advance(now);
    if self.ended {
      return None;
    }
    self.fine.back_mut()
  }

  /// Newlines seen in the agent's output.
  pub fn add_lines(&mut self, now: Duration, lines: u64) {
    if lines == 0 || self.ended {
      return;
    }
    self.lines_total += lines;
    if let Some(bucket) = self.current(now) {
      bucket.lines = bucket
        .lines
        .saturating_add(lines.min(u32::MAX as u64) as u32);
    }
  }

  /// One look at the agent's processes: CPU in percent of one core, memory
  /// in bytes, and how many processes are below the agent's own.
  pub fn add_sample(&mut self, now: Duration, cpu: f32, rss: u64, children: u32) {
    let Some(bucket) = self.current(now) else {
      return;
    };
    bucket.cpu_sum += cpu;
    bucket.cpu_max = bucket.cpu_max.max(cpu);
    bucket.rss = bucket.rss.max(rss);
    bucket.samples += 1;
    self.cpu = Some(cpu);
    self.rss = Some(rss);
    self.children = children;
    self.cpu_peak = self.cpu_peak.max(cpu);
    self.cpu_sum += cpu as f64;
    self.samples += 1;
    self.rss_peak = self.rss_peak.max(rss);
    self.rss_start.get_or_insert(rss);
  }

  /// The agent's process has ended. The history stops here.
  pub fn end(&mut self, now: Duration) {
    self.advance(now);
    self.ended = true;
    self.cpu = None;
    self.rss = None;
    self.children = 0;
  }

  /// The buckets of a window, oldest first.
  pub fn buckets(&self, window: Window) -> Vec<Bucket> {
    let last = |count: usize| -> Vec<Bucket> {
      self
        .fine
        .iter()
        .skip(self.fine.len().saturating_sub(count))
        .copied()
        .collect()
    };
    match window {
      Window::TenMinutes => last(TEN_MINUTES),
      Window::Hour => last(FINE_BUCKETS),
      Window::SinceStart => {
        // The whole minutes, then the minute in progress.
        let mut all = self.minutes.clone();
        let open = (self.newest % PER_MINUTE as u64) as usize + 1;
        all.push(Bucket::merged(last(open).into_iter()));
        all
      }
    }
  }

  /// The values of a window, ready to draw.
  pub fn series(&self, window: Window) -> Series {
    let buckets = self.buckets(window);
    let mut series = Series {
      secs: buckets.iter().map(|b| b.secs as u64).sum(),
      ..Series::default()
    };
    // A bucket that was not sampled shows the value before it, not zero.
    let (mut cpu, mut rss) = (0.0, 0.0);
    for b in &buckets {
      series.rate.push(b.lines_per_minute());
      if let Some(value) = b.cpu() {
        cpu = value;
        rss = b.rss as f64;
      }
      series.cpu.push(cpu);
      series.rss.push(rss);
      series.tokens.push(b.tokens as f64);
    }
    series
  }

  pub fn stats(&self) -> Stats {
    let recent = self.buckets(Window::TenMinutes);
    let rate = |b: &Bucket| b.lines_per_minute();
    // The bucket in progress has only part of its lines yet, so "now" is
    // the higher of it and the one before.
    let rate_now = recent.iter().rev().take(2).map(rate).fold(0.0, f64::max);
    Stats {
      rate_now: if self.ended { 0.0 } else { rate_now },
      rate_peak: recent.iter().map(rate).fold(0.0, f64::max),
      lines_total: self.lines_total,
      cpu: self.cpu,
      rss: self.rss,
      cpu_peak: self.cpu_peak,
      cpu_avg: if self.samples == 0 {
        0.0
      } else {
        (self.cpu_sum / self.samples as f64) as f32
      },
      rss_peak: self.rss_peak,
      rss_start: self.rss_start,
      children: self.children,
      samples: self.samples,
      tokens: self.usage.as_ref().map(Usage::tokens),
      usage: self.usage.clone(),
      usage_on: self.usage_on,
    }
  }
}

/// Lays values out over the columns of a graph that covers `slots` equal
/// stretches of time, with the newest at the right.
///
/// The values are the last of those stretches. An agent younger than the
/// graph leaves the columns on the left without a value (`NAN`), so the
/// graph stays true to time. A column that covers several values shows the
/// highest, so a short burst stays visible.
pub fn columns(values: &[f64], slots: usize, columns: usize) -> Vec<f64> {
  let slots = slots.max(values.len());
  if slots == 0 {
    return vec![f64::NAN; columns];
  }
  let missing = slots - values.len();
  (0..columns)
    .map(|i| {
      let from = i * slots / columns;
      let to = ((i + 1) * slots / columns).clamp(from + 1, slots);
      (from..to)
        .filter(|slot| *slot >= missing)
        .map(|slot| values[slot - missing])
        .fold(f64::NAN, f64::max)
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
  }

  #[test]
  fn lines_land_in_ten_second_buckets_shown_per_minute() {
    let mut h = History::new(secs(100));
    h.add_lines(secs(101), 3);
    h.add_lines(secs(109), 2);
    h.add_lines(secs(110), 7);
    h.add_lines(secs(135), 1);
    let buckets = h.buckets(Window::TenMinutes);
    let lines: Vec<u32> = buckets.iter().map(|b| b.lines).collect();
    assert_eq!(lines, [5, 7, 0, 1]);
    // Five lines in ten seconds is thirty a minute.
    assert_eq!(h.series(Window::TenMinutes).rate, [30.0, 42.0, 0.0, 6.0]);
    assert_eq!(h.series(Window::TenMinutes).secs, 40);
    let stats = h.stats();
    assert_eq!(stats.lines_total, 13);
    assert_eq!(stats.rate_peak, 42.0);
    assert_eq!(stats.rate_now, 6.0);
    // After twenty silent seconds the rate now is zero. The peak stays.
    h.advance(secs(160));
    assert_eq!(h.stats().rate_now, 0.0);
    assert_eq!(h.stats().rate_peak, 42.0);
  }

  #[test]
  fn an_hour_of_ten_second_buckets_is_kept_and_minutes_since_the_start() {
    let mut h = History::new(secs(0));
    // One line every ten seconds for two hours.
    for i in 0..720 {
      h.add_lines(secs(i * 10 + 1), 1);
    }
    assert_eq!(h.buckets(Window::TenMinutes).len(), 60);
    assert_eq!(h.buckets(Window::Hour).len(), 360);
    let all = h.buckets(Window::SinceStart);
    // 119 whole minutes and the one in progress.
    assert_eq!(all.len(), 120);
    assert!(all.iter().all(|b| b.lines == 6 && b.secs == 60), "{all:?}");
    assert_eq!(all.iter().map(|b| b.lines as u64).sum::<u64>(), 720);
    assert!(h.series(Window::SinceStart).rate.iter().all(|r| *r == 6.0));
    assert_eq!(h.series(Window::SinceStart).secs, 7200);
    assert_eq!(h.stats().lines_total, 720);
  }

  #[test]
  fn the_minute_in_progress_counts_only_its_own_buckets() {
    let mut h = History::new(secs(0));
    h.add_lines(secs(5), 4);
    h.add_lines(secs(65), 2);
    h.add_lines(secs(75), 1);
    let all = h.buckets(Window::SinceStart);
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].lines, all[0].secs), (4, 60));
    assert_eq!((all[1].lines, all[1].secs), (3, 20));
  }

  #[test]
  fn samples_give_now_peak_and_average() {
    let mut h = History::new(secs(0));
    assert_eq!(h.stats().cpu, None);
    assert_eq!(h.stats().rss_start, None);
    h.add_sample(secs(2), 10.0, 100, 0);
    h.add_sample(secs(4), 50.0, 300, 2);
    h.add_sample(secs(12), 0.0, 200, 1);
    let s = h.stats();
    assert_eq!(s.cpu, Some(0.0));
    assert_eq!(s.rss, Some(200));
    assert_eq!(s.cpu_peak, 50.0);
    assert_eq!(s.cpu_avg, 20.0);
    assert_eq!(s.rss_peak, 300);
    assert_eq!(s.rss_start, Some(100));
    assert_eq!(s.children, 1);
    assert_eq!(s.samples, 3);
    let series = h.series(Window::TenMinutes);
    // The average of each bucket, and the highest memory in it.
    assert_eq!(series.cpu, [30.0, 0.0]);
    assert_eq!(series.rss, [300.0, 200.0]);
  }

  #[test]
  fn a_bucket_without_a_sample_shows_the_value_before_it() {
    let mut h = History::new(secs(0));
    h.add_sample(secs(1), 40.0, 500, 0);
    h.add_sample(secs(35), 10.0, 700, 0);
    let series = h.series(Window::TenMinutes);
    assert_eq!(series.cpu, [40.0, 40.0, 40.0, 10.0]);
    assert_eq!(series.rss, [500.0, 500.0, 500.0, 700.0]);
  }

  #[test]
  fn nothing_is_added_after_the_end() {
    let mut h = History::new(secs(0));
    h.add_lines(secs(1), 5);
    h.add_sample(secs(2), 80.0, 900, 3);
    h.end(secs(25));
    let before = h.buckets(Window::Hour);
    h.add_lines(secs(300), 9);
    h.add_sample(secs(300), 99.0, 9999, 9);
    h.advance(secs(900));
    assert_eq!(h.buckets(Window::Hour), before);
    let s = h.stats();
    assert_eq!((s.cpu, s.rss, s.children), (None, None, 0));
    assert_eq!((s.cpu_peak, s.rss_peak, s.lines_total), (80.0, 900, 5));
    assert_eq!(s.rate_now, 0.0);
    assert_eq!(s.tokens, None);
  }

  #[test]
  fn tokens_are_a_running_total_that_outlives_the_agent() {
    let used = |prompt: u64, completion: u64| Usage {
      prompt_tokens: prompt,
      completion_tokens: completion,
      ..Usage::default()
    };
    let mut h = History::new(secs(0));
    assert_eq!(h.stats().tokens, None);
    assert!(!h.stats().usage_on);
    h.expect_usage();
    assert!(h.stats().usage_on);
    h.set_usage(secs(12), used(900, 100));
    h.set_usage(secs(31), used(4000, 500));
    h.advance(secs(45));
    // Nothing known in the first ten seconds, then each total until the next.
    assert_eq!(
      h.series(Window::TenMinutes).tokens,
      [0.0, 1000.0, 1000.0, 4500.0, 4500.0]
    );
    assert_eq!(h.stats().tokens, Some(4500));
    // The last figures come in after the end.
    h.end(secs(50));
    h.set_usage(secs(52), used(5000, 600));
    let stats = h.stats();
    assert_eq!(stats.tokens, Some(5600));
    assert_eq!(stats.usage.unwrap().prompt_tokens, 5000);
    assert_eq!(h.series(Window::TenMinutes).tokens.last(), Some(&5600.0));
    assert_eq!(h.series(Window::SinceStart).tokens, [5600.0]);
  }

  /// For comparing columns in a test: `NAN` is written as -1.
  fn shown(values: Vec<f64>) -> Vec<f64> {
    values
      .into_iter()
      .map(|v| if v.is_nan() { -1.0 } else { v })
      .collect()
  }

  #[test]
  fn a_graph_is_true_to_time() {
    // As many columns as stretches of time: one each.
    assert_eq!(shown(columns(&[1.0, 2.0, 3.0], 3, 3)), [1.0, 2.0, 3.0]);
    // A young agent: its values are the newest, at the right.
    assert_eq!(
      shown(columns(&[1.0, 2.0, 3.0], 6, 6)),
      [-1.0, -1.0, -1.0, 1.0, 2.0, 3.0]
    );
    // Fewer columns than values: each column shows the highest of its share.
    assert_eq!(shown(columns(&[1.0, 9.0, 3.0, 4.0], 4, 2)), [9.0, 4.0]);
    assert_eq!(shown(columns(&[1.0, 2.0, 3.0, 4.0, 5.0], 5, 2)), [2.0, 5.0]);
    assert_eq!(shown(columns(&[5.0, 6.0], 8, 4)), [-1.0, -1.0, -1.0, 6.0]);
    // More columns than values: each value is as wide as its share.
    assert_eq!(shown(columns(&[1.0, 2.0], 2, 4)), [1.0, 1.0, 2.0, 2.0]);
    assert_eq!(shown(columns(&[7.0], 2, 4)), [-1.0, -1.0, 7.0, 7.0]);
    // Nothing to show, and no room to show it in.
    assert_eq!(shown(columns(&[], 60, 3)), [-1.0, -1.0, -1.0]);
    assert_eq!(shown(columns(&[], 0, 2)), [-1.0, -1.0]);
    assert_eq!(columns(&[1.0, 2.0], 2, 0), Vec::<f64>::new());
    // More values than the graph is said to cover: all of them are shown.
    assert_eq!(shown(columns(&[1.0, 2.0, 3.0], 2, 3)), [1.0, 2.0, 3.0]);
    // A single burst in an hour stays visible in a narrow graph.
    let many: Vec<f64> = (0..360).map(|i| if i == 200 { 7.0 } else { 0.0 }).collect();
    let fitted = columns(&many, 360, 55);
    assert_eq!(fitted.len(), 55);
    assert_eq!(fitted.iter().filter(|v| **v == 7.0).count(), 1);
    assert_eq!(fitted.iter().filter(|v| **v == 0.0).count(), 54);
  }

  #[test]
  fn the_window_goes_round() {
    let w = Window::default();
    assert_eq!(w, Window::TenMinutes);
    assert_eq!(w.next(), Window::Hour);
    assert_eq!(w.next().next(), Window::SinceStart);
    assert_eq!(w.next().next().next(), Window::TenMinutes);
  }
}
