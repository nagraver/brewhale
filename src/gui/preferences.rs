//! Small, atomic UI preference transactions shared by appearance and subscriptions.
use serde_json::{Map, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const MAX_BYTES: u64 = 64 * 1024;

pub(super) fn read(home: &Path) -> Result<Map<String, Value>, String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("ui.json"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(_) => return Err("Appearance settings could not be opened.".into()),
    };
    if !file
        .metadata()
        .map_err(|_| "Appearance settings could not be inspected.".to_string())?
        .is_file()
    {
        return Err("Appearance settings must be a regular JSON file.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Appearance settings could not be read.".to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Appearance settings are too large (limit: 64 KB).".into());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Appearance settings contain invalid JSON.".to_string())?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| "Appearance settings must be a JSON object.".into())
}

pub(super) fn update<R>(
    home: &Path,
    change: impl FnOnce(&mut Map<String, Value>) -> Result<R, String>,
) -> Result<R, String> {
    fs::create_dir_all(home)
        .map_err(|_| "The appearance settings folder could not be created.".to_string())?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let path = home.join("ui.lock");
    // Match profile locking: avoid Darwin's racy create-or-open fallback when
    // two fresh installations create their first preference lock together.
    let lock = match options.create_new(true).open(&path) {
        Ok(lock) => Ok(lock),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            options.create_new(false).open(&path)
        }
        Err(error) => Err(error),
    }
    .map_err(|_| "The appearance settings lock could not be opened.".to_string())?;
    let metadata = lock
        .metadata()
        .map_err(|_| "The appearance settings lock could not be inspected.".to_string())?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err("The appearance settings lock must be a regular file.".into());
    }
    // Two copies of Brewhale can be open during an update. Lock the whole read/merge/
    // replace transaction, and fail immediately instead of blocking the UI thread.
    lock.try_lock().map_err(|_| {
        "Appearance settings are busy or could not be locked. Try again.".to_string()
    })?;
    let mut settings = read(home)?;
    let result = change(&mut settings)?;
    let bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|_| "Appearance settings could not be encoded.".to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Appearance settings are too large to save.".into());
    }
    let mut temporary = tempfile::NamedTempFile::new_in(home)
        .map_err(|_| "Appearance settings could not be created.".to_string())?;
    temporary
        .write_all(&bytes)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|_| "Appearance settings could not be saved.".to_string())?;
    temporary
        .persist(home.join("ui.json"))
        .map_err(|_| "Appearance settings could not be saved.".to_string())?;
    // The atomic rename is already committed; directory syncing is best effort.
    if let Ok(directory) = File::open(home) {
        let _ = directory.sync_all();
    }
    Ok(result)
}
