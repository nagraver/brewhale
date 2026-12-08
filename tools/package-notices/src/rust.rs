use crate::files;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    manifest_path: PathBuf,
    license_file: Option<PathBuf>,
    #[serde(flatten)]
    notice: Dependency,
}

#[derive(Deserialize, Serialize)]
pub struct Dependency {
    name: String,
    version: String,
    license: Option<String>,
    authors: Vec<String>,
    repository: Option<String>,
    source: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Supplement {
    license: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    notices: Vec<Notice>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Notice {
    file: PathBuf,
    sha256: String,
    source: String,
}

pub fn collect(package: &Path, metadata_path: &Path, sysroot: &Path) -> Result<Vec<Dependency>> {
    let mut metadata: Metadata = serde_json::from_slice(&fs::read(metadata_path)?)?;
    let resolved: BTreeSet<_> = metadata
        .resolve
        .nodes
        .into_iter()
        .map(|node| node.id)
        .collect();
    let supplements: BTreeMap<String, Supplement> =
        serde_json::from_slice(&fs::read("licenses/rust-supplemental.json")?)?;
    metadata.packages.sort_by(|a, b| {
        (&a.notice.name, &a.notice.version).cmp(&(&b.notice.name, &b.notice.version))
    });
    let mut dependencies = Vec::new();
    for item in metadata.packages {
        if !resolved.contains(&item.id) || item.notice.source.is_none() {
            continue;
        }
        copy_package(&item, package, &supplements)?;
        dependencies.push(item.notice);
    }
    let rust_docs = sysroot.join("share/doc/rust");
    let target = package.join("licenses/rust-standard-library");
    files::copy_tree(&rust_docs.join("licenses"), &target)?;
    files::copy_file(
        &rust_docs.join("COPYRIGHT-library.html"),
        &target.join("COPYRIGHT-library.html"),
    )?;
    Ok(dependencies)
}

fn copy_package(
    item: &Package,
    package: &Path,
    supplements: &BTreeMap<String, Supplement>,
) -> Result<()> {
    let source = item
        .manifest_path
        .parent()
        .context("Crate manifest has no directory")?;
    let name = format!("{}-{}", item.notice.name, item.notice.version);
    let target = package.join("licenses/rust").join(&name);
    let mut found = files::copy_notices(source, &target)?;
    // Cargo allows a license document with an arbitrary filename.
    if let Some(license_file) = &item.license_file {
        let (path, relative) = files::notice_path(source, license_file)?;
        files::copy_file(&path, &target.join(relative))?;
        found = true;
    }
    if found {
        return Ok(());
    }
    let supplement = supplements
        .get(&name)
        .with_context(|| format!("Missing reviewed redistribution notices for {name}"))?;
    ensure!(
        Some(supplement.license.as_str()) == item.notice.license.as_deref(),
        "Supplemental license mismatch for {name}"
    );
    ensure!(
        !supplement.notices.is_empty(),
        "Empty supplemental notices for {name}"
    );
    for (index, notice) in supplement.notices.iter().enumerate() {
        let (path, _) = files::notice_path(Path::new("licenses"), &notice.file)?;
        files::verify_sha256(&path, &notice.sha256)?;
        files::copy_file(&path, &target.join(format!("LICENSE-{}.txt", index + 1)))?;
    }
    files::write_json(&target.join("NOTICE-SOURCES.json"), supplement)?;
    files::copy_file(&item.manifest_path, &target.join("PACKAGE-MANIFEST.toml"))?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.file_name().to_string_lossy().starts_with("README")
        {
            files::copy_file(&entry.path(), &target.join(entry.file_name()))?;
        }
    }
    let mut attribution = BTreeSet::new();
    for path in files::regular_files(source)? {
        if path.extension().is_some_and(|ext| ext == "rs") {
            for line in String::from_utf8_lossy(&fs::read(path)?).lines() {
                let text =
                    line.trim_start_matches(|c: char| c.is_whitespace() || "/*#!".contains(c));
                if text
                    .get(..9)
                    .is_some_and(|word| word.eq_ignore_ascii_case("copyright"))
                    && text[9..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_')
                {
                    attribution.insert(line.trim().to_owned());
                }
            }
        }
    }
    if !attribution.is_empty() {
        fs::write(
            target.join("COPYRIGHT.txt"),
            attribution.into_iter().collect::<Vec<_>>().join("\n") + "\n",
        )?;
    }
    Ok(())
}
