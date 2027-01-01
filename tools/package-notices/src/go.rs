use crate::{files, process};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

#[derive(Clone, Serialize)]
pub struct Module {
    path: String,
    version: String,
    sum: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Download {
    dir: Option<PathBuf>,
    sum: Option<String>,
    error: Option<String>,
}

pub fn collect(package: &Path) -> Result<(String, Vec<Module>)> {
    let info = process::output(
        Command::new("go")
            .args(["version", "-m"])
            .arg(package.join("../MacOS/xray")),
        Duration::from_secs(30),
    )?;
    let (version, modules) = parse_build_info(&info)?;
    // Source downloads are independent; keep network concurrency bounded.
    thread::scope(|scope| -> Result<()> {
        let mut workers = Vec::new();
        for offset in 0..modules.len().min(6) {
            let modules = &modules;
            workers.push(scope.spawn(move || -> Result<()> {
                for module in modules.iter().skip(offset).step_by(6) {
                    copy_module(package, module)?;
                }
                Ok(())
            }));
        }
        for worker in workers {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("License download worker panicked"))??;
        }
        Ok(())
    })?;
    ensure!(
        version == "go1.27.1",
        "Review the embedded Go toolchain license before packaging: {version}"
    );
    let license = package.join("licenses/go/LICENSE");
    fs::create_dir_all(license.parent().context("Go license has no parent")?)?;
    process::output(
        Command::new("curl")
            .args([
                "--fail",
                "--location",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "10",
                "--max-time",
                "60",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
            ])
            .arg(format!(
                "https://raw.githubusercontent.com/golang/go/{version}/LICENSE"
            ))
            .arg("--output")
            .arg(&license),
        Duration::from_secs(65),
    )?;
    files::verify_sha256(
        &license,
        "911f8f5782931320f5b8d1160a76365b83aea6447ee6c04fa6d5591467db9dad",
    )?;
    Ok((version, modules))
}

fn parse_build_info(info: &str) -> Result<(String, Vec<Module>)> {
    let mut lines = info.lines();
    let (_, version) = lines
        .next()
        .context("Missing Xray build information")?
        .rsplit_once(": ")
        .context("Missing embedded Go version")?;
    let mut modules = Vec::new();
    for line in lines {
        let fields: Vec<_> = line.trim().split('\t').collect();
        match fields.first().copied() {
            Some("=>") => bail!("Review Xray module replacements before packaging"),
            Some("dep") => {
                ensure!(
                    fields.len() == 4 && !fields[1..].contains(&""),
                    "Incomplete Xray dependency record"
                );
                ensure!(
                    fields[3].starts_with("h1:"),
                    "Unverified Xray dependency {}",
                    fields[1]
                );
                modules.push(Module {
                    path: fields[1].into(),
                    version: fields[2].into(),
                    sum: fields[3].into(),
                    source: format!("https://pkg.go.dev/{}@{}", fields[1], fields[2]),
                });
            }
            _ => {}
        }
    }
    ensure!(!modules.is_empty(), "Xray binary has no dependency records");
    Ok((version.into(), modules))
}

fn copy_module(package: &Path, module: &Module) -> Result<()> {
    let work = tempfile::Builder::new()
        .prefix("brewhale-license-module-")
        .tempdir()?;
    let output = process::output(
        Command::new("go")
            .args(["mod", "download", "-json"])
            .arg(format!("{}@{}", module.path, module.version))
            .env("GOTOOLCHAIN", "local")
            .env("GO111MODULE", "on")
            .env("GOWORK", "off")
            .current_dir(work.path()),
        Duration::from_secs(180),
    )?;
    let downloaded: Download = serde_json::from_str(&output)?;
    ensure!(
        downloaded.error.is_none() && downloaded.sum.as_deref() == Some(&module.sum),
        "Could not verify source notices for {}",
        module.path
    );
    let source = downloaded
        .dir
        .context("Go download returned no source directory")?;
    let slug = format!("{}@{}", module.path.replace('/', "_"), module.version);
    ensure!(
        files::copy_notices(
            &source,
            &package.join("licenses/xray-dependencies").join(slug)
        )?,
        "Missing redistribution notices for {}",
        module.path
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_replaced_or_unverified_modules() {
        assert!(parse_build_info("xray: go1.27.1\n\t=>\tlocal/path\n").is_err());
        assert!(parse_build_info("xray: go1.27.1\n\tdep\texample.org/module\tv1.0.0\n").is_err());
        assert!(
            parse_build_info("xray: go1.27.1\n\tdep\texample.org/module\tv1.0.0\tunknown\n")
                .is_err()
        );
    }
}
