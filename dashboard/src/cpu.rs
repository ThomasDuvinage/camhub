//! The whole machine's CPU load, from `/proc/stat`.
use anyhow::{Context, Result};
use serde::Serialize;
use std::time::Duration;

#[derive(Serialize)]
pub struct Cpu {
    /// Share of all cores together, 0 to 100.
    pub percent: f64,
    pub cores: usize,
}

/// (busy, total) clock ticks since boot, from the "cpu " line.
fn ticks(stat: &str) -> Option<(u64, u64)> {
    let mut fields = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace();
    // user, nice, system, idle, iowait, irq, softirq, steal. The guest fields
    // that follow are already counted in user and nice.
    let v: Vec<u64> = fields.by_ref().take(8).map(|f| f.parse().ok()).collect::<Option<_>>()?;
    let total: u64 = v.iter().sum();
    Some((total - v.get(3)? - v.get(4)?, total))
}

fn percent(before: (u64, u64), after: (u64, u64)) -> f64 {
    match after.1.saturating_sub(before.1) {
        0 => 0.0,
        total => after.0.saturating_sub(before.0) as f64 / total as f64 * 100.0,
    }
}

async fn read() -> Result<(u64, u64)> {
    let stat = tokio::fs::read_to_string("/proc/stat").await.context("read /proc/stat")?;
    ticks(&stat).context("unexpected /proc/stat")
}

/// Load over the last quarter of a second.
pub async fn sample() -> Result<Cpu> {
    let before = read().await?;
    tokio::time::sleep(Duration::from_millis(250)).await;
    Ok(Cpu {
        percent: percent(before, read().await?),
        cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_share_between_two_readings() {
        let before = ticks("cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 1 2 3 4").unwrap();
        let after = ticks("cpu  150 0 150 750 150 0 0 0 0 0").unwrap();
        assert_eq!(before, (200, 1000));
        assert_eq!(percent(before, after), 50.0);
        assert_eq!(percent(after, after), 0.0);
        assert!(ticks("intr 1").is_none());
    }
}
