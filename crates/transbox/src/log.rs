//! A small diagnostic log; the Windows GUI build has no visible console.
//! Destination addresses and page data are never written to it.
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub const FILE: &str = "transbox.log";
const LIMIT: u64 = 1024 * 1024;

static TARGET: Mutex<Option<File>> = Mutex::new(None);

macro_rules! log {
    ($($argument:tt)*) => { $crate::log::write(format_args!($($argument)*)) };
}

pub fn open(directory: &Path) {
    let path = directory.join(FILE);
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LIMIT) {
        let _ = fs::rename(&path, directory.join("transbox.previous.log"));
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut target) = TARGET.lock() {
        *target = options.open(path).ok();
    }
}

pub fn write(message: std::fmt::Arguments) {
    // eprintln! panics without a usable stderr; logging never should.
    let _ = writeln!(std::io::stderr(), "{message}");
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let (year, month, day) = crate::usage::civil_date(seconds);
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    if let Ok(mut target) = TARGET.lock()
        && let Some(file) = target.as_mut()
    {
        let _ = writeln!(
            file,
            "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}Z {message}"
        );
    }
}
