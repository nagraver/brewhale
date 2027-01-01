//! Versioned, peer-authenticated privileged controller.
use crate::runtime::{self, ConnectionState, OwnedChild, Status, command_output};
use crate::store::{Store, atomic_write, canonical};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const SERVICE_ROOT: &str = "/Library/Application Support/brewhale";
// Existing controllers must remain reachable until an orderly helper upgrade.
const LEGACY_SERVICE_ROOT: &str = "/Library/Application Support/vctl";
const DNS_RECOVERY_VERSION: u64 = 1;
const LIVE_SWITCH_VERSION: u64 = 1;
const AUTO_SELECT_VERSION: u64 = 1;
// Bump only when the installed controller, worker or engine must be replaced.
// GUI-only releases keep the running service, even across app version changes.
const SERVICE_REVISION: u64 = 1;
pub(crate) const AUTO_UPDATE_MESSAGE: &str = "Custom Auto select requires a newer service. Use Settings > Update service while disconnected.";
const DNS_RECOVERY_PENDING: &str =
    "System DNS recovery is pending; Brewhale will retry automatically";
const RECOVERY_RETRY_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServiceLayout {
    Current,
    Legacy,
}
impl ServiceLayout {
    fn root(self) -> &'static Path {
        Path::new(match self {
            Self::Current => SERVICE_ROOT,
            Self::Legacy => LEGACY_SERVICE_ROOT,
        })
    }
    fn label(self, profile: &Path, uid: u32) -> String {
        let name = match self {
            Self::Current => "brewhale",
            Self::Legacy => "vctl",
        };
        format!(
            "io.github.nagraver.{name}.{uid}.{}",
            profile_digest(profile)
        )
    }
    fn controller_label(self, profile: &Path, uid: u32) -> String {
        format!("{}.control", self.label(profile, uid))
    }
    fn runtime(self, profile: &Path, uid: u32) -> PathBuf {
        self.root()
            .join("runtime")
            .join(format!("{uid}-{}", profile_digest(profile)))
    }
    fn socket(self, profile: &Path, uid: u32) -> PathBuf {
        self.root()
            .join("sockets")
            .join(format!("{uid}-{}.sock", profile_digest(profile)))
    }
    fn plist(self, profile: &Path, uid: u32) -> PathBuf {
        PathBuf::from("/Library/LaunchDaemons")
            .join(format!("{}.plist", self.controller_label(profile, uid)))
    }
}

fn profile_digest(profile: &Path) -> String {
    hex::encode(Sha256::digest(profile.as_os_str().as_encoded_bytes()))[..12].to_owned()
}

fn installed_layout(profile: &Path, uid: u32) -> ServiceLayout {
    discover_layout(profile, uid, |path| path.exists())
}

fn discover_layout(profile: &Path, uid: u32, exists: impl Fn(&Path) -> bool) -> ServiceLayout {
    // Definitions take precedence over a stale socket from an earlier process.
    // During migration the new definition is published only after the old job stops.
    for layout in [ServiceLayout::Current, ServiceLayout::Legacy] {
        if exists(&layout.plist(profile, uid)) {
            return layout;
        }
    }
    for layout in [ServiceLayout::Current, ServiceLayout::Legacy] {
        if exists(&layout.socket(profile, uid)) {
            return layout;
        }
    }
    ServiceLayout::Current
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    protocol: u32,
    version: String,
    action: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    protocol: u32,
    version: String,
    result: Option<Value>,
    error: Option<String>,
}

fn decode_request(body: &[u8]) -> Result<Request> {
    if body.len() > 4096 {
        bail!("Control request exceeds limit")
    }
    let request: Request = serde_json::from_slice(body).context("Unsupported control request")?;
    if request.protocol != crate::PROTOCOL_VERSION || request.version != crate::HELPER_WIRE_VERSION
    {
        bail!("System helper upgrade required")
    }
    if !matches!(
        request.action.as_str(),
        "up" | "down" | "restart" | "status" | "install" | "recover" | "uninstall"
    ) {
        bail!("Unsupported control action")
    }
    Ok(request)
}
fn runtime_path(profile: &Path, uid: u32) -> PathBuf {
    ServiceLayout::Current.runtime(profile, uid)
}

fn controller_label(profile: &Path, uid: u32) -> String {
    ServiceLayout::Current.controller_label(profile, uid)
}
fn controller_socket(profile: &Path, uid: u32) -> PathBuf {
    ServiceLayout::Current.socket(profile, uid)
}
fn controller_plist(profile: &Path, uid: u32) -> PathBuf {
    ServiceLayout::Current.plist(profile, uid)
}
fn require_root() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("Administrator approval is required")
    }
    Ok(())
}

/// Walk from / with openat; no user-controlled ancestor or symlink can be accepted.
pub(crate) fn ensure_root_directory(path: &Path, final_mode: u32) -> Result<()> {
    require_root()?;
    if !path.is_absolute() {
        bail!("Root runtime path must be absolute")
    }
    let mut current = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")?;
    let components: Vec<_> = path
        .components()
        .filter_map(|component| match component {
            std::path::Component::RootDir => None,
            std::path::Component::Normal(name) => Some(Ok(name)),
            _ => Some(Err(anyhow::anyhow!("Invalid root directory component"))),
        })
        .collect::<Result<_>>()?;
    for (index, name) in components.iter().enumerate() {
        let name = CString::new(name.as_encoded_bytes())?;
        let mut fd = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::NotFound {
                bail!("Unsafe root service directory")
            }
            let mode = if index + 1 == components.len() {
                final_mode
            } else {
                0o755
            };
            if unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), mode as libc::mode_t) }
                != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            fd = unsafe {
                libc::openat(
                    current.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                bail!("Cannot safely open root service directory")
            }
        }
        let directory = unsafe { File::from_raw_fd(fd) };
        let metadata = directory.metadata()?;
        if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            bail!("Service directories must be root-owned and not writable by other users")
        }
        if index + 1 == components.len()
            && unsafe { libc::fchmod(directory.as_raw_fd(), final_mode as libc::mode_t) } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        current = directory;
    }
    Ok(())
}

pub(crate) fn profile_owner(profile: &Path, expected: Option<u32>) -> Result<(u32, u32)> {
    let file =
        crate::store::open_directory(profile).context("Cannot safely open profile directory")?;
    let metadata = file.metadata()?;
    if metadata.uid() == 0 || expected.is_some_and(|uid| uid != metadata.uid()) {
        bail!("Profile owner mismatch")
    }
    Ok((metadata.uid(), metadata.gid()))
}
pub(crate) fn check_runtime(profile: &Path, runtime: &Path, uid: u32) -> Result<()> {
    require_root()?;
    profile_owner(profile, Some(uid))?;
    if runtime != runtime_path(profile, uid) {
        bail!("Unexpected runtime directory")
    }
    ensure_root_directory(runtime, 0o700)
}
pub(crate) struct TunLease {
    _locks: Vec<RuntimeLock>,
}
pub(crate) fn exclusive_tun() -> Result<TunLease> {
    ensure_root_directory(Path::new(SERVICE_ROOT), 0o755)?;
    let legacy = Path::new(LEGACY_SERVICE_ROOT);
    // Keep this coordination file even on fresh installations: an older client
    // installed later must not be able to acquire a separate system-wide lease.
    ensure_root_directory(legacy, 0o755)?;
    acquire_tun_locks(
        Path::new(SERVICE_ROOT).join("connection.lock"),
        legacy.join("connection.lock"),
    )
}
fn acquire_tun_locks(current: PathBuf, legacy: PathBuf) -> Result<TunLease> {
    // Old installed helpers know only the second lock. Holding both prevents a
    // legacy profile and a Brewhale profile from owning system DNS together.
    let locks = vec![
        RuntimeLock::acquire(current)?,
        RuntimeLock::acquire(legacy)?,
    ];
    Ok(TunLease { _locks: locks })
}
fn recover_stopped(runtime: &Path) -> Result<()> {
    let _runtime = RuntimeLock::acquire(runtime.join("runtime.lock"))?;
    if !runtime::recovery_needed(runtime)? {
        return Ok(());
    }
    let system = exclusive_tun()?;
    runtime::recover(runtime, &system)
}
/// The system lease is required before interpreting any profile's shared DNS value.
/// Recover stale children/journals before a different profile acquires that value.
pub(crate) fn recover_stale_runtimes(lease: &TunLease, current: &Path) -> Result<()> {
    for layout in [ServiceLayout::Current, ServiceLayout::Legacy] {
        let root = layout.root().join("runtime");
        if layout == ServiceLayout::Legacy && !root.try_exists()? {
            continue;
        }
        ensure_root_directory(&root, 0o755)?;
        recover_runtime_root(lease, current, &root)?;
    }
    Ok(())
}
fn recover_runtime_root(lease: &TunLease, current: &Path, root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path == current {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            bail!("Invalid root runtime directory")
        };
        let Some((uid, digest)) = name.split_once('-') else {
            bail!("Invalid root runtime directory")
        };
        if uid.parse::<u32>().is_err()
            || digest.len() != 12
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            bail!("Invalid root runtime directory")
        }
        ensure_root_directory(&path, 0o700)?;
        let runtime_lock = RuntimeLock::acquire(path.join("runtime.lock"));
        if runtime_lock.is_err() && runtime::recovery_needed(&path)? {
            bail!("Another VPN profile is still completing recovery")
        }
        let Ok(_runtime) = runtime_lock else {
            continue;
        };
        if runtime::recovery_needed(&path)? {
            runtime::recover(&path, lease)?;
        }
    }
    Ok(())
}

pub(crate) struct RuntimeLock(File);
impl RuntimeLock {
    pub(crate) fn acquire(path: PathBuf) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            bail!("Unsafe runtime lock")
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            bail!("Service operation is already running")
        }
        Ok(Self(file))
    }
}
impl Drop for RuntimeLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn peer_uid(stream: &UnixStream) -> Result<u32> {
    #[cfg(target_os = "macos")]
    {
        let mut uid = 0;
        let mut gid = 0;
        if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            bail!("Peer identity unavailable")
        }
        Ok(uid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = stream;
        bail!("Brewhale system control requires macOS")
    }
}
fn frame(stream: &mut UnixStream, maximum: usize) -> Result<Vec<u8>> {
    // Socket timeouts apply to each read, not the complete message. Without an
    // absolute deadline a partial client can hold a controller worker (and its
    // shutdown join) far beyond that limit by sending a byte before every timeout.
    let timeout = stream
        .read_timeout()?
        .context("Control connection requires a read timeout")?;
    let deadline = Instant::now() + timeout;
    let mut body = Vec::new();
    let mut buffer = [0_u8; 4096];
    while body.len() <= maximum {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("Control response timed out")
        }
        // Darwin rejects setsockopt(SO_RCVTIMEO) once the peer has closed, even
        // when its complete reply is still buffered. Poll for data/EOF against
        // the absolute deadline without changing the socket after every read.
        let mut descriptor = libc::pollfd {
            fd: stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let milliseconds = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        // SAFETY: the live stream owns fd and descriptor is valid for one entry.
        let ready = unsafe { libc::poll(&mut descriptor, 1, milliseconds) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            bail!("Could not wait for system helper response: {error}");
        }
        if ready == 0 {
            continue;
        }
        if descriptor.revents & libc::POLLNVAL != 0 {
            bail!("System helper connection is no longer valid");
        }
        // POLLHUP is also readable: consume any final buffered reply before EOF.
        // Leave space for the delimiter when the body is exactly at its limit.
        let capacity = buffer
            .len()
            .min(maximum.saturating_sub(body.len()).saturating_add(1));
        let read = match stream.read(&mut buffer[..capacity]) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        if let Some(newline) = buffer[..read].iter().position(|byte| *byte == b'\n') {
            body.extend_from_slice(&buffer[..newline]);
            return Ok(body);
        }
        body.extend_from_slice(&buffer[..read]);
    }
    bail!("Incomplete or oversized control response")
}
fn exchange(profile: &Path, uid: u32, action: &str) -> Result<Value> {
    exchange_at(installed_layout(profile, uid), profile, uid, action)
}
fn exchange_at(layout: ServiceLayout, profile: &Path, uid: u32, action: &str) -> Result<Value> {
    let mut stream = UnixStream::connect(layout.socket(profile, uid))
        .context("System helper is not available; install it in Brewhale")?;
    if peer_uid(&stream)? != 0 {
        bail!("System helper identity check failed")
    }
    stream.set_read_timeout(Some(Duration::from_secs(if action == "status" {
        3
    } else {
        150
    })))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let request = Request {
        protocol: crate::PROTOCOL_VERSION,
        version: crate::HELPER_WIRE_VERSION.into(),
        action: action.into(),
    };
    serde_json::to_writer(&mut stream, &request)?;
    stream.write_all(b"\n")?;
    let bytes = frame(&mut stream, 1_048_576)?;
    let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| {
        anyhow::anyhow!("System helper upgrade required; approve installation in Brewhale")
    })?;
    if reply.protocol != crate::PROTOCOL_VERSION || reply.version != crate::HELPER_WIRE_VERSION {
        bail!("System helper upgrade required; approve installation in Brewhale")
    }
    if let Some(error) = reply.error {
        bail!(error)
    }
    reply.result.context("System helper returned no result")
}
pub fn controller_call(profile: &Path, action: &str) -> Result<Value> {
    // Validate locally, too: unsupported actions must never start installation or a connection.
    decode_request(&serde_json::to_vec(&Request {
        protocol: crate::PROTOCOL_VERSION,
        version: crate::HELPER_WIRE_VERSION.into(),
        action: action.into(),
    })?)?;
    let profile = canonical(profile)?;
    let uid = unsafe { libc::getuid() };
    let owner = if uid == 0 {
        profile_owner(&profile, None)?.0
    } else {
        uid
    };
    if matches!(action, "up" | "restart") {
        let status = exchange(&profile, owner, "status")?;
        validate_start_status(action, &status)?;
    }
    let layout = installed_layout(&profile, owner);
    let result = exchange(&profile, owner, action)?;
    if action == "uninstall" {
        let deadline = Instant::now() + Duration::from_secs(20);
        while layout.plist(&profile, owner).try_exists()?
            || layout.socket(&profile, owner).try_exists()?
        {
            if Instant::now() >= deadline {
                bail!("Service removal has not finished. Check Settings before reinstalling.")
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(result)
}

/// Shared by the GUI and CLI. Never request elevation for status, disconnect,
/// DNS recovery or removal, even when the control socket is unavailable.
pub fn installation_required(profile: &Path, action: &str) -> Result<bool> {
    if !matches!(action, "install" | "up" | "restart") {
        return Ok(false);
    }
    let status = snapshot(profile)?;
    let install = match status["state"].as_str() {
        Some("off") => status["installed"] != true || status["helper_update_required"] == true,
        Some("unknown") if action == "install" && status["helper_version"].is_null() => true,
        Some("unknown") if status["helper_version"].is_string() => {
            bail!("Click Disconnect to finish VPN shutdown first.")
        }
        Some("unknown") => bail!("System service unavailable. Choose Settings > Repair service."),
        _ if action == "install" => bail!("Disconnect before updating the system service."),
        _ => false,
    };
    if install {
        let profile = canonical(profile)?;
        if !profile.try_exists()? {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&profile)?;
        }
        profile_owner(&profile, Some(unsafe { libc::getuid() }))?;
    }
    Ok(install)
}

fn auto_update_required(status: &Value) -> bool {
    status["autoSelectVersion"].as_u64().unwrap_or(0) < AUTO_SELECT_VERSION
}

fn validate_start_status(action: &str, status: &Value) -> Result<()> {
    // Keep stop/recovery and removal available for older installed helpers.
    if matches!(action, "up" | "restart")
        && (status["serviceRevision"].as_u64().unwrap_or(0) < SERVICE_REVISION
            || status["dnsRecoveryVersion"].as_u64().unwrap_or(0) < DNS_RECOVERY_VERSION
            || status["liveSwitchVersion"].as_u64().unwrap_or(0) < LIVE_SWITCH_VERSION
            || auto_update_required(status))
    {
        bail!("Disconnect and update the system service in Settings.")
    }
    Ok(())
}

fn action_failure(action: &str, error: anyhow::Error) -> anyhow::Error {
    let context = match action {
        "up" => "VPN connect failed",
        "down" => "VPN disconnect failed",
        "restart" => "VPN reconnect failed",
        "recover" => "DNS recovery failed",
        "uninstall" => "System helper removal failed",
        "install" => "System helper installation failed",
        _ => "System helper status failed",
    };
    // Retain only the existing safe outer error, never a worker stderr or chain.
    anyhow::anyhow!("{context}: {error}")
}

pub fn snapshot(profile: &Path) -> Result<Value> {
    let profile = canonical(profile)?;
    let uid = unsafe { libc::getuid() };
    let layout = installed_layout(&profile, uid);
    let installed = layout.plist(&profile, uid).exists();
    if !layout.socket(&profile, uid).exists() {
        let mut status = Status::new(ConnectionState::Stopped);
        if installed {
            status.connection_state = ConnectionState::Failed;
            status.error =
                Some("System service unavailable. Choose Settings > Repair service.".into());
        }
        return Ok(status.native(installed));
    }
    match exchange_at(layout, &profile, uid, "status") {
        Ok(value) => connection_snapshot(value),
        Err(error) => {
            let mut status = Status::new(ConnectionState::Failed);
            status.error = Some(error.to_string());
            Ok(status.native(installed))
        }
    }
}

fn connection_snapshot(value: Value) -> Result<Value> {
    let update_required = validate_start_status("up", &value).is_err();
    let mut status = value
        .get("tun")
        .filter(|status| status.is_object())
        .cloned()
        .context("System helper returned no connection state")?;
    status["helper_update_required"] = json!(update_required);
    status["helper_version"] = value["version"].clone();
    status["switch_update_required"] =
        json!(value["liveSwitchVersion"].as_u64().unwrap_or(0) < LIVE_SWITCH_VERSION);
    status["auto_update_required"] = json!(auto_update_required(&value));
    Ok(status)
}

pub fn core_path(override_path: Option<&Path>) -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .context("Executable directory unavailable")?;
    // Both the app and the root-owned deployment ship a sibling engine.
    // Never search PATH or the user's environment from a privileged process.
    let bundled = directory.join("xray");
    let path = if unsafe { libc::geteuid() } == 0 || directory.ends_with("Contents/MacOS") {
        bundled
    } else {
        override_path
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("BREWHALE_CORE").map(PathBuf::from))
            .unwrap_or_else(|| {
                if bundled.exists() {
                    bundled
                } else {
                    directory.join("../.tools/xray")
                }
            })
    };
    if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        bail!("Bundled Xray engine is missing; reinstall Brewhale")
    }
    let path = canonical(&path)?;
    let output = command_output(
        Command::new(&path).arg("version"),
        Duration::from_secs(5),
        65536,
    )?;
    let version = String::from_utf8_lossy(&output.stdout);
    if !output.success || !version.starts_with("Xray 26.9.9 ") {
        bail!("Brewhale requires the bundled Xray 26.9.9 engine")
    }
    Ok(path)
}

fn launchctl(arguments: &[&str], timeout: u64) -> Result<()> {
    let result = command_output(
        Command::new("/bin/launchctl").args(arguments),
        Duration::from_secs(timeout),
        65536,
    )?;
    if !result.success {
        bail!(
            "macOS service manager operation failed (exit status {:?})",
            result.exit_code
        )
    }
    Ok(())
}
fn loaded_status(exit_code: Option<i32>) -> Result<bool> {
    match exit_code {
        Some(0) => Ok(true),
        // launchctl's service-not-found status, distinct from permission/tool failures.
        Some(113) => Ok(false),
        other => bail!("Could not inspect macOS service (exit status {other:?})"),
    }
}
fn is_loaded(target: &str) -> Result<bool> {
    let result = command_output(
        Command::new("/bin/launchctl").args(["print", target]),
        Duration::from_secs(5),
        65536,
    )?;
    loaded_status(result.exit_code)
}

trait StoppingJob {
    fn loaded(&mut self) -> Result<bool>;
    fn bootout(&mut self) -> Result<()>;
}
fn stop_job(job: &mut impl StoppingJob, timeout: Duration) -> Result<()> {
    if !job.loaded()? {
        return Ok(());
    }
    job.bootout()?;
    // bootout acknowledges removal before a running job has actually exited.
    // launchd retains its label while SIGTERM/DNS cleanup is still in progress.
    let started = Instant::now();
    while job.loaded()? {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            bail!("Previous system helper did not finish shutting down")
        }
        thread::sleep(remaining.min(Duration::from_millis(100)));
    }
    Ok(())
}
struct LaunchdJob<'a>(&'a str);
impl StoppingJob for LaunchdJob<'_> {
    fn loaded(&mut self) -> Result<bool> {
        is_loaded(self.0)
    }
    fn bootout(&mut self) -> Result<()> {
        launchctl(&["bootout", self.0], 60)
    }
}
fn stop_launchd(target: &str) -> Result<()> {
    // The controller plist grants 120 seconds for orderly child/DNS shutdown.
    // Only launchd may enforce its exit timeout; installation never force-kills it.
    stop_job(&mut LaunchdJob(target), Duration::from_secs(130))
}

fn read_executable(path: &Path) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 256_000_000 || metadata.mode() & 0o111 == 0 {
        bail!("Invalid application executable")
    }
    let mut body = Vec::new();
    file.take(256_000_001).read_to_end(&mut body)?;
    if body.len() > 256_000_000 {
        bail!("Executable exceeds size limit")
    }
    Ok(body)
}
fn install_snapshot(directory: &Path, core: &Path) -> Result<PathBuf> {
    ensure_root_directory(directory, 0o755)?;
    let helper = read_executable(&canonical(&std::env::current_exe()?)?)?;
    let xray = read_executable(&canonical(core)?)?;
    let mut hash = Sha256::new();
    hash.update(&helper);
    hash.update(&xray);
    let release = directory.join(hex::encode(hash.finalize()));
    if release.exists() {
        ensure_root_directory(&release, 0o755)?;
        // A matching directory name is insufficient proof of immutable contents.
        if read_executable(&release.join("brewhale-helper"))? != helper
            || read_executable(&release.join("xray"))? != xray
        {
            bail!("Installed executable snapshot failed integrity verification")
        }
        return Ok(release);
    }
    let temporary = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(directory)?;
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o755))?;
    atomic_write(&temporary.path().join("brewhale-helper"), &helper, 0o755)?;
    atomic_write(&temporary.path().join("xray"), &xray, 0o755)?;
    fs::rename(temporary.path(), &release)?;
    File::open(directory)?.sync_all()?;
    Ok(release)
}

// Only touch release directories produced by install_snapshot for this
// profile, and only after the new controller completed its handshake.
fn prune_snapshots(directory: &Path, current: &Path) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if path != current
            && entry.file_type()?.is_dir()
            && name.len() == 64
            && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
            && entry.metadata()?.uid() == 0
        {
            fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

trait Deployment {
    fn write(&mut self, body: &[u8]) -> Result<()>;
    fn remove(&mut self) -> Result<()>;
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn ready(&mut self) -> Result<()>;
}
fn activate_deployment(
    target: &mut impl Deployment,
    body: &[u8],
    previous: Option<&[u8]>,
    was_loaded: bool,
) -> Result<()> {
    let install = target
        .write(body)
        .context("writing helper definition")
        .and_then(|()| target.start().context("starting helper"))
        .and_then(|()| target.ready().context("verifying helper handshake"));
    let Err(install_error) = install else {
        return Ok(());
    };
    let cleanup_error = target
        .stop()
        .err()
        .map(|error| format!("; stopping failed helper also failed: {error:#}"))
        .unwrap_or_default();
    let rollback = if let Some(previous) = previous {
        target
            .write(previous)
            .context("restoring previous helper definition")
            .and_then(|()| {
                if was_loaded && cleanup_error.is_empty() {
                    target.start().context("restarting previous helper")
                } else {
                    Ok(())
                }
            })
    } else {
        target
            .remove()
            .context("removing incomplete helper definition")
    };
    if let Err(rollback_error) = rollback {
        bail!(
            "Helper installation failed while {install_error:#}{cleanup_error}; rollback failed while {rollback_error:#}"
        )
    }
    if !cleanup_error.is_empty() {
        bail!(
            "Helper installation failed while {install_error:#}{cleanup_error}; the installation definition was rolled back, but helper shutdown could not be verified"
        )
    }
    let restored = if previous.is_some() {
        "the previous installation was restored"
    } else {
        "the incomplete installation was removed"
    };
    // These causes are platform errors already redacted at the command boundary;
    // retain their stages without exposing raw child stderr or profile contents.
    bail!("Helper installation failed while {install_error:#}{cleanup_error}; {restored}")
}
struct LaunchdDeployment<'a> {
    profile: &'a Path,
    uid: u32,
    plist: &'a Path,
    target: &'a str,
}
impl Deployment for LaunchdDeployment<'_> {
    fn write(&mut self, body: &[u8]) -> Result<()> {
        atomic_write(self.plist, body, 0o644)
    }
    fn remove(&mut self) -> Result<()> {
        match fs::remove_file(self.plist) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
    fn start(&mut self) -> Result<()> {
        launchctl(
            &[
                "bootstrap",
                "system",
                self.plist.to_str().context("Unsupported service path")?,
            ],
            30,
        )
    }
    fn stop(&mut self) -> Result<()> {
        stop_launchd(self.target)
    }
    fn ready(&mut self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(status) =
                exchange_at(ServiceLayout::Current, self.profile, self.uid, "status")
                && status["ready"] == true
                && status["version"] == crate::VERSION
                && validate_start_status("up", &status).is_ok()
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("The new system helper did not complete its version handshake")
    }
}

trait LegacyMigration {
    fn prepare(&mut self) -> Result<()>;
    fn replacement_stopped(&mut self) -> Result<bool>;
    fn restore(&mut self) -> Result<()>;
    fn retire(&mut self) -> Result<()>;
}
fn migrate_controller(
    legacy: &mut impl LegacyMigration,
    install: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let result = legacy.prepare().and_then(|()| install());
    if let Err(error) = result {
        match legacy.replacement_stopped() {
            Ok(true) => (),
            Ok(false) => bail!(
                "Helper migration failed: {error:#}; the replacement helper is still loaded, so the previous controller remains stopped"
            ),
            Err(inspect) => bail!(
                "Helper migration failed: {error:#}; replacement shutdown could not be verified: {inspect:#}"
            ),
        }
        if let Err(rollback) = legacy.restore() {
            bail!(
                "Helper migration failed: {error:#}; restoring the previous service failed: {rollback:#}"
            )
        }
        return Err(error);
    }
    legacy.retire()
}
struct PreviousController<'a> {
    profile: &'a Path,
    uid: u32,
    target: String,
    plist: PathBuf,
    was_loaded: bool,
    stopped: bool,
}
impl LegacyMigration for PreviousController<'_> {
    fn prepare(&mut self) -> Result<()> {
        stop_launchd(&self.target)?;
        self.stopped = true;
        let runtime = ServiceLayout::Legacy.runtime(self.profile, self.uid);
        if runtime.try_exists()? {
            ensure_root_directory(&runtime, 0o700)?;
            recover_stopped(&runtime)?;
        }
        Ok(())
    }
    fn replacement_stopped(&mut self) -> Result<bool> {
        if !self.was_loaded || !self.stopped {
            return Ok(true);
        }
        // A failed new deployment may also fail to stop. Never restart the old
        // controller until launchd confirms the replacement has gone away.
        is_loaded(&format!(
            "system/{}",
            controller_label(self.profile, self.uid)
        ))
        .map(|loaded| !loaded)
    }
    fn restore(&mut self) -> Result<()> {
        if self.was_loaded && self.stopped {
            launchctl(
                &[
                    "bootstrap",
                    "system",
                    self.plist.to_str().context("Unsupported service path")?,
                ],
                30,
            )?;
        }
        Ok(())
    }
    fn retire(&mut self) -> Result<()> {
        match fs::remove_file(&self.plist) {
            Ok(()) => {
                File::open(self.plist.parent().context("Missing service directory")?)?.sync_all()?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let socket = ServiceLayout::Legacy.socket(self.profile, self.uid);
        match fs::remove_file(socket) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

pub fn install_controller(profile: &Path, core: &Path) -> Result<()> {
    require_root()?;
    let profile = canonical(profile)?;
    let (uid, _) = profile_owner(&profile, None)?;
    if let Ok(sudo_uid) = std::env::var("SUDO_UID")
        && sudo_uid.parse::<u32>().ok() != Some(uid)
    {
        bail!("Profile must belong to the administrator request's user")
    }
    let name = controller_label(&profile, uid);
    let target = format!("system/{name}");
    let directory = PathBuf::from(SERVICE_ROOT).join(&name);
    let runtime = runtime_path(&profile, uid);
    ensure_root_directory(&runtime, 0o700)?;
    let _install = RuntimeLock::acquire(runtime.join("deployment.lock"))?;
    // Re-check after the administrator dialog. Another window or CLI may
    // have connected meanwhile. Do not boot out a running tunnel.
    for layout in [ServiceLayout::Current, ServiceLayout::Legacy] {
        let dir = layout.runtime(&profile, uid);
        if dir.try_exists()? {
            ensure_root_directory(&dir, 0o700)?;
            let _idle = RuntimeLock::acquire(dir.join("runtime.lock"))
                .context("Disconnect before updating the system service.")?;
            if let Ok(status) = runtime::read_status(&dir)
                && matches!(
                    status.connection_state,
                    ConnectionState::Starting
                        | ConnectionState::Stopping
                        | ConnectionState::Connected
                )
                && is_loaded(&format!(
                    "system/{}",
                    layout.controller_label(&profile, uid)
                ))?
            {
                bail!("Disconnect before updating the system service.")
            }
        }
    }
    let release = install_snapshot(&directory, core)?;
    let plist = controller_plist(&profile, uid);
    let previous = match fs::read(&plist) {
        Ok(body) => Some(body),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let was_loaded = is_loaded(&target)?;
    // The legacy controller and separate VPN service must not silently coexist
    // with the Rust controller. launchd sends their orderly termination signal.
    let legacy_name = ServiceLayout::Legacy.label(&profile, uid);
    let legacy_target = format!("system/{legacy_name}");
    let legacy_marker = PathBuf::from("/var/run").join(format!("{legacy_name}.enabled"));
    if legacy_marker.exists() {
        fs::remove_file(&legacy_marker)?;
    }
    stop_launchd(&legacy_target)?;
    let definition = json!({
        "Label":name,"ProgramArguments":[release.join("brewhale-helper"),"--home",profile,"--core",release.join("xray"),"_controller","--owner",uid.to_string()],
        "WorkingDirectory":release,"RunAtLoad":true,"KeepAlive":true,"ThrottleInterval":5,"ExitTimeOut":120,"Umask":63,
        "EnvironmentVariables":{"PATH":"/usr/bin:/bin:/usr/sbin:/sbin","BREWHALE_CONTROLLER_LABEL":name},
        "StandardOutPath":directory.join("controller.log"),"StandardErrorPath":directory.join("controller.log")
    });
    let mut body = Vec::new();
    plist::to_writer_xml(&mut body, &definition)?;
    let mut deployment = LaunchdDeployment {
        profile: &profile,
        uid,
        plist: &plist,
        target: &target,
    };
    let old_target = format!(
        "system/{}",
        ServiceLayout::Legacy.controller_label(&profile, uid)
    );
    let mut migration = PreviousController {
        profile: &profile,
        uid,
        was_loaded: is_loaded(&old_target)?,
        target: old_target,
        plist: ServiceLayout::Legacy.plist(&profile, uid),
        stopped: false,
    };
    migrate_controller(&mut migration, || {
        if was_loaded {
            stop_launchd(&target)?;
        }
        activate_deployment(&mut deployment, &body, previous.as_deref(), was_loaded)
    })?;
    let legacy_plist = PathBuf::from("/Library/LaunchDaemons").join(format!("{legacy_name}.plist"));
    if legacy_plist.exists() {
        fs::remove_file(legacy_plist)?;
    }
    // A maintenance failure must not undo an already verified deployment.
    if prune_snapshots(&directory, &release).is_err() {
        eprintln!("Could not clean up an old service release");
    }
    Ok(())
}

pub fn refresh_as_user(profile: &Path, uid: u32) -> Result<()> {
    let (_, gid) = profile_owner(profile, Some(uid))?;
    if unsafe { libc::geteuid() } == 0 {
        // Drop supplementary groups first; UID is dropped last and cannot be regained.
        if unsafe { libc::setgroups(0, std::ptr::null()) } != 0
            || unsafe { libc::setgid(gid) } != 0
            || unsafe { libc::setuid(uid) } != 0
        {
            bail!("Could not drop system privileges")
        }
    }
    if unsafe { libc::geteuid() } != uid || unsafe { libc::getuid() } != uid {
        bail!("Refresh must run as the profile owner")
    }
    crate::sources::refresh(&Store::new(profile)?)
}

struct Controller {
    profile: PathBuf,
    core: PathBuf,
    runtime: PathBuf,
    uid: u32,
    child: Mutex<Option<OwnedChild>>,
    reconnect: Mutex<()>,
    admission: Admission,
}
struct Admission {
    generation: AtomicU64,
    stopping: AtomicBool,
    closing: AtomicBool,
    shutdown: Arc<AtomicBool>,
}
impl Admission {
    fn new(shutdown: Arc<AtomicBool>) -> Self {
        Self {
            generation: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            shutdown,
        }
    }
    fn ticket(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    fn check(&self, ticket: u64) -> Result<()> {
        if self.closing.load(Ordering::SeqCst) || self.shutdown.load(Ordering::SeqCst) {
            bail!("System helper is shutting down")
        }
        if self.stopping.load(Ordering::SeqCst) || self.ticket() != ticket {
            bail!("Connection request was cancelled by a later stop")
        }
        Ok(())
    }
    fn admitted<T, R>(
        &self,
        ticket: u64,
        mutex: &Mutex<T>,
        action: impl FnOnce(&mut T) -> Result<R>,
    ) -> Result<R> {
        let mut state = mutex
            .lock()
            .map_err(|_| anyhow::anyhow!("Controller state unavailable"))?;
        self.check(ticket)?;
        action(&mut state)
    }
    fn stop(&self) -> Result<Stopping<'_>> {
        if self.stopping.swap(true, Ordering::SeqCst) {
            bail!("VPN is already stopping")
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(Stopping(self))
    }
    fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
    fn begin_close(&self) -> Result<Closing<'_>> {
        if self.shutdown.load(Ordering::SeqCst)
            || self
                .closing
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            bail!("System helper is already shutting down")
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(Closing(self))
    }
}
struct Closing<'a>(&'a Admission);
impl Closing<'_> {
    fn commit(self) {
        self.0.shutdown.store(true, Ordering::SeqCst);
    }
}
impl Drop for Closing<'_> {
    fn drop(&mut self) {
        // Cancel requests accepted during the unsuccessful uninstall as well.
        // A committed uninstall or a concurrent signal must never reopen admission.
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        if !self.0.shutdown.load(Ordering::SeqCst) {
            self.0.closing.store(false, Ordering::SeqCst);
        }
    }
}
struct Stopping<'a>(&'a Admission);
impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        self.0.generation.fetch_add(1, Ordering::SeqCst);
        self.0.stopping.store(false, Ordering::SeqCst);
    }
}
fn fresh_status(mut status: Status, now: f64) -> Status {
    // Validation, proxy preflight and orderly DNS recovery are bounded operations
    // that may take longer than the steady-state three-second selection poll.
    let maximum_age = match status.connection_state {
        ConnectionState::Starting | ConnectionState::Stopping => 120.0,
        _ => 30.0,
    };
    if !matches!(
        status.connection_state,
        ConnectionState::Stopped | ConnectionState::Failed
    ) && (now - status.updated > maximum_age || status.updated > now + 5.0)
    {
        status.connection_state = ConnectionState::Failed;
        status.server = None;
        status.error =
            Some("VPN status is stale; the current connection could not be verified".into());
    }
    status
}
impl Controller {
    fn status(&self) -> Value {
        let status = runtime::read_status(&self.runtime)
            .unwrap_or_else(|_| Status::new(ConnectionState::Stopped));
        fresh_status(status, crate::model::now()).native(true)
    }
    fn up(&self, ticket: u64) -> Result<Value> {
        profile_owner(&self.profile, Some(self.uid))?;
        self.admission.check(ticket)?;
        let pid = self.admission.admitted(ticket, &self.child, |child| {
            let _deployment = RuntimeLock::acquire(self.runtime.join("deployment.lock"))?;
            if child
                .as_mut()
                .is_some_and(|child| !child.exited().unwrap_or(false))
            {
                bail!("VPN is already running")
            }
            *child = None;
            recover_stopped(&self.runtime)?;
            let mut status = Status::new(ConnectionState::Starting);
            status.save(&self.runtime)?;
            let executable = std::env::current_exe()?;
            let mut command = Command::new(executable);
            command
                .arg("--home")
                .arg(&self.profile)
                .arg("--core")
                .arg(&self.core)
                .args(["_runtime", "--owner", &self.uid.to_string(), "--runtime"])
                .arg(&self.runtime)
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("BREWHALE_CONTROLLER_PID", std::process::id().to_string());
            self.admission.check(ticket)?;
            match OwnedChild::spawn(&mut command) {
                Ok(process) => {
                    let pid = process.id();
                    *child = Some(process);
                    Ok(pid)
                }
                Err(error) => {
                    status.connection_state = ConnectionState::Failed;
                    status.error = Some("The VPN worker could not be started".into());
                    status.save(&self.runtime)?;
                    Err(error)
                }
            }
        })?;
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            if let Some(value) = self.startup_result(ticket, pid)? {
                return Ok(value);
            }
            thread::sleep(Duration::from_millis(100));
        }
        let mut child = self
            .child
            .lock()
            .map_err(|_| anyhow::anyhow!("Controller state unavailable"))?;
        self.admission.check(ticket)?;
        if child.as_ref().map(OwnedChild::id) != Some(pid) {
            bail!("Connection request was superseded")
        }
        let _stopping = self.admission.stop()?;
        self.stop_locked(&mut child)?;
        bail!("Connection timed out and was stopped")
    }
    fn startup_result(&self, ticket: u64, pid: u32) -> Result<Option<Value>> {
        self.admission.admitted(ticket, &self.child, |child| {
            // Maintenance may have reaped this worker between polls. Read the
            // terminal result under the same lock that guards its replacement.
            if child.as_ref().is_some_and(|process| process.id() != pid) {
                bail!("Connection request was superseded")
            }
            let Ok(status) = runtime::read_status(&self.runtime) else {
                if child.is_none() {
                    bail!("VPN worker exited without reporting a connection status")
                }
                return Ok(None);
            };
            if child.is_none() && status.pid != pid {
                bail!("Connection request was superseded")
            }
            if child.is_none()
                && !matches!(
                    status.connection_state,
                    ConnectionState::Stopped | ConnectionState::Failed
                )
            {
                bail!("VPN worker exited without reporting a final status")
            }
            match status.connection_state {
                ConnectionState::Connected => Ok(Some(status.native(true))),
                ConnectionState::Failed | ConnectionState::Stopped => {
                    bail!(
                        status
                            .error
                            .unwrap_or_else(|| "VPN stopped during startup".into())
                    )
                }
                // The worker is still rolling back. An explicit Disconnect
                // already cancels the admission ticket independently.
                ConnectionState::Starting | ConnectionState::Stopping => Ok(None),
            }
        })
    }
    fn down(&self) -> Result<Value> {
        let _stopping = self.admission.stop()?;
        let mut child = self
            .child
            .lock()
            .map_err(|_| anyhow::anyhow!("Controller state unavailable"))?;
        self.stop_locked(&mut child)
    }
    fn stop_locked(&self, child: &mut Option<OwnedChild>) -> Result<Value> {
        let mut status = runtime::read_status(&self.runtime)
            .unwrap_or_else(|_| Status::new(ConnectionState::Stopping));
        status.connection_state = ConnectionState::Stopping;
        status.error = None;
        status.save(&self.runtime)?;
        if let Some(mut process) = child.take() {
            process.stop_timeout(Duration::from_secs(60))?;
        }
        recover_stopped(&self.runtime)?;
        let mut status = Status::new(ConnectionState::Stopped);
        status.save(&self.runtime)?;
        Ok(status.native(true))
    }
    fn restart(&self, ticket: u64) -> Result<Value> {
        let _operation = self
            .reconnect
            .try_lock()
            .map_err(|_| anyhow::anyhow!("Reconnect is already in progress"))?;
        let id = format!(
            "{:x}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        );
        let running = self.admission.admitted(ticket, &self.child, |child| {
            if child.is_none() {
                return Ok(false);
            }
            atomic_write(
                &self.runtime.join("reconnect.json"),
                &serde_json::to_vec(&json!({"id":id}))?,
                0o600,
            )?;
            Ok(true)
        })?;
        if !running {
            return self.up(ticket);
        }
        let deadline = Instant::now() + Duration::from_secs(120);
        while Instant::now() < deadline {
            self.admission.check(ticket)?;
            if let Ok(status) = runtime::read_status(&self.runtime) {
                if status.completed_operation.as_deref() == Some(&id) {
                    if let Some(error) = status.operation_error {
                        bail!(error)
                    }
                    return Ok(status.native(true));
                }
                if matches!(
                    status.connection_state,
                    ConnectionState::Stopped | ConnectionState::Stopping | ConnectionState::Failed
                ) {
                    bail!("Reconnect was cancelled or the VPN stopped")
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("Reconnect has not completed; inspect connection status")
    }
    fn action(&self, action: &str) -> Result<Value> {
        let ticket = self.admission.ticket();
        match action {
            "status" => Ok(json!({
                "ready": true, "protocol": crate::PROTOCOL_VERSION, "version": crate::VERSION,
                "dnsRecoveryVersion": DNS_RECOVERY_VERSION, "liveSwitchVersion": LIVE_SWITCH_VERSION,
                "autoSelectVersion": AUTO_SELECT_VERSION, "serviceRevision": SERVICE_REVISION,
                "tun": self.status()
            })),
            "up" => self.up(ticket),
            "down" => self.down(),
            "restart" => self.restart(ticket),
            "recover" => {
                let child = self
                    .child
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Controller state unavailable"))?;
                if child.is_some() {
                    bail!("Disconnect the VPN before recovery")
                };
                drop(child);
                self.down()
            }
            "install" => Ok(self.status()),
            "uninstall" => {
                let _deployment = RuntimeLock::acquire(self.runtime.join("deployment.lock"))?;
                let closing = self.admission.begin_close()?;
                let status = self.down()?;
                fs::remove_file(controller_plist(&self.profile, self.uid))?;
                closing.commit();
                Ok(status)
            }
            _ => bail!("Unsupported control action"),
        }
    }
    fn maintain(&self, next_recovery: &mut Instant, recover: impl FnOnce(&Path) -> Result<()>) {
        let Ok(mut child) = self.child.try_lock() else {
            return;
        };
        let exited_pid = child
            .as_mut()
            .and_then(|child| child.exited().unwrap_or(true).then(|| child.id()));
        if let Some(pid) = exited_pid {
            // Reaping can wait for descendants/output readers. It belongs on the
            // maintenance thread as well, never the control socket listener.
            *child = None;
            let mut status = runtime::read_status(&self.runtime)
                .unwrap_or_else(|_| Status::new(ConnectionState::Failed));
            if status.connection_state != ConnectionState::Stopped {
                // Include workers that exited before their first status write.
                status.pid = pid;
                status.connection_state = ConnectionState::Failed;
                status
                    .error
                    .get_or_insert_with(|| "VPN worker exited unexpectedly".into());
                status.core_pid = None;
                status.server = None;
                let _ = status.save(&self.runtime);
            }
        }
        if child.is_some() || (exited_pid.is_none() && Instant::now() < *next_recovery) {
            return;
        }
        let mut status = runtime::read_status(&self.runtime)
            .unwrap_or_else(|_| Status::new(ConnectionState::Failed));
        let recovery_only = status.error.as_deref() == Some(DNS_RECOVERY_PENDING);
        let stopping = status.connection_state == ConnectionState::Stopping;
        if runtime::recovery_needed(&self.runtime).unwrap_or(true) || stopping || recovery_only {
            // Keep the child mutex until recovery and its status write finish:
            // a new worker must not start between them. The real recovery also
            // holds the runtime and system-wide leases before changing DNS.
            let recovered = recover(&self.runtime);
            if recovered.is_ok() && (stopping || recovery_only) {
                status = Status::new(ConnectionState::Stopped);
            } else if recovered.is_err() {
                status.connection_state = ConnectionState::Failed;
                status
                    .error
                    .get_or_insert_with(|| DNS_RECOVERY_PENDING.into());
            }
            status.core_pid = None;
            status.server = None;
            let _ = status.save(&self.runtime);
        }
        *next_recovery = Instant::now() + RECOVERY_RETRY_INTERVAL;
    }
    fn maintain_until_shutdown(&self) {
        let mut next_recovery = Instant::now();
        while !self.admission.shutdown.load(Ordering::SeqCst) {
            self.maintain(&mut next_recovery, recover_stopped);
            thread::sleep(Duration::from_millis(250));
        }
    }
}

pub fn serve_controller(profile: &Path, core: &Path, uid: u32) -> Result<()> {
    require_root()?;
    let profile = canonical(profile)?;
    profile_owner(&profile, Some(uid))?;
    let name = controller_label(&profile, uid);
    if std::env::var("BREWHALE_CONTROLLER_LABEL").ok().as_deref() != Some(&name) {
        bail!("Controller must be started by the installed macOS service")
    }
    let runtime = runtime_path(&profile, uid);
    check_runtime(&profile, &runtime, uid)?;
    let _controller_lock = RuntimeLock::acquire(runtime.join("controller.lock"))?;
    // A surviving worker observes its parent change and exits. Never recover while it holds the runtime lock.
    let deadline = Instant::now() + Duration::from_secs(20);
    let recovery_pending;
    loop {
        if let Ok(_lock) = RuntimeLock::acquire(runtime.join("runtime.lock")) {
            recovery_pending = runtime::recovery_needed(&runtime)?;
            break;
        }
        if Instant::now() >= deadline {
            bail!("Previous VPN worker is still stopping")
        }
        thread::sleep(Duration::from_millis(100));
    }
    let mut status = Status::new(ConnectionState::Stopped);
    if recovery_pending {
        status.connection_state = ConnectionState::Failed;
        status.error = Some(DNS_RECOVERY_PENDING.into());
    }
    status.save(&runtime)?;
    let socket = controller_socket(&profile, uid);
    ensure_root_directory(socket.parent().context("Missing socket directory")?, 0o755)?;
    if socket.exists() {
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let socket_c = CString::new(socket.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::chown(socket_c.as_ptr(), uid, u32::MAX) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    listener.set_nonblocking(true)?;
    let shutdown = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(libc::SIGTERM, Arc::clone(&shutdown))?;
    signal_hook::flag::register(libc::SIGINT, Arc::clone(&shutdown))?;
    let controller = Arc::new(Controller {
        profile,
        core: core.into(),
        runtime,
        uid,
        child: Mutex::new(None),
        reconnect: Mutex::new(()),
        admission: Admission::new(Arc::clone(&shutdown)),
    });
    let connections = Arc::new(AtomicUsize::new(0));
    let mut workers: Vec<thread::JoinHandle<()>> = Vec::new();
    // Exactly one background task reaps workers and retries retained journals.
    // A disconnected or temporarily missing network service must not leave the
    // listener unavailable or require another manual Recover DNS request.
    let maintenance = {
        let controller = Arc::clone(&controller);
        thread::spawn(move || controller.maintain_until_shutdown())
    };
    let mut listener_error = None;
    while !shutdown.load(Ordering::Relaxed) {
        let mut index = 0;
        while index < workers.len() {
            if workers[index].is_finished() {
                let _ = workers.swap_remove(index).join();
            } else {
                index += 1;
            }
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                if !peer_uid(&stream).is_ok_and(|peer| peer == uid || peer == 0)
                    || connections.load(Ordering::Relaxed) >= 16
                {
                    continue;
                }
                if stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(5))))
                    .is_err()
                {
                    continue;
                }
                let controller = Arc::clone(&controller);
                let connections = Arc::clone(&connections);
                connections.fetch_add(1, Ordering::Relaxed);
                workers.push(thread::spawn(move || {
                    let result = frame(&mut stream, 4096)
                        .and_then(|body| decode_request(&body))
                        .and_then(|request| {
                            controller
                                .action(&request.action)
                                .map_err(|error| action_failure(&request.action, error))
                        });
                    let (result, error) = match result {
                        Ok(value) => (Some(value), None),
                        Err(error) => (None, Some(error.to_string())),
                    };
                    let reply = Reply {
                        protocol: crate::PROTOCOL_VERSION,
                        version: crate::HELPER_WIRE_VERSION.into(),
                        result,
                        error,
                    };
                    let _ = serde_json::to_writer(&mut stream, &reply);
                    let _ = stream.write_all(b"\n");
                    connections.fetch_sub(1, Ordering::Relaxed);
                }));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(error) => {
                listener_error = Some(error);
                break;
            }
        }
    }
    // Close admission first, then join every accepted request. In particular a
    // down/uninstall thread must finish before any runtime directory is removed.
    controller.admission.close();
    shutdown.store(true, Ordering::SeqCst);
    drop(listener);
    let _ = maintenance.join();
    for worker in workers {
        let _ = worker.join();
    }
    let _ = controller.down();
    let _ = fs::remove_file(socket);
    if !controller_plist(&controller.profile, uid).exists() {
        ensure_root_directory(&controller.runtime, 0o700)?;
        fs::remove_dir_all(&controller.runtime)?;
        let release_directory = PathBuf::from(SERVICE_ROOT).join(&name);
        ensure_root_directory(&release_directory, 0o755)?;
        fs::remove_dir_all(release_directory)?;
        // launchd must forget KeepAlive before process exit; the plist has already been removed.
        let _ = launchctl(&["bootout", &format!("system/{name}")], 10);
    }
    listener_error.map_or(Ok(()), |error| Err(error.into()))
}
