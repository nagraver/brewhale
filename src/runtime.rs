//! Owns Xray children and applies validated configurations transactionally.
use crate::{
    model::State,
    store::{Store, atomic_write},
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Only static, user-facing diagnostics may cross the privileged worker boundary.
/// The underlying error may contain a URL, a profile path or engine output.
#[derive(Debug)]
pub(crate) struct Diagnostic(pub &'static str);

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

fn connection_step<T>(result: Result<T>, fallback: &'static str) -> Result<T> {
    result.map_err(|error| {
        if error.is::<Diagnostic>() {
            error
        } else {
            error.context(Diagnostic(fallback))
        }
    })
}

trait Engine {
    fn start(&mut self, config: &Value) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn ready(&mut self) -> Result<()>;
    fn running(&mut self) -> bool;
    fn cancelled(&self) -> bool;
}
#[derive(Debug, PartialEq, Eq)]
enum Replacement {
    Applied,
    Restored,
    Failed,
}
fn replace(
    engine: &mut impl Engine,
    candidate: &Value,
    previous: &Value,
    mut verify_dns: impl FnMut() -> Result<()>,
) -> Result<Replacement> {
    // The global TUN lease and original DNS journal stay with this worker.
    // The rollback must pass the same checks as the requested connection.
    for (config, outcome) in [
        (candidate, Replacement::Applied),
        (previous, Replacement::Restored),
    ] {
        engine.stop()?;
        if engine.cancelled() {
            bail!("Connection cancelled")
        }
        if engine.start(config).is_ok()
            && engine.ready().is_ok()
            && !engine.cancelled()
            && verify_dns().is_ok()
            && engine.running()
            && !engine.cancelled()
        {
            return Ok(outcome);
        }
    }
    engine.stop()?;
    Ok(Replacement::Failed)
}

/// Keep DNS pointed at the tunnel throughout a restart. Re-acquiring it would
/// briefly restore the user's resolvers and overwrite concurrent manual edits.
fn verify_tunnel_dns(
    system: &mut impl crate::dns::System,
    store: &mut impl crate::dns::JournalStore,
) -> Result<()> {
    check_tunnel_dns(system, store)?;
    system.flush()
}

fn check_tunnel_dns(
    system: &mut impl crate::dns::System,
    store: &mut impl crate::dns::JournalStore,
) -> Result<()> {
    let journal = store.load()?.context("Missing DNS recovery journal")?;
    let services = system.active_services()?;
    if journal.applied != [crate::dns::TUN_DNS] || services.is_empty() {
        bail!("Cannot verify tunnel DNS")
    }
    for name in services {
        if !journal.previous.contains_key(&name) || system.get(&name)? != journal.applied {
            bail!("System DNS changed during reconnect")
        }
    }
    Ok(())
}

pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
}

/// Internal engine authorization entry point; the controller supplies stdin.
const ENGINE_AUTHORIZATION: &[u8] = b"brewhale-engine-start-v1\n";
pub fn engine_entry(core: &Path, config: &Path, assets: &Path) -> Result<()> {
    let mut token = vec![0_u8; ENGINE_AUTHORIZATION.len()];
    std::io::stdin()
        .read_exact(&mut token)
        .context("Engine startup authorization was cancelled")?;
    if token != ENGINE_AUTHORIZATION {
        bail!("Invalid engine startup authorization")
    }
    if !core.is_absolute() || !config.is_absolute() || !assets.is_absolute() {
        bail!("Engine paths must be absolute")
    }
    // exec preserves the journaled wrapper PID and process group. No core code,
    // including its version command, runs before the parent durably journals it.
    let _error = Command::new(core)
        .args(["run", "-c"])
        .arg(config)
        .env("XRAY_LOCATION_ASSET", assets)
        .stdin(Stdio::null())
        .exec();
    bail!("The authorized network engine could not be executed")
}

fn drain(mut source: impl Read, limit: usize) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    loop {
        match source.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(size) => {
                let keep = size.min(limit.saturating_sub(output.len()));
                output.extend_from_slice(&buffer[..keep]);
            }
        }
    }
    output
}

fn prepare_child_reaping() -> std::io::Result<()> {
    static PREPARED: OnceLock<std::result::Result<(), i32>> = OnceLock::new();
    let result = PREPARED.get_or_init(|| {
        // Ignored SIGCHLD/SA_NOCLDWAIT can be inherited across exec and discard
        // child exit statuses. Normalize only auto-reaping; preserve other
        // handlers and the caller's mask. Our waits do not need signal delivery.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut action) != 0 {
                return Err(std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO));
            }
            let ignored = action.sa_sigaction == libc::SIG_IGN;
            let no_wait = action.sa_flags & libc::SA_NOCLDWAIT != 0;
            if ignored || no_wait {
                if ignored {
                    action.sa_sigaction = libc::SIG_DFL;
                    action.sa_flags &= !libc::SA_SIGINFO;
                }
                action.sa_flags &= !libc::SA_NOCLDWAIT;
                if libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) != 0 {
                    return Err(std::io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EIO));
                }
            }
            Ok(())
        }
    });
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(std::io::Error::from_raw_os_error(*error)),
    }
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => (),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

/// All platform subprocesses are owned, timed out, killed as a group and reaped.
/// Raw stderr is deliberately not returned: Xray errors can contain credentials.
pub fn command_output(
    command: &mut Command,
    timeout: Duration,
    limit: usize,
) -> Result<CommandOutput> {
    prepare_child_reaping().context("Could not prepare child process supervision")?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command
        .spawn()
        .context("Could not start required system tool")?;
    let stdout = child.stdout.take().context("Missing command output")?;
    let stderr = child
        .stderr
        .take()
        .context("Missing command error stream")?;
    let out_reader = thread::spawn(move || drain(stdout, limit.saturating_add(1)));
    let err_reader = thread::spawn(move || drain(stderr, 16384));
    let waiting = wait_for_exit(&mut child, timeout);
    if !matches!(waiting, Ok(Some(_))) {
        signal_group(&child, libc::SIGKILL);
        let _ = child.wait();
    }
    // Also close pipes inherited by descendants after their original parent exits.
    signal_group(&child, libc::SIGKILL);
    let body = out_reader.join().unwrap_or_default();
    let _ = err_reader.join();
    let status = waiting
        .context("Could not wait for required system tool")?
        .context("System operation timed out")?;
    if body.len() > limit {
        bail!("System response exceeded size limit")
    }
    Ok(CommandOutput {
        success: status.success(),
        exit_code: status.code(),
        stdout: body,
    })
}

fn signal_group(child: &Child, signal: i32) {
    if let Ok(pid) = i32::try_from(child.id()) {
        // Every child is started in its own process group; never signal the app's group.
        unsafe {
            libc::kill(-pid, signal);
        }
    }
}

pub(crate) struct OwnedChild {
    child: Child,
    stderr: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    stopped: bool,
}
impl OwnedChild {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self> {
        Self::spawn_with_input(command, Stdio::null())
    }
    fn spawn_with_input(command: &mut Command, input: Stdio) -> Result<Self> {
        prepare_child_reaping().context("Could not prepare child process supervision")?;
        command
            .stdin(input)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().context("Could not start child process")?;
        let mut pipe = child.stderr.take().context("Missing child diagnostics")?;
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let target = Arc::clone(&stderr);
        let reader = thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => {
                        if let Ok(mut recent) = target.lock() {
                            recent.extend_from_slice(&buffer[..size]);
                            let excess = recent.len().saturating_sub(16384);
                            recent.drain(..excess);
                        }
                    }
                }
            }
        });
        Ok(Self {
            child,
            stderr,
            reader: Some(reader),
            stopped: false,
        })
    }
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }
    fn authorize_engine(&mut self) -> Result<()> {
        let mut input = self
            .child
            .stdin
            .take()
            .context("Engine authorization channel is unavailable")?;
        input
            .write_all(ENGINE_AUTHORIZATION)
            .context("Engine authorization could not be delivered")?;
        Ok(())
    }
    pub(crate) fn exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }
    pub(crate) fn stop(&mut self) -> Result<()> {
        self.stop_timeout(Duration::from_secs(8))
    }
    pub(crate) fn stop_timeout(&mut self, timeout: Duration) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            signal_group(&self.child, libc::SIGTERM);
            if !matches!(wait_for_exit(&mut self.child, timeout), Ok(Some(_))) {
                signal_group(&self.child, libc::SIGKILL);
                self.child.wait()?;
            }
        }
        // A subprocess may have left descendants holding stderr open.
        signal_group(&self.child, libc::SIGKILL);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.stopped = true;
        Ok(())
    }
    fn safe_diagnostic(&self) -> &'static str {
        let bytes = self
            .stderr
            .lock()
            .map(|bytes| bytes.clone())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        if text.contains("address already in use") {
            "A required local port is already in use"
        } else if text.contains("permission denied") {
            "The network engine was denied permission"
        } else {
            "The network engine exited; inspect the application configuration"
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn open_child_directory(parent: &File, name: &str) -> Result<File> {
    let name = std::ffi::CString::new(name)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        bail!("Cannot safely open profile assets")
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn copy_assets(profile: &Path, state: &State, target: &Path) -> Result<()> {
    if state.geodata.is_empty() {
        return Ok(());
    }
    let parent =
        crate::store::open_directory(profile).context("Cannot safely read profile assets")?;
    let geodata = open_child_directory(&parent, "geodata")?;
    let owner = parent.metadata()?.uid();
    let directory_metadata = geodata.metadata()?;
    if directory_metadata.uid() != owner || directory_metadata.mode() & 0o022 != 0 {
        bail!("Unsafe geodata directory ownership or permissions")
    }
    fs::create_dir_all(target)?;
    for (kind, asset) in &state.geodata {
        if !matches!(kind.as_str(), "geoip" | "geosite")
            || asset.sha256.len() != 64
            || !asset
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            bail!("Invalid geodata reference")
        }
        let name = std::ffi::CString::new(format!("{}.dat", asset.sha256))?;
        let fd = unsafe {
            libc::openat(
                geodata.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            bail!("Cannot safely read geodata")
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != owner || metadata.nlink() != 1 {
            bail!("Geodata must be a regular file owned exclusively by the profile owner")
        }
        let mut body = Vec::new();
        file.take(64_000_001).read_to_end(&mut body)?;
        if body.len() > 64_000_000 || hex::encode(Sha256::digest(&body)) != asset.sha256 {
            bail!("Geodata checksum mismatch")
        }
        atomic_write(&target.join(format!("{}.dat", asset.sha256)), &body, 0o600)?;
    }
    Ok(())
}

fn test_config(core: &Path, config: &Value, directory: &Path, assets: &Path) -> Result<()> {
    let path = directory.join("validation.json");
    atomic_write(&path, &serde_json::to_vec(config)?, 0o600)?;
    let output = command_output(
        Command::new(core)
            .args(["run", "-test", "-c"])
            .arg(&path)
            .env("XRAY_LOCATION_ASSET", assets),
        Duration::from_secs(20),
        65536,
    )?;
    let _ = fs::remove_file(path);
    if !output.success {
        bail!("Xray rejected the proposed configuration; existing settings were preserved")
    }
    Ok(())
}

pub fn validate_config(
    core: &Path,
    profile: &Path,
    state: &State,
    mode: &str,
    port: u16,
) -> Result<()> {
    crate::config::validate_state(state)?;
    let temporary = tempfile::Builder::new()
        .prefix("brewhale-validation-")
        .tempdir_in("/private/tmp")?;
    let assets = temporary.path().join("geodata");
    copy_assets(profile, state, &assets)?;
    let config = crate::config::generate(state, mode, port)?;
    test_config(core, &config, temporary.path(), &assets)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Stopped,
    Starting,
    Connected,
    Stopping,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub connection_state: ConnectionState,
    pub applied_selected: Option<String>,
    /// Last completed selection attempt, including a rejected switch.
    #[serde(default)]
    pub selection_revision: u64,
    pub server: Option<Value>,
    pub error: Option<String>,
    pub updated: f64,
    pub pid: u32,
    pub core_pid: Option<u32>,
    #[serde(default)]
    pub completed_operation: Option<String>,
    #[serde(default)]
    pub operation_error: Option<String>,
}
impl Status {
    fn finish(
        &mut self,
        result: &Result<()>,
        stop_failed: bool,
        dns_pending: bool,
        cancelled: bool,
    ) {
        self.core_pid = None;
        self.server = None;
        let mut messages = Vec::new();
        if let Err(error) = result
            && !cancelled
        {
            messages.push(
                error
                    .downcast_ref::<Diagnostic>()
                    .map_or("The VPN worker stopped unexpectedly.", |diagnostic| {
                        diagnostic.0
                    }),
            );
        }
        if stop_failed {
            messages.push("VPN shutdown is incomplete. Click Disconnect.");
        }
        if dns_pending {
            messages
                .push("DNS recovery is pending. Use Settings > Recover DNS after disconnecting.");
        }
        self.error = (!messages.is_empty()).then(|| messages.join(" "));
        self.connection_state = if stop_failed || dns_pending {
            ConnectionState::Failed
        } else {
            // A failed attempt can still leave the tunnel verifiably off.
            ConnectionState::Stopped
        };
    }

    pub fn new(connection_state: ConnectionState) -> Self {
        Self {
            connection_state,
            applied_selected: None,
            selection_revision: 0,
            server: None,
            error: None,
            updated: crate::model::now(),
            pid: std::process::id(),
            core_pid: None,
            completed_operation: None,
            operation_error: None,
        }
    }
    fn connected(
        &mut self,
        engine: &Xray,
        state: &State,
        config: &Value,
        request: u64,
    ) -> Result<()> {
        let server = actual_selection(&engine.core, &engine.directory, state, config);
        if engine.cancelled() {
            bail!("Connection cancelled")
        }
        self.connection_state = ConnectionState::Connected;
        self.applied_selected = Some(state.selected.clone());
        self.server = server;
        self.core_pid = engine.child.as_ref().map(OwnedChild::id);
        self.selection_revision = request;
        self.save(&engine.directory)
    }
    pub(crate) fn save(&mut self, runtime: &Path) -> Result<()> {
        self.updated = crate::model::now();
        atomic_write(
            &runtime.join("status.json"),
            &serde_json::to_vec(self)?,
            0o600,
        )
    }
    pub(crate) fn native(&self, installed: bool) -> Value {
        let legacy = match self.connection_state {
            ConnectionState::Connected => "on",
            ConnectionState::Starting | ConnectionState::Stopping => "starting",
            ConnectionState::Stopped => "off",
            ConnectionState::Failed => "unknown",
        };
        json!({
            "state": legacy, "connection_state": self.connection_state, "installed": installed,
            "server": self.server, "applied_selected": self.applied_selected,
            "selection_revision": self.selection_revision, "error": self.error,
            "protocol": crate::PROTOCOL_VERSION,
        })
    }
}
pub(crate) fn read_status(runtime: &Path) -> Result<Status> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(runtime.join("status.json"))?;
    if !file.metadata()?.is_file() {
        bail!("Invalid runtime status")
    }
    let mut body = Vec::new();
    file.take(65537).read_to_end(&mut body)?;
    if body.len() > 65536 {
        bail!("Runtime status exceeded limit")
    }
    serde_json::from_slice(&body).context("Invalid runtime status")
}

struct Xray {
    core: PathBuf,
    directory: PathBuf,
    assets: PathBuf,
    child: Option<OwnedChild>,
    port: u16,
    test_url: String,
    cancel: Arc<AtomicBool>,
    tun: bool,
    wait_for_selection: bool,
    probe_urls: Vec<(Value, String)>,
}
impl Xray {
    fn new(
        core: &Path,
        directory: &Path,
        assets: &Path,
        port: u16,
        test_url: &str,
        cancel: Arc<AtomicBool>,
        tun: bool,
    ) -> Self {
        Self {
            core: core.into(),
            directory: directory.into(),
            assets: assets.into(),
            child: None,
            port,
            test_url: test_url.into(),
            cancel,
            tun,
            wait_for_selection: false,
            probe_urls: Vec::new(),
        }
    }
}
impl Engine for Xray {
    fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.exited(), Ok(false)))
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn start(&mut self, config: &Value) -> Result<()> {
        if self.tun {
            // macOS can keep routes briefly after Xray exits, and may reuse
            // the same utun number. Observe the old route disappear first.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !self.cancelled() {
                let route = tunnel_route();
                if matches!(route, Ok(false)) {
                    break;
                }
                if Instant::now() >= deadline {
                    route.context(Diagnostic(
                        "Cannot check the tunnel route. Check your network connection.",
                    ))?;
                    bail!(Diagnostic(
                        "A previous tunnel route is still active. Disconnect other VPNs and retry."
                    ))
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        if self.cancelled() {
            bail!("Connection cancelled")
        }
        if let Some((_, url)) = self.probe_urls.iter().find(|(known, _)| known == config) {
            self.test_url = url.clone();
        }
        let path = self.directory.join("config.json");
        atomic_write(&path, &serde_json::to_vec(config)?, 0o600)?;
        let _ = fs::remove_file(self.directory.join("api.sock"));
        let mut child = OwnedChild::spawn_with_input(
            Command::new(std::env::current_exe()?)
                .arg("--core")
                .arg(&self.core)
                .args(["_engine", "--config"])
                .arg(&path)
                .arg("--assets")
                .arg(&self.assets),
            Stdio::piped(),
        )?;
        let wrapper_command = process_command(child.id())?;
        if wrapper_command.is_empty() {
            bail!("Engine wrapper exited before authorization")
        }
        let core_command = format!("{} run -c {}", self.core.display(), path.display());
        let journal = json!({"pid":child.id(),"core":self.core,"config":path,"commands":[wrapper_command,core_command]});
        atomic_write(
            &self.directory.join("engine.json"),
            &serde_json::to_vec(&journal)?,
            0o600,
        )?;
        if self.cancelled() {
            bail!("Connection cancelled")
        }
        child.authorize_engine()?;
        self.child = Some(child);
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        if let Some(mut child) = self.child.take() {
            child.stop()?;
        }
        match fs::remove_file(self.directory.join("engine.json")) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
    fn ready(&mut self) -> Result<()> {
        let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{}", self.port))?;
        let client = reqwest::blocking::Client::builder()
            .proxy(proxy)
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.url().scheme() == "https" && attempt.previous().len() < 5 {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let url = url::Url::parse(&self.test_url)?;
        if url.scheme() != "https" {
            bail!("Readiness URL must use HTTPS")
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut waiting = self.wait_for_selection;
        let mut missing_route = false;
        while Instant::now() < deadline && !self.cancel.load(Ordering::Relaxed) {
            let child = self
                .child
                .as_mut()
                .context("Network engine is not running")?;
            if child.exited()? {
                bail!(Diagnostic(child.safe_diagnostic()))
            }
            // A request sent before the first measurement can get stuck on an
            // untested fallback, even after a working server has been found.
            // Wait only for the first result, within the same readiness budget.
            if waiting {
                waiting = balancer_target(&self.core, &self.directory)
                    .ok()
                    .flatten()
                    .is_none();
                if waiting {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            if let Ok(response) = client.get(url.clone()).send()
                && response.status().is_success()
                && !child.exited()?
                && !self.cancelled()
            {
                if !self.tun || matches!(tunnel_route(), Ok(true)) {
                    return Ok(());
                }
                missing_route = true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if waiting {
            bail!(Diagnostic(
                "Auto select found no working server. Update the subscription or select a server manually."
            ))
        }
        if missing_route {
            bail!(Diagnostic(
                "HTTPS succeeded but the VPN route could not be verified. Check for another active VPN."
            ))
        }
        if self.tun {
            bail!(Diagnostic(
                "The tunnel failed its HTTPS check. Check routing rules or try another server."
            ))
        }
        bail!(Diagnostic(
            "The server failed the HTTPS check before tunnel startup. Update the subscription or try another server."
        ))
    }
}

fn tunnel_route() -> Result<bool> {
    let result = command_output(
        Command::new("/sbin/route").args(["-n", "get", crate::dns::TUN_DNS]),
        Duration::from_secs(2),
        8192,
    )?;
    if !result.success {
        bail!("Cannot inspect tunnel route")
    }
    is_tunnel_route(&String::from_utf8_lossy(&result.stdout))
}

fn is_tunnel_route(output: &str) -> Result<bool> {
    let field = |key| {
        output
            .lines()
            .find_map(|line| line.trim().strip_prefix(key).map(str::trim))
    };
    let interface = field("interface:")
        .filter(|s| !s.is_empty())
        .context("Missing route interface")?;
    Ok(field("gateway:") == Some("172.28.0.1")
        && interface
            .strip_prefix("utun")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}
fn process_command(pid: u32) -> Result<String> {
    let result = command_output(
        Command::new("/bin/ps").args(["-p", &pid.to_string(), "-o", "command="]),
        Duration::from_secs(2),
        8192,
    )?;
    if !result.success {
        return Ok(String::new());
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_owned())
}

/// Recovery reads only the verified root runtime. A PID alone never authorizes a signal.
fn recover_engine(runtime: &Path) -> Result<()> {
    let path = runtime.join("engine.json");
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
    {
        Ok(file) => {
            let mut body = Vec::new();
            file.take(16385).read_to_end(&mut body)?;
            if body.len() > 16384 {
                bail!("Invalid engine recovery journal")
            }
            let journal: Value =
                serde_json::from_slice(&body).context("Invalid engine recovery journal")?;
            let pid = journal["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .filter(|pid| *pid > 1)
                .context("Invalid engine PID")?;
            let expected = journal_commands(&journal)?;
            let config = runtime.join("config.json");
            if journal["config"].as_str() != config.to_str() {
                bail!("Invalid engine recovery path")
            }
            if expected.contains(&process_command(pid)?.as_str()) {
                unsafe {
                    libc::kill(pid as i32, libc::SIGTERM);
                }
                let deadline = Instant::now() + Duration::from_secs(3);
                while Instant::now() < deadline
                    && expected.contains(&process_command(pid)?.as_str())
                {
                    thread::sleep(Duration::from_millis(50));
                }
                if expected.contains(&process_command(pid)?.as_str()) {
                    unsafe {
                        libc::kill(pid as i32, libc::SIGKILL);
                    }
                }
            }
            fs::remove_file(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => bail!("Cannot safely open engine recovery journal"),
    }
    Ok(())
}
fn journal_commands(journal: &Value) -> Result<Vec<&str>> {
    let commands = if let Some(commands) = journal.get("commands") {
        let values = commands.as_array().context("Invalid engine identities")?;
        if values.is_empty() || values.len() > 2 {
            bail!("Invalid engine identities")
        }
        values
            .iter()
            .map(|value| value.as_str().context("Invalid engine identity"))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![
            journal["command"]
                .as_str()
                .context("Missing engine identity")?,
        ]
    };
    if commands
        .iter()
        .any(|value| value.is_empty() || value.len() > 8192)
    {
        bail!("Invalid engine identity")
    }
    Ok(commands)
}
pub(crate) fn recover(runtime: &Path, _lease: &crate::service::TunLease) -> Result<()> {
    recover_engine(runtime)?;
    // A worker killed during preflight can leave a separate, non-TUN probe child.
    // Probe directories are under the same verified root-only runtime directory.
    for entry in fs::read_dir(runtime)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("probe-") {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path())?;
        if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            bail!("Unsafe probe recovery directory")
        }
        recover_engine(&entry.path())?;
        fs::remove_dir_all(entry.path())?;
    }
    crate::dns::restore(
        &mut crate::dns::MacSystem,
        &mut crate::dns::FileJournal::new(runtime),
    )
}
pub(crate) fn recovery_needed(runtime: &Path) -> Result<bool> {
    if runtime.join("engine.json").try_exists()? || runtime.join("dns-restore.json").try_exists()? {
        return Ok(true);
    }
    for entry in fs::read_dir(runtime)? {
        if entry?.file_name().to_string_lossy().starts_with("probe-") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn resolve_nodes(state: &State, mut resolve: impl FnMut(&str) -> Result<String>) -> Result<State> {
    let mut resolved = state.clone();
    let selected = &state.selected;
    let mut usable = false;
    for subscription in resolved.subscriptions.values_mut() {
        subscription.nodes.retain_mut(|node| {
            let Some(host) = node.outbound["server"].as_str().map(str::to_owned) else {
                return false;
            };
            let result = if host.parse::<IpAddr>().is_ok() {
                Ok(host.clone())
            } else {
                resolve(&host)
            };
            match result {
                Ok(address) => {
                    // Keep the original HTTP authority when a domain endpoint is
                    // pinned to an IP for loop-free TUN routing. Identity/profile
                    // data are untouched; this only changes the runtime clone.
                    if host.parse::<IpAddr>().is_err() {
                        match node.outbound["transport"]["type"].as_str() {
                            Some("ws")
                                if node.outbound["transport"]["headers"].get("Host").is_none() =>
                            {
                                node.outbound["transport"]["headers"]["Host"] =
                                    Value::String(host.clone());
                            }
                            Some("httpupgrade")
                                if node.outbound["transport"]["host"]
                                    .as_str()
                                    .is_none_or(str::is_empty) =>
                            {
                                node.outbound["transport"]["host"] = Value::String(host.clone());
                            }
                            _ => (),
                        }
                    }
                    node.outbound["server"] = Value::String(address);
                    usable |= selected == "auto" || node.id == *selected;
                    true
                }
                Err(_) => false,
            }
        });
    }
    if !usable {
        bail!(Diagnostic(
            "Could not resolve a VPN server address. Check your connection and update the subscription."
        ))
    }
    Ok(resolved)
}
fn resolve_candidate(state: &State) -> Result<State> {
    resolve_candidate_with(
        state,
        8,
        Duration::from_secs(15),
        Instant::now,
        |host, timeout| {
            let result = command_output(
                Command::new("/usr/bin/dscacheutil").args(["-q", "host", "-a", "name", host]),
                timeout,
                16384,
            )?;
            let text = String::from_utf8_lossy(&result.stdout);
            text.lines()
                .filter_map(|line| line.split_once(':'))
                .filter(|(key, _)| matches!(*key, "ip_address" | "ipv6_address"))
                .filter_map(|(_, value)| value.trim().parse::<IpAddr>().ok())
                .min_by_key(|ip| usize::from(ip.is_ipv6()))
                .map(|address| address.to_string())
                .context("Server lookup failed")
        },
    )
}

fn resolve_candidate_with(
    state: &State,
    workers: usize,
    budget: Duration,
    now: impl Fn() -> Instant + Sync,
    resolve: impl Fn(&str, Duration) -> Result<String> + Sync,
) -> Result<State> {
    let started = now();
    let mut candidate = state.clone();
    let eligible = state.candidate_filter();
    for subscription in candidate.subscriptions.values_mut() {
        subscription.nodes.retain(&eligible);
    }
    let mut hosts = Vec::new();
    let mut indices = std::collections::HashMap::new();
    for subscription in candidate.subscriptions.values() {
        for node in &subscription.nodes {
            if let Some(host) = node.outbound["server"].as_str()
                && host.parse::<IpAddr>().is_err()
                && !indices.contains_key(host)
            {
                indices.insert(host.to_owned(), hosts.len());
                hosts.push(host.to_owned());
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers = Mutex::new(vec![None; hosts.len()]);
    thread::scope(|scope| {
        for _ in 0..workers.clamp(1, 8).min(hosts.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(host) = hosts.get(index) else { break };
                    let remaining = budget.saturating_sub(now().saturating_duration_since(started));
                    if remaining.is_zero() {
                        break;
                    }
                    let answer = resolve(host, remaining.min(Duration::from_secs(3))).ok();
                    if now().saturating_duration_since(started) <= budget {
                        answers.lock().expect("DNS results lock poisoned")[index] = answer;
                    }
                }
            });
        }
    });
    let answers = answers.into_inner().expect("DNS results lock poisoned");
    // Both successes and failures are shared by every node using the hostname.
    // Rebuild in profile order so concurrent completion cannot change fallback
    // ordering or node identities. Existing transport-authority pinning stays in
    // resolve_nodes, including for duplicate hosts with different transports.
    resolve_nodes(&candidate, |host| {
        indices
            .get(host)
            .and_then(|index| answers[*index].clone())
            .context("Server lookup failed")
    })
}

fn candidate(core: &Path, profile: &Path, runtime: &Path, state: &State) -> Result<(State, Value)> {
    crate::config::validate_state(state)?;
    let resolved = resolve_candidate(state)?;
    let assets = runtime.join("geodata");
    copy_assets(profile, state, &assets).context(Diagnostic(
        "Could not load routing data. Check your routing presets.",
    ))?;
    let mut config = crate::config::generate(&resolved, "tun", 2180)?;
    config["api"] = json!({"tag":"brewhale-api","listen":runtime.join("api.sock"),"services":["RoutingService"]});
    test_config(core, &config, runtime, &assets).context(Diagnostic("Xray could not validate the VPN configuration. Check routing rules and update the subscription."))?;
    Ok((resolved, config))
}

fn preflight(
    core: &Path,
    runtime: &Path,
    state: &State,
    cancel: Arc<AtomicBool>,
) -> Result<Option<String>> {
    let directory = tempfile::Builder::new()
        .prefix("probe-")
        .tempdir_in(runtime)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    if port == u16::MAX {
        bail!("Could not reserve a probe port")
    }
    let mut probe_state = state.clone();
    probe_state.rules.clear();
    probe_state.presets.clear();
    probe_state.default_route = "proxy".into();
    let mut config = crate::config::generate(&probe_state, "proxy", port)?;
    config["api"] = json!({"tag":"brewhale-api","listen":directory.path().join("api.sock"),"services":["RoutingService"]});
    if let Some(inbounds) = config["inbounds"].as_array_mut() {
        inbounds.truncate(1);
    }
    let route = command_output(
        Command::new("/sbin/route").args(["-n", "get", "default"]),
        Duration::from_secs(3),
        8192,
    )?;
    let route = String::from_utf8_lossy(&route.stdout);
    let interface = route
        .lines()
        .find_map(|line| line.trim().strip_prefix("interface:").map(str::trim))
        .filter(|name| {
            !name.starts_with("utun")
                && !name.starts_with("lo")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .context(Diagnostic("No physical default network interface. Check your connection and disconnect other VPNs."))?;
    if let Some(outbounds) = config["outbounds"].as_array_mut() {
        for outbound in outbounds.iter_mut().filter(|outbound| {
            outbound["tag"]
                .as_str()
                .is_some_and(|tag| tag.starts_with("node-"))
        }) {
            outbound["streamSettings"]["sockopt"] = json!({"interface":interface});
        }
    }
    let mut engine = Xray::new(
        core,
        directory.path(),
        &runtime.join("geodata"),
        port,
        &state.test_url,
        cancel,
        false,
    );
    engine.wait_for_selection = state.selected == "auto";
    engine.start(&config)?;
    let result = engine.ready().map(|()| {
        if state.selected == "auto" {
            balancer_target(core, directory.path()).ok().flatten()
        } else {
            None
        }
    });
    let stop = engine.stop();
    let target = result?;
    stop?;
    Ok(target)
}

fn balancer_target(core: &Path, runtime: &Path) -> Result<Option<String>> {
    let result = command_output(
        Command::new(core)
            .args(["api", "bi"])
            .arg(format!(
                "--server=unix://{}",
                runtime.join("api.sock").display()
            ))
            .args(["--timeout=1", "--json", "auto"]),
        Duration::from_secs(2),
        65536,
    )?;
    if !result.success {
        bail!("Automatic selection is not available yet")
    }
    let body: Value = serde_json::from_slice(&result.stdout)?;
    let balancer = &body["balancer"];
    Ok([
        &balancer["override"]["target"],
        &balancer["principleTarget"]["tag"][0],
        &balancer["principle_target"]["tag"][0],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|tag| !tag.is_empty())
    .map(str::to_owned))
}

fn auto_fallback(config: &Value) -> Option<&str> {
    let balancer = &config["routing"]["balancers"][0];
    (balancer["tag"] == "auto")
        .then(|| balancer["fallbackTag"].as_str())
        .flatten()
}

/// Carry a measured server across engine startup without pinning the balancer.
/// Only tags belonging to this configuration's auto group may be reused.
fn seed_auto_fallback(config: &mut Value, tag: Option<&str>) {
    let Some(tag) = tag else { return };
    let balancer = &config["routing"]["balancers"][0];
    if balancer["tag"] == "auto"
        && balancer["selector"]
            .as_array()
            .is_some_and(|tags| tags.iter().any(|value| value == tag))
        && config["outbounds"]
            .as_array()
            .is_some_and(|outbounds| outbounds.iter().any(|outbound| outbound["tag"] == tag))
    {
        config["routing"]["balancers"][0]["fallbackTag"] = json!(tag);
    }
}

fn actual_selection(core: &Path, runtime: &Path, state: &State, config: &Value) -> Option<Value> {
    let mut selected = state.selected.clone();
    let mut fallback = false;
    if selected == "auto" {
        let target = balancer_target(core, runtime).ok()?;
        let tag = if let Some(tag) = target.as_deref() {
            tag
        } else {
            fallback = true;
            config["routing"]["balancers"][0]["fallbackTag"].as_str()?
        };
        selected = tag.strip_prefix("node-")?.into();
    }
    let node = state.nodes().into_iter().find(|node| node.id == selected)?;
    Some(
        json!({"id":node.id,"name":node.name.chars().filter(|c| !c.is_control()).take(120).collect::<String>(),"automatic":state.selected == "auto","fallback":fallback}),
    )
}

fn fingerprint(state: &State) -> Result<Vec<u8>> {
    let mut state = state.clone();
    // A new request for the already active server only needs acknowledgement.
    state.selection_revision = 0;
    if state.selected != "auto" {
        state.auto_select = Default::default();
    }
    state.extra.clear();
    for subscription in state.subscriptions.values_mut() {
        subscription.updated = 0.0;
        // Provider quota, expiry and announcements do not change VPN routing.
        subscription.metadata = Default::default();
        subscription.extra.clear();
    }
    for preset in state.presets.values_mut() {
        preset.updated = 0.0;
        preset.extra.clear();
    }
    for asset in state.geodata.values_mut() {
        asset.updated = 0.0;
        asset.extra.clear();
    }
    Ok(serde_json::to_vec(&state)?)
}

struct Rejected {
    fingerprint: Vec<u8>,
    retry_at: Option<Instant>,
}

impl Rejected {
    fn new(fingerprint: Vec<u8>, switching_server: bool) -> Self {
        Self {
            fingerprint,
            // Never unexpectedly switch the user's server a minute after a
            // failed attempt. A fresh explicit request bypasses this backoff.
            retry_at: (!switching_server).then(|| Instant::now() + Duration::from_secs(60)),
        }
    }

    fn blocks(&self, revision: &[u8]) -> bool {
        self.fingerprint == revision && self.retry_at.is_none_or(|at| Instant::now() < at)
    }
}

fn reconnect_request(runtime: &Path) -> Option<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(runtime.join("reconnect.json"))
        .ok()?;
    let mut body = Vec::new();
    file.take(257).read_to_end(&mut body).ok()?;
    if body.len() > 256 {
        return None;
    }
    let value: Value = serde_json::from_slice(&body).ok()?;
    value["id"]
        .as_str()
        .filter(|id| {
            id.len() <= 80
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
        })
        .map(str::to_owned)
}

/// Internal foreground worker. Only the installed root controller starts this.
pub fn serve(profile: &Path, core: &Path, runtime: &Path, uid: u32) -> Result<()> {
    crate::service::check_runtime(profile, runtime, uid)?;
    let parent = unsafe { libc::getppid() };
    let expected_parent = std::env::var("BREWHALE_CONTROLLER_PID")
        .ok()
        .and_then(|value| value.parse::<i32>().ok());
    if expected_parent != Some(parent) || parent <= 1 {
        bail!("Runtime must be started by the installed controller")
    }
    let _lock = crate::service::RuntimeLock::acquire(runtime.join("runtime.lock"))?;
    let system_connection = crate::service::exclusive_tun()?;
    crate::service::recover_stale_runtimes(&system_connection, runtime)?;
    recover(runtime, &system_connection)?;
    let _ = fs::remove_file(runtime.join("reconnect.json"));
    let cancel = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(libc::SIGTERM, Arc::clone(&cancel))?;
    signal_hook::flag::register(libc::SIGINT, Arc::clone(&cancel))?;
    let store = Store {
        home: profile.into(),
    };
    let mut status = Status::new(ConnectionState::Starting);
    status.save(runtime)?;
    let mut engine = Xray::new(
        core,
        runtime,
        &runtime.join("geodata"),
        2180,
        "https://www.gstatic.com/generate_204",
        Arc::clone(&cancel),
        true,
    );
    let mut refresh: Option<OwnedChild> = None;
    let result = (|| -> Result<()> {
        let initial = store
            .read()
            .context(Diagnostic("Could not read the saved VPN profile."))?;
        engine.test_url = initial.test_url.clone();
        let (mut applied_state, mut applied_config) = connection_step(
            candidate(core, profile, runtime, &initial),
            "Could not prepare the VPN configuration. Check the selected server and routing rules.",
        )?;
        let selected = connection_step(
            preflight(core, runtime, &applied_state, Arc::clone(&cancel)),
            "Could not start the server check. Check the network connection and try again.",
        )?;
        seed_auto_fallback(&mut applied_config, selected.as_deref());
        connection_step(
            engine.start(&applied_config),
            "Could not start the VPN engine.",
        )?;
        connection_step(engine.ready(), "Could not check the VPN tunnel.")?;
        connection_step(
            crate::dns::acquire(
                &mut crate::dns::MacSystem,
                &mut crate::dns::FileJournal::new(runtime),
            ),
            "Could not configure macOS DNS for the tunnel.",
        )?;
        status.connected(
            &engine,
            &applied_state,
            &applied_config,
            initial.selection_revision,
        )?;
        let mut applied = fingerprint(&initial)?;
        let mut rejected: Option<Rejected> = None;
        let mut refresh_at = Instant::now();
        let mut selection_at = Instant::now() + Duration::from_secs(3);
        while !cancel.load(Ordering::Relaxed) && unsafe { libc::getppid() } == parent {
            if !engine.running() {
                bail!(Diagnostic("The network engine exited unexpectedly."))
            }
            if refresh
                .as_mut()
                .is_some_and(|child| child.exited().unwrap_or(true))
            {
                refresh = None;
            }
            if refresh.is_none() && Instant::now() >= refresh_at {
                refresh_at = Instant::now() + Duration::from_secs(60);
                let helper = std::env::current_exe()?;
                refresh = OwnedChild::spawn(
                    Command::new(helper)
                        .arg("--home")
                        .arg(profile)
                        .args(["_refresh", "--owner", &uid.to_string()])
                        .env_clear()
                        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin"),
                )
                .ok();
            }
            let operation = reconnect_request(runtime)
                .filter(|id| status.completed_operation.as_ref() != Some(id));
            match store
                .read()
                .and_then(|state| fingerprint(&state).map(|revision| (state, revision)))
            {
                Ok((current, revision)) if operation.is_none() && revision == applied => {
                    if status.selection_revision != current.selection_revision
                        || status.connection_state != ConnectionState::Connected
                        || status.error.is_some()
                    {
                        rejected = None;
                        status.error = None;
                        status.connected(
                            &engine,
                            &applied_state,
                            &applied_config,
                            current.selection_revision,
                        )?;
                        selection_at = Instant::now() + Duration::from_secs(3);
                    }
                }
                Ok((current, revision))
                    if operation.is_some()
                        || status.selection_revision != current.selection_revision
                        || !rejected.as_ref().is_some_and(|item| item.blocks(&revision)) =>
                {
                    let switching_server = current.selected != applied_state.selected;
                    let force = switching_server || operation.is_some();
                    status.connection_state = ConnectionState::Starting;
                    status.error = None;
                    status.save(runtime)?;
                    let update = candidate(core, profile, runtime, &current).and_then(
                        |(state, mut config)| {
                            // Preserve the runtime hint before equality checks:
                            // an unchanged profile must not restart just because
                            // its generated fallback is the first subscription node.
                            seed_auto_fallback(&mut config, auto_fallback(&applied_config));
                            if force || config != applied_config {
                                let selected =
                                    preflight(core, runtime, &state, Arc::clone(&cancel))?;
                                seed_auto_fallback(&mut config, selected.as_deref());
                                // Do not tear down the working tunnel if macOS
                                // has already changed DNS ownership underneath us.
                                check_tunnel_dns(
                                    &mut crate::dns::MacSystem,
                                    &mut crate::dns::FileJournal::new(runtime),
                                )?;
                            }
                            Ok((state, config))
                        },
                    );
                    if engine.cancelled() {
                        break;
                    }
                    // Validation and preflight run with the old TUN still up.
                    // Do not tear it down for a selection already superseded.
                    let latest = store.read();
                    if let Ok(latest) = &latest
                        && (latest.selection_revision != current.selection_revision
                            || latest.selected != current.selected)
                    {
                        continue;
                    }
                    // A read failure cannot confirm intent either. Reject the
                    // attempt without replacing the still working connection.
                    match latest.and(update) {
                        Ok((state, config)) => {
                            let previous_url = engine.test_url.clone();
                            engine.test_url = current.test_url.clone();
                            let outcome = if force || config != applied_config {
                                engine.probe_urls = vec![
                                    (applied_config.clone(), previous_url.clone()),
                                    (config.clone(), current.test_url.clone()),
                                ];
                                let outcome =
                                    replace(&mut engine, &config, &applied_config, || {
                                        verify_tunnel_dns(
                                            &mut crate::dns::MacSystem,
                                            &mut crate::dns::FileJournal::new(runtime),
                                        )
                                    })?;
                                engine.probe_urls.clear();
                                outcome
                            } else {
                                Replacement::Applied
                            };
                            match outcome {
                                Replacement::Applied => {
                                    applied_state = state;
                                    applied_config = config;
                                    applied = revision;
                                    rejected = None;
                                }
                                Replacement::Restored => {
                                    engine.test_url = previous_url;
                                    rejected = Some(Rejected::new(revision, switching_server));
                                    status.error = Some("New configuration failed; previous connection was restored".into());
                                }
                                Replacement::Failed => bail!(Diagnostic(
                                    "Could not apply the new configuration or restart the previous connection."
                                )),
                            }
                        }
                        Err(_) => {
                            rejected = Some(Rejected::new(revision, switching_server));
                            status.error = Some(
                                "Could not apply settings; the previous connection remains active"
                                    .into(),
                            );
                        }
                    }
                    if let Some(operation) = operation {
                        status.completed_operation = Some(operation);
                        status.operation_error = status.error.clone();
                    }
                    status.connected(
                        &engine,
                        &applied_state,
                        &applied_config,
                        current.selection_revision,
                    )?;
                    selection_at = Instant::now() + Duration::from_secs(3);
                }
                Err(_) => {
                    status.connection_state = ConnectionState::Connected;
                    status.error = Some(
                        "Cannot read saved settings; the previous connection remains active".into(),
                    );
                    if let Some(operation) = operation {
                        status.completed_operation = Some(operation);
                        status.operation_error = status.error.clone();
                    }
                    status.save(runtime)?;
                }
                _ => (),
            }
            if Instant::now() >= selection_at {
                status.server = actual_selection(core, runtime, &applied_state, &applied_config);
                status.save(runtime)?;
                selection_at = Instant::now() + Duration::from_secs(3);
            }
            for _ in 0..10 {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        Ok(())
    })();
    status.connection_state = ConnectionState::Stopping;
    status.error = None;
    let _ = status.save(runtime);
    drop(refresh);
    let stop = engine.stop();
    let restore = crate::dns::restore(
        &mut crate::dns::MacSystem,
        &mut crate::dns::FileJournal::new(runtime),
    );
    status.finish(
        &result,
        stop.is_err(),
        restore.is_err(),
        cancel.load(Ordering::Relaxed),
    );
    let _ = status.save(runtime);
    result.and(stop).and(restore)
}
