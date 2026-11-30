//! Byte totals for traffic through the phone, kept beside the encrypted profile.
//! They count TCP payload seen by Transbox, not what a mobile carrier bills.
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use transbox_core::Traffic;

pub const FILE: &str = "usage.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Amount {
    pub up: u64,
    pub down: u64,
}

impl Amount {
    fn add(&mut self, other: Amount) {
        self.up = self.up.saturating_add(other.up);
        self.down = self.down.saturating_add(other.down);
    }

    fn read(value: &Value) -> Self {
        Self {
            up: value["up"].as_u64().unwrap_or(0),
            down: value["down"].as_u64().unwrap_or(0),
        }
    }

    fn json(self) -> Value {
        json!({ "up": self.up, "down": self.down })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Totals {
    pub session: Amount,
    pub month: Amount,
    pub all_time: Amount,
}

pub struct Usage {
    path: Option<PathBuf>,
    traffic: Arc<Traffic>,
    seen: Amount,
    month_name: String,
    totals: Totals,
}

impl Usage {
    /// Without a path (test modes), only this session is counted.
    pub fn open(path: Option<PathBuf>, traffic: Arc<Traffic>) -> Self {
        let saved: Value = path
            .as_ref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null);
        Self {
            path,
            traffic,
            seen: Amount::default(),
            month_name: saved["month_name"].as_str().unwrap_or("").to_owned(),
            totals: Totals {
                session: Amount::default(),
                month: Amount::read(&saved["month"]),
                all_time: Amount::read(&saved["all_time"]),
            },
        }
    }

    pub fn totals(&mut self) -> Totals {
        self.update(&month_name(SystemTime::now()));
        self.totals
    }

    fn update(&mut self, month: &str) {
        if self.month_name != month {
            self.month_name = month.to_owned();
            self.totals.month = Amount::default();
        }
        let now = Amount {
            up: self.traffic.up.load(Ordering::Relaxed),
            down: self.traffic.down.load(Ordering::Relaxed),
        };
        let new = Amount {
            up: now.up.saturating_sub(self.seen.up),
            down: now.down.saturating_sub(self.seen.down),
        };
        self.seen = now;
        self.totals.session.add(new);
        self.totals.month.add(new);
        self.totals.all_time.add(new);
    }

    pub fn save(&mut self) -> Result<()> {
        self.totals();
        if let Some(path) = &self.path {
            transbox_storage::atomic_write(
                path,
                &serde_json::to_vec(&json!({
                    "month_name": self.month_name,
                    "month": self.totals.month.json(),
                    "all_time": self.totals.all_time.json(),
                }))?,
            )?;
        }
        Ok(())
    }

    pub fn reset(&mut self) -> Result<()> {
        self.totals();
        self.totals = Totals::default();
        self.save()
    }
}

/// UTC calendar date for a Unix time (Howard Hinnant's civil-from-days).
pub fn civil_date(seconds: u64) -> (u64, u64, u64) {
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

fn month_name(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let (year, month, _) = civil_date(seconds);
    format!("{year:04}-{month:02}")
}

pub fn format_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = 0;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_persist_roll_over_monthly_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let traffic = Arc::new(Traffic::default());
        let mut usage = Usage::open(Some(path.clone()), traffic.clone());
        traffic.up.store(10, Ordering::Relaxed);
        traffic.down.store(200, Ordering::Relaxed);
        usage.update("2026-11");
        usage.update("2026-11");
        assert_eq!(usage.totals.month, Amount { up: 10, down: 200 });
        traffic.down.store(250, Ordering::Relaxed);
        usage.update("2026-12");
        assert_eq!(usage.totals.month, Amount { up: 0, down: 50 });
        assert_eq!(usage.totals.all_time, Amount { up: 10, down: 250 });
        usage.save().unwrap();
        let mut reopened = Usage::open(Some(path), Arc::new(Traffic::default()));
        assert_eq!(reopened.totals().all_time, Amount { up: 10, down: 250 });
        assert_eq!(reopened.totals().session, Amount::default());
        reopened.reset().unwrap();
        assert_eq!(reopened.totals().all_time, Amount::default());
    }

    #[test]
    fn dates_and_sizes_are_readable() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(951_782_400), (2000, 2, 29));
        assert_eq!(civil_date(1_795_996_800), (2026, 11, 30));
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_500_000), "1.5 MB");
    }
}
