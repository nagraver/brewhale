use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Do not follow symlinks out of a published crate or module source directory.
pub fn regular_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_files(root, &mut files, false)?;
    files.sort();
    Ok(files)
}

pub fn release_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_files(root, &mut files, true)?;
    files.sort();
    Ok(files)
}

fn collect_files(directory: &Path, files: &mut Vec<PathBuf>, reject_special: bool) -> Result<()> {
    for entry in fs::read_dir(directory).with_context(|| format!("Read {}", directory.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_files(&entry.path(), files, reject_special)?;
        } else if kind.is_file() {
            files.push(entry.path());
        } else {
            ensure!(
                !reject_special,
                "Unsupported release entry {}",
                entry.path().display()
            );
        }
    }
    Ok(())
}

/// A declared notice must be a regular file within its reviewed source tree.
pub fn notice_path(source: &Path, declared: &Path) -> Result<(PathBuf, PathBuf)> {
    let source = source.canonicalize()?;
    let path = source.join(declared);
    ensure!(
        fs::symlink_metadata(&path)?.file_type().is_file(),
        "Notice must be a regular file"
    );
    let path = path.canonicalize()?;
    let relative = path
        .strip_prefix(&source)
        .context("Notice is outside its source directory")?
        .to_path_buf();
    Ok((path, relative))
}

pub fn copy_file(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target.parent().context("File has no parent directory")?)?;
    fs::copy(source, target).with_context(|| format!("Copy {}", source.display()))?;
    Ok(())
}

pub fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    for path in regular_files(source)? {
        copy_file(&path, &target.join(path.strip_prefix(source)?))?;
    }
    Ok(())
}

pub fn is_notice(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ["license", "licence", "copying", "notice", "copyright"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

pub fn copy_notices(source: &Path, target: &Path) -> Result<bool> {
    let mut found = false;
    for path in regular_files(source)?
        .into_iter()
        .filter(|path| is_notice(path))
    {
        copy_file(&path, &target.join(path.strip_prefix(source)?))?;
        found = true;
    }
    Ok(found)
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    ensure!(
        sha256(path)? == expected,
        "Checksum mismatch for {}",
        path.display()
    );
    Ok(())
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut content = serde_json::to_vec_pretty(value)?;
    content.push(b'\n');
    fs::write(path, content)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn declared_notices_cannot_escape_source() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("crate");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("TERMS"), "License").unwrap();
        fs::write(directory.path().join("outside"), "Private data").unwrap();
        assert_eq!(
            notice_path(&source, Path::new("TERMS")).unwrap().1,
            Path::new("TERMS")
        );
        assert!(notice_path(&source, &source.join("TERMS")).is_ok());
        assert!(notice_path(&source, Path::new("../outside")).is_err());
        symlink(directory.path(), source.join("linked")).unwrap();
        assert!(notice_path(&source, Path::new("linked/outside")).is_err());
        assert!(release_files(&source).is_err());
    }
}
