// SPDX-License-Identifier: Apache-2.0
//! Logging to the terminal. The most recent lines are also kept in memory so
//! that people who never open a terminal can still send them with a bug
//! report, from the debug information of the About dialog.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

/// Number of log lines kept in memory.
const KEPT_LINES: usize = 300;

static RECENT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Logs to standard error, filtered by the `BLUESYNC_LOG` environment
/// variable (default `bluesync=info`).
pub fn init() {
    let filter = EnvFilter::try_from_env("BLUESYNC_LOG").unwrap_or_else(|_| "bluesync=info".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(RecentLines::default),
        )
        .init();
}

/// The most recent log lines, oldest first.
pub fn recent_lines() -> Vec<String> {
    lock().iter().cloned().collect()
}

fn lock() -> std::sync::MutexGuard<'static, VecDeque<String>> {
    RECENT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Collects one formatted event and stores its lines when dropped.
#[derive(Default)]
struct RecentLines(Vec<u8>);

impl Write for RecentLines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for RecentLines {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.0);
        let mut recent = lock();
        for line in text.lines() {
            if recent.len() == KEPT_LINES {
                recent.pop_front();
            }
            recent.push_back(line.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_latest_lines() {
        for i in 0..KEPT_LINES + 5 {
            let mut writer = RecentLines::default();
            writeln!(writer, "line {i}\nsecond {i}").unwrap();
        }
        let lines = recent_lines();
        assert_eq!(lines.len(), KEPT_LINES);
        assert_eq!(lines.last().unwrap(), &format!("second {}", KEPT_LINES + 4));
    }
}
