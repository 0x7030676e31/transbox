//! One session: connect the phone first, then run the browser behind it.
use crate::{Args, assets, browser, link, usage};
use anyhow::{Result, bail, ensure};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Connected {
    // The tunnel is dropped before the runtime it was started from.
    pub link: link::Link,
    runtime: assets::Runtime,
}

pub struct Outcome {
    pub result: Result<()>,
    /// No browser process can still be writing the profile.
    pub safe_to_save: bool,
    /// The browser ran, so the profile may hold new data.
    pub started: bool,
}

/// Everything that can fail without touching the stored profile.
pub fn connect(
    args: &Args,
    device: Option<&str>,
    storage: Option<&Path>,
    running: &AtomicBool,
    progress: impl Fn(&str),
) -> Result<Connected> {
    progress("Preparing bundled browser…");
    let runtime = assets::Runtime::open(args.runtime.as_deref())?;
    ensure!(running.load(Ordering::Relaxed), "Session cancelled");
    progress("Connecting to your phone…");
    let executable: PathBuf = args.adb.clone().unwrap_or_else(|| runtime.adb_path());
    let link = link::Link::connect(
        executable,
        device,
        runtime.root.clone(),
        storage.map(|directory| directory.join(usage::FILE)),
    )?;
    ensure!(running.load(Ordering::Relaxed), "Session cancelled");
    Ok(Connected { link, runtime })
}

/// All windows/renderer descendants belong to one browser, proxy, and profile.
pub fn browse(
    args: &Args,
    connected: &Connected,
    profile: &Path,
    running: Arc<AtomicBool>,
    focus: Arc<AtomicBool>,
    progress: impl Fn(&str),
    started: impl Fn(),
) -> Outcome {
    let mut browser = None;
    let result = (|| -> Result<()> {
        ensure!(running.load(Ordering::Relaxed), "Session cancelled");
        let port = connected.link.port;
        println!("TRANSBOX_PROXY socks5h://127.0.0.1:{port}");
        std::io::stdout().flush()?;
        if !args.proxy_only {
            progress("Opening your browser…");
            browser = Some(browser::launch(
                &args
                    .browser
                    .clone()
                    .unwrap_or_else(|| connected.runtime.browser_path()),
                profile,
                port,
                &args.url,
                args.headless,
            )?);
        }
        started();
        let start = Instant::now();
        while running.load(Ordering::Relaxed) {
            if args
                .duration
                .is_some_and(|seconds| start.elapsed() >= Duration::from_secs(seconds))
            {
                break;
            }
            if let Some(browser) = &mut browser {
                if focus.swap(false, Ordering::Relaxed) {
                    browser.focus();
                }
                if browser.is_finished()? {
                    break;
                }
            }
            if !connected.link.alive() {
                bail!("The local proxy stopped. No direct fallback is used.");
            }
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    })();
    let launched = browser.is_some();
    // Retain runtime, phone, and proxy until all browser descendants close.
    if launched {
        progress("Closing browser windows…");
    }
    match browser
        .as_mut()
        .map(|browser| browser.shutdown())
        .transpose()
    {
        Ok(_) => Outcome {
            result,
            safe_to_save: true,
            started: launched,
        },
        Err(error) => Outcome {
            result: Err(error),
            safe_to_save: false,
            started: launched,
        },
    }
}
