use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

include!(concat!(env!("OUT_DIR"), "/bundle.rs"));

/// Chromium's sandboxed processes run as Windows app containers, which must be
/// able to read and execute the browser's files. An installer would grant this;
/// without it the network process crashes and pages stay blank. The owner of the
/// files can grant it without administrator rights.
#[cfg(windows)]
fn allow_browser_sandbox(root: &Path) {
    use std::{os::windows::process::CommandExt, process::Command};
    let marker = root.join(".sandbox-access");
    if marker.is_file() {
        return;
    }
    let Some(system) = std::env::var_os("SystemRoot") else {
        log!("Cannot prepare the browser sandbox: SystemRoot is not set");
        return;
    };
    let result = Command::new(PathBuf::from(system).join("System32/icacls.exe"))
        .arg(root.join("browser"))
        // All application packages, and all restricted application packages.
        .args([
            "/grant",
            "*S-1-15-2-1:(OI)(CI)(RX)",
            "*S-1-15-2-2:(OI)(CI)(RX)",
            "/Q",
        ])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .output();
    // File systems without permissions fail here and need no grant, so carry on.
    match result {
        Ok(output) if output.status.success() => {
            if let Err(error) = std::fs::write(marker, b"granted") {
                log!("Could not record browser sandbox access: {error}");
            }
        }
        Ok(output) => log!(
            "Could not grant browser sandbox access: icacls {}",
            output.status
        ),
        Err(error) => log!("Could not grant browser sandbox access: {error}"),
    }
}

#[cfg(not(windows))]
fn allow_browser_sandbox(_root: &Path) {}

pub struct Runtime {
    pub root: PathBuf,
}

impl Runtime {
    pub fn open(external: Option<&Path>) -> Result<Self> {
        if let Some(root) = external {
            return Ok(Self {
                root: root
                    .canonicalize()
                    .context("runtime directory does not exist")?,
            });
        }
        if BUNDLE.is_empty() {
            bail!(
                "This development build has no embedded runtime. Pass --runtime PATH or build with scripts/build.py."
            );
        }
        // The device list and a session may both ask during a first launch.
        static UNPACKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _unpacking = UNPACKING.lock().unwrap_or_else(|e| e.into_inner());
        // ADB's shared server may outlive this session and keep adb.exe open on Windows.
        // A content-addressed cache avoids orphaned temp directories on every launch.
        let base = std::env::var_os("TRANSBOX_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os(if cfg!(windows) {
                    "LOCALAPPDATA"
                } else {
                    "XDG_CACHE_HOME"
                })
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Transbox/runtime")
            });
        std::fs::create_dir_all(&base)?;
        let digest: String = Sha256::digest(BUNDLE)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let root = base.join(&digest[..24]);
        if root.join(".complete").is_file() {
            allow_browser_sandbox(&root);
            return Ok(Self { root });
        }
        log!("Unpacking bundled browser and ADB (first launch only)");
        let directory = tempfile::Builder::new()
            .prefix("unpacking-")
            .tempdir_in(&base)?;
        let mut archive =
            zip::ZipArchive::new(Cursor::new(BUNDLE)).context("invalid embedded runtime")?;
        archive
            .extract(directory.path())
            .context("extracting bundled runtime")?;
        std::fs::write(directory.path().join(".complete"), digest)?;
        if let Err(error) = std::fs::rename(directory.path(), &root) {
            // Another launcher may have finished the same immutable payload concurrently.
            if !root.join(".complete").is_file() {
                return Err(error).context("publishing extracted runtime");
            }
        }
        allow_browser_sandbox(&root);
        Ok(Self { root })
    }

    pub fn adb_path(&self) -> PathBuf {
        self.root
            .join("adb")
            .join(if cfg!(windows) { "adb.exe" } else { "adb" })
    }

    pub fn browser_path(&self) -> PathBuf {
        self.root.join("browser").join(if cfg!(windows) {
            "chrome.exe"
        } else {
            "chrome"
        })
    }
}
