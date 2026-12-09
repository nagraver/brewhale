//! Build-only tool. It is never bundled with or invoked by the installed app.
mod files;
mod go;
mod process;
mod rust;

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{collections::BTreeMap, env, fs, path::PathBuf};

#[derive(Serialize)]
struct Component {
    version: String,
    license: &'static str,
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_archive: Option<String>,
}

#[derive(Serialize)]
struct Notices {
    xray: Component,
    go_runtime: Component,
    rust_dependencies: Vec<rust::Dependency>,
    xray_dependencies: Vec<go::Module>,
}

#[derive(Serialize)]
struct Manifest {
    version: String,
    platform: &'static str,
    architecture: &'static str,
    minimum_macos: &'static str,
    xray_version: String,
    signature: &'static str,
    notarized: bool,
    files: BTreeMap<String, String>,
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let package = PathBuf::from(args.next().context("Expected package directory")?);
    let metadata = PathBuf::from(args.next().context("Expected Cargo metadata file")?);
    let version = args
        .next()
        .context("Expected Brewhale version")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid version"))?;
    let core_version = args
        .next()
        .context("Expected Xray version")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid Xray version"))?;
    let sysroot = PathBuf::from(args.next().context("Expected Rust sysroot")?);
    ensure!(args.next().is_none(), "Unexpected arguments");
    let rust_dependencies = rust::collect(&package, &metadata, &sysroot)?;
    let (go_version, xray_dependencies) = go::collect(&package)?;
    let notices = Notices {
        xray: Component {
            version: core_version.clone(),
            license: "MPL-2.0",
            source: format!("https://github.com/XTLS/Xray-core/tree/v{core_version}"),
            source_archive: Some(format!(
                "https://github.com/XTLS/Xray-core/archive/refs/tags/v{core_version}.tar.gz"
            )),
        },
        go_runtime: Component {
            version: go_version.clone(),
            license: "BSD-3-Clause",
            source: format!("https://go.googlesource.com/go/+/refs/tags/{go_version}"),
            source_archive: None,
        },
        rust_dependencies,
        xray_dependencies,
    };
    files::write_json(&package.join("licenses/DEPENDENCIES.json"), &notices)?;
    fs::write(
        package.join("THIRD-PARTY-NOTICES.txt"),
        format!(
            "Brewhale includes the separately distributed Xray-core engine under MPL 2.0.\n\
         Corresponding Xray source: https://github.com/XTLS/Xray-core/tree/v{core_version}\n\
         The license text is in licenses/xray/LICENSE. Individual dependency license\n\
         and attribution notices are retained under licenses/. The dependency index\n\
         contains exact versions and source locations. These notices do not change\n\
         the licenses of the individual components.\n"
        ),
    )?;
    let mut hashes = BTreeMap::new();
    for path in files::release_files(&package)? {
        let relative = path.strip_prefix(&package)?.to_string_lossy().into_owned();
        if relative != "RELEASE.json" {
            hashes.insert(relative, files::sha256(&path)?);
        }
    }
    files::write_json(
        &package.join("RELEASE.json"),
        &Manifest {
            version,
            platform: "macos",
            architecture: "arm64",
            minimum_macos: "13.0",
            xray_version: core_version,
            signature: "ad-hoc",
            notarized: false,
            files: hashes,
        },
    )?;
    println!(
        "Collected notices for {} Rust and {} Xray dependencies.",
        notices.rust_dependencies.len(),
        notices.xray_dependencies.len()
    );
    Ok(())
}
