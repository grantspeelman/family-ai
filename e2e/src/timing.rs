//! Named durations for the end-to-end suite: one log line per metric, and a
//! sanity ceiling that fails a test on a real regression.
//!
//! The lines go straight to the test's stderr, not through the print macros,
//! so they show up for passing tests too: libtest only captures the macros.

use std::fmt;
use std::io::Write;
use std::time::Duration;

/// The generous ceiling for a cold boot and for the family app's startup.
/// Tighten it once real numbers exist; see `e2e/README.md`.
pub const BOOT_CEILING: Duration = Duration::from_secs(5);

/// The prefix of every timing line.
pub const TIMING_PREFIX: &str = "e2e-timing:";

/// One named duration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub name: String,
    pub duration: Duration,
}

impl Timing {
    #[must_use]
    pub fn new(name: impl Into<String>, duration: Duration) -> Self {
        Self {
            name: name.into(),
            duration,
        }
    }

    /// The log line: the prefix, the name and whole milliseconds, such as
    /// `e2e-timing: cold_boot.total 812 ms`.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "{TIMING_PREFIX} {} {} ms",
            self.name,
            self.duration.as_millis()
        )
    }

    /// An error naming the metric, its value and `ceiling`, if the duration
    /// is above `ceiling`.
    ///
    /// # Errors
    ///
    /// The message, if the duration is above `ceiling`.
    pub fn check_ceiling(&self, ceiling: Duration) -> Result<(), String> {
        if self.duration > ceiling {
            return Err(format!(
                "{} took {} ms, above the ceiling of {} ms",
                self.name,
                self.duration.as_millis(),
                ceiling.as_millis()
            ));
        }
        Ok(())
    }
}

impl fmt::Display for Timing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.line())
    }
}

/// Named durations in the order they were recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    timings: Vec<Timing>,
}

impl Timings {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a metric.
    pub fn record(&mut self, name: impl Into<String>, duration: Duration) {
        self.timings.push(Timing::new(name, duration));
    }

    /// Adds every metric in `other`.
    pub fn extend(&mut self, other: impl IntoIterator<Item = Timing>) {
        self.timings.extend(other);
    }

    /// The first metric called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Timing> {
        self.timings.iter().find(|timing| timing.name == name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Timing> {
        self.timings.iter()
    }

    /// One line per metric, in order, each ending in a newline.
    #[must_use]
    pub fn lines(&self) -> String {
        self.timings
            .iter()
            .map(|timing| format!("{}\n", timing.line()))
            .collect()
    }

    /// Writes [`Timings::lines`] to the process's stderr, which libtest does
    /// not capture, so they show up without `--nocapture`.
    pub fn print(&self) {
        let _ = std::io::stderr().lock().write_all(self.lines().as_bytes());
    }

    /// Checks each of `names` against `ceiling`. A missing metric is an
    /// error too, so a check can't pass by accident.
    ///
    /// # Errors
    ///
    /// Every failure, one per line.
    pub fn check_ceiling(&self, names: &[&str], ceiling: Duration) -> Result<(), String> {
        let failures: Vec<String> = names
            .iter()
            .filter_map(|name| match self.get(name) {
                Some(timing) => timing.check_ceiling(ceiling).err(),
                None => Some(format!("{name} was not recorded")),
            })
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n"))
        }
    }
}

impl IntoIterator for Timings {
    type Item = Timing;
    type IntoIter = std::vec::IntoIter<Timing>;

    fn into_iter(self) -> Self::IntoIter {
        self.timings.into_iter()
    }
}

impl FromIterator<Timing> for Timings {
    fn from_iter<I: IntoIterator<Item = Timing>>(iter: I) -> Self {
        Self {
            timings: iter.into_iter().collect(),
        }
    }
}
