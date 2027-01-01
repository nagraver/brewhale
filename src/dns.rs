//! System DNS is changed only after a durable ownership journal is written.
use crate::runtime::Diagnostic;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const TUN_DNS: &str = "198.19.255.53";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Journal {
    pub previous: BTreeMap<String, Vec<String>>,
    pub applied: Vec<String>,
}

pub trait System {
    fn active_services(&mut self) -> Result<Vec<String>>;
    fn get(&mut self, name: &str) -> Result<Vec<String>>;
    fn set(&mut self, name: &str, values: &[String]) -> Result<()>;
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

pub trait JournalStore {
    fn load(&mut self) -> Result<Option<Journal>>;
    fn save(&mut self, journal: &Journal) -> Result<()>;
    fn clear(&mut self) -> Result<()>;
}

fn set_verified(system: &mut impl System, name: &str, values: &[String]) -> Result<()> {
    system
        .set(name, values)
        .context(Diagnostic("Could not change macOS DNS settings."))?;
    // networksetup can exit successfully after reporting an authorization or
    // preferences error. Never relinquish the recovery journal on exit status alone.
    let current = system
        .get(name)
        .context(Diagnostic("Could not verify the macOS DNS change."))?;
    if current != values {
        bail!(Diagnostic(
            "macOS did not apply the requested DNS settings."
        ))
    }
    Ok(())
}

pub fn acquire(system: &mut impl System, store: &mut impl JournalStore) -> Result<()> {
    restore(system, store)?;
    let mut journal = Journal {
        applied: vec![TUN_DNS.into()],
        ..Default::default()
    };
    let services = system
        .active_services()
        .context(Diagnostic("Could not list active macOS network services."))?;
    if services.is_empty() {
        bail!(Diagnostic(
            "No active network service is available. Check Wi-Fi or Ethernet."
        ))
    }
    for name in services {
        let previous = match system.get(&name) {
            Ok(values) => values,
            Err(error) => {
                let _ = restore(system, store);
                return Err(
                    error.context(Diagnostic("Could not read the current macOS DNS settings."))
                );
            }
        };
        // An unjournaled old tunnel DNS must not become the restoration target.
        if previous == journal.applied {
            let _ = restore(system, store);
            bail!(Diagnostic(
                "The tunnel DNS address is already in use. Disconnect other VPNs and check macOS DNS settings."
            ))
        }
        journal.previous.insert(name.clone(), previous);
        // Persist before every mutation. A crash between save and set is safe:
        // recovery restores only a service whose current value equals applied.
        if let Err(error) = store.save(&journal) {
            let _ = restore(system, store);
            return Err(error.context(Diagnostic(
                "Could not save the previous DNS settings for recovery.",
            )));
        }
        if let Err(error) = set_verified(system, &name, &journal.applied) {
            let _ = restore(system, store);
            return Err(error);
        }
    }
    let _ = system.flush();
    Ok(())
}
pub fn restore(system: &mut impl System, store: &mut impl JournalStore) -> Result<()> {
    let Some(mut journal) = store.load()? else {
        return Ok(());
    };
    if journal.applied != [TUN_DNS] || journal.previous.len() > 128 {
        bail!("Invalid DNS recovery journal")
    }
    let names: Vec<_> = journal.previous.keys().cloned().collect();
    let mut incomplete = false;
    for name in names {
        let previous = &journal.previous[&name];
        if previous
            .iter()
            .any(|address| address.parse::<IpAddr>().is_err())
        {
            incomplete = true;
            continue;
        }
        match system.get(&name) {
            Ok(current) => {
                if current == journal.applied && set_verified(system, &name, previous).is_err() {
                    incomplete = true;
                    continue;
                }
                // A different current value belongs to another actor and is left alone.
                journal.previous.remove(&name);
                if journal.previous.is_empty() {
                    store.clear()?;
                } else {
                    store.save(&journal)?;
                }
            }
            Err(_) => incomplete = true,
        }
    }
    if journal.previous.is_empty() {
        store.clear()?;
    }
    let _ = system.flush();
    if incomplete {
        bail!("DNS restoration is incomplete; recovery data was retained")
    }
    Ok(())
}

/// Callers supply a verified root-owned runtime directory, never a profile path.
pub struct FileJournal {
    path: PathBuf,
}
impl FileJournal {
    pub fn new(runtime: &Path) -> Self {
        Self {
            path: runtime.join("dns-restore.json"),
        }
    }
}
impl JournalStore for FileJournal {
    fn load(&mut self) -> Result<Option<Journal>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => bail!("Cannot safely open DNS recovery journal"),
        };
        if !file.metadata()?.is_file() {
            bail!("Invalid DNS recovery journal")
        }
        let mut body = Vec::new();
        file.take(65537).read_to_end(&mut body)?;
        if body.len() > 65536 {
            bail!("DNS recovery journal exceeds limit")
        }
        Ok(Some(
            serde_json::from_slice(&body).context("Invalid DNS recovery journal")?,
        ))
    }
    fn save(&mut self, journal: &Journal) -> Result<()> {
        crate::store::atomic_write(&self.path, &serde_json::to_vec(journal)?, 0o600)
    }
    fn clear(&mut self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => fs::File::open(self.path.parent().context("Missing journal directory")?)?
                .sync_all()?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

pub struct MacSystem;
impl MacSystem {
    fn networksetup(arguments: &[&str]) -> Result<String> {
        let mut command = Command::new("/usr/sbin/networksetup");
        command.args(arguments).env("LC_ALL", "C");
        let output = crate::runtime::command_output(&mut command, Duration::from_secs(15), 65536)?;
        if !output.success {
            bail!("macOS DNS operation failed")
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}
impl System for MacSystem {
    fn active_services(&mut self) -> Result<Vec<String>> {
        let output = Self::networksetup(&["-listallnetworkservices"])?;
        let mut names = Vec::new();
        for name in output
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty() && !line.starts_with('*'))
        {
            let info = Self::networksetup(&["-getinfo", name])?;
            let active = info.lines().any(|line| {
                ["IP address:", "IPv6 IP address:"].iter().any(|prefix| {
                    line.strip_prefix(prefix).is_some_and(|address| {
                        address
                            .trim()
                            .parse::<IpAddr>()
                            .is_ok_and(|ip| !ip.is_unspecified())
                    })
                })
            });
            if active {
                names.push(name.into());
            }
        }
        if names.len() > 128 {
            bail!("Too many network services")
        }
        Ok(names)
    }
    fn get(&mut self, name: &str) -> Result<Vec<String>> {
        let output = Self::networksetup(&["-getdnsservers", name])?;
        if output.starts_with("There aren't any DNS Servers") {
            return Ok(Vec::new());
        }
        let values: Vec<String> = output.lines().map(|line| line.trim().to_owned()).collect();
        if values.is_empty() || values.iter().any(|value| value.parse::<IpAddr>().is_err()) {
            bail!("Invalid macOS DNS response")
        }
        Ok(values)
    }
    fn set(&mut self, name: &str, values: &[String]) -> Result<()> {
        let mut arguments = vec!["-setdnsservers", name];
        if values.is_empty() {
            arguments.push("Empty");
        } else {
            arguments.extend(values.iter().map(String::as_str));
        }
        // A successful DNS setter has no output. Some macOS failures are printed
        // to stdout with exit code zero; do not treat them as applied settings.
        if !Self::networksetup(&arguments)?.is_empty() {
            bail!("macOS did not accept the requested DNS change")
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        crate::runtime::command_output(
            Command::new("/usr/bin/dscacheutil").arg("-flushcache"),
            Duration::from_secs(5),
            4096,
        )
        .map(|_| ())
    }
}
