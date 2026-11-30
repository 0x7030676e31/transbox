//! Choices needed before unlocking, so they are stored unencrypted.
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path};

const FILE: &str = "settings.json";

pub fn last_device(directory: &Path) -> Option<String> {
    let value: Value = serde_json::from_slice(&fs::read(directory.join(FILE)).ok()?).ok()?;
    value["device"].as_str().map(str::to_owned)
}

pub fn remember_device(directory: &Path, serial: &str) -> Result<()> {
    transbox_storage::atomic_write(
        &directory.join(FILE),
        &serde_json::to_vec(&json!({ "device": serial }))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_last_device() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(last_device(dir.path()), None);
        remember_device(dir.path(), "SERIAL").unwrap();
        assert_eq!(last_device(dir.path()).as_deref(), Some("SERIAL"));
    }
}
