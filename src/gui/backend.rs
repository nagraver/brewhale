//! Blocking helper operations. The GUI runs these on background workers.
use super::models::{LatencyResult, PROTOCOL_VERSION, Snapshot, SubscriptionDetails};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const ERROR_LIMIT: usize = 64 * 1024;
// Large allow-lists can contain thousands of stable server IDs.
const INPUT_LIMIT: usize = 512 * 1024;
const OPERATION_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct Backend {
    pub helper: PathBuf,
    pub home: PathBuf,
}

impl Backend {
    pub fn new() -> Result<Self> {
        let executable = std::env::current_exe().context("Could not locate Brewhale")?;
        let helper = executable
            .parent()
            .context("Could not locate Brewhale")?
            .join("brewhale-helper");
        ensure!(
            helper.is_file(),
            "The bundled VPN helper is missing. Reinstall Brewhale."
        );
        let home = brewhale::cli::default_home();
        brewhale::store::validate_profile_location(&home)?;
        Ok(Self { helper, home })
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        let reply = self.run_for(&["snapshot".into()], None, Duration::from_secs(15))?;
        let snapshot: Snapshot =
            serde_json::from_str(&reply).context("Could not read the VPN status")?;
        ensure!(
            snapshot.protocol == PROTOCOL_VERSION,
            "This helper version is incompatible. Reinstall Brewhale."
        );
        Ok(snapshot)
    }

    pub fn subscription_details(&self, key: &str) -> Result<SubscriptionDetails> {
        let reply = self.run(
            &["sub".into(), "show".into(), "--".into(), key.into()],
            None,
        )?;
        serde_json::from_str(&reply).map_err(|_| {
            anyhow::anyhow!("Could not read subscription details. Update Brewhale and try again.")
        })
    }

    pub fn run(&self, arguments: &[String], input: Option<String>) -> Result<String> {
        self.run_for(arguments, input, OPERATION_TIMEOUT)
    }

    pub fn run_cancellable(
        &self,
        arguments: &[String],
        input: Option<String>,
        cancelled: &AtomicBool,
    ) -> Result<String> {
        let mut command = self.command(arguments);
        let reply = capture(
            &mut command,
            input.as_deref(),
            OPERATION_TIMEOUT,
            Some(cancelled),
            |_| Ok(()),
        )?;
        reply.text(input.as_deref())
    }

    fn run_for(
        &self,
        arguments: &[String],
        input: Option<String>,
        timeout: Duration,
    ) -> Result<String> {
        let mut command = self.command(arguments);
        let reply = capture(&mut command, input.as_deref(), timeout, None, |_| Ok(()))?;
        reply.text(input.as_deref())
    }

    pub fn tunnel(&self, action: &str) -> Result<String> {
        ensure!(
            matches!(
                action,
                "up" | "down" | "restart" | "install" | "recover" | "uninstall"
            ),
            "Unknown VPN action"
        );
        if brewhale::service::installation_required(&self.home, action)? {
            let helper = self.helper.to_str().context("Invalid application path")?;
            let home = self.home.to_str().context("Invalid profile path")?;
            let shell = [helper, "--home", home, "_controller-install"]
                .map(shell_quote)
                .join(" ");
            let script = format!(
                "with timeout of 300 seconds\ndo shell script {} with administrator privileges\nend timeout",
                apple_quote(&shell)
            );
            let mut command = Command::new("/usr/bin/osascript");
            command.args(["-e", &script]);
            let reply = capture(&mut command, None, OPERATION_TIMEOUT, None, |_| Ok(()))?;
            if !reply.status.success() {
                let message = String::from_utf8_lossy(&reply.stderr);
                if message.contains("(-128)") {
                    bail!("System service installation cancelled.")
                }
                if message.contains("Use Recover DNS") {
                    bail!(
                        "The previous service has pending DNS changes. Use Settings > Recover DNS before upgrading."
                    )
                }
                if message.contains("Disconnect before") {
                    bail!("Disconnect before updating the system service.")
                }
                if message.contains("previous installation was restored") {
                    bail!("Service update failed. The previous installation was restored.")
                }
                bail!(
                    "Service installation failed. Check administrator approval and the service in Settings."
                );
            }
        }
        if action == "install" {
            self.run(&["controller-status".into()], None)
        } else {
            self.run(&["control".into(), action.into()], None)
        }
    }

    pub fn ping(
        &self,
        subscription: Option<&str>,
        server: Option<&str>,
        cancelled: &AtomicBool,
        mut receive: impl FnMut(LatencyResult),
    ) -> Result<()> {
        let mut arguments = vec!["latency".into()];
        if let Some(subscription) = subscription {
            arguments.push(format!("--subscription={subscription}"));
        }
        if let Some(server) = server {
            arguments.push(format!("--server={server}"));
        }
        let mut command = self.command(&arguments);
        let mut pending = Vec::new();
        let reply = capture(
            &mut command,
            None,
            OPERATION_TIMEOUT,
            Some(cancelled),
            |bytes| {
                pending.extend_from_slice(bytes);
                ensure!(pending.len() <= ERROR_LIMIT, "Invalid latency response");
                while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                    let line = pending.drain(..=end).collect::<Vec<_>>();
                    if line.iter().all(u8::is_ascii_whitespace) {
                        continue;
                    }
                    let result = serde_json::from_slice::<LatencyResult>(&line)
                        .context("Invalid latency response")?;
                    receive(result);
                }
                Ok(())
            },
        );
        if cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let reply = reply?;
        reply.text(None)?;
        if !pending.iter().all(u8::is_ascii_whitespace) {
            receive(serde_json::from_slice(&pending).context("Invalid latency response")?);
        }
        Ok(())
    }

    fn command(&self, arguments: &[String]) -> Command {
        let mut command = Command::new(&self.helper);
        command.arg("--home").arg(&self.home).args(arguments);
        command
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn apple_quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    )
}

struct Reply {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Reply {
    fn text(self, private_input: Option<&str>) -> Result<String> {
        if !self.status.success() {
            let raw = if self.stderr.is_empty() {
                &self.stdout
            } else {
                &self.stderr
            };
            let mut message = String::from_utf8_lossy(raw).trim().to_owned();
            if let Some(input) = private_input {
                let secret = serde_json::from_str::<serde_json::Value>(input)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("url")
                            .and_then(|url| url.as_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| input.trim().to_owned());
                if !secret.is_empty() {
                    message = message.replace(&secret, "[subscription link]");
                }
            }
            message = message
                .chars()
                .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                .take(2000)
                .collect();
            if message.is_empty() {
                bail!("The VPN helper could not complete this operation");
            }
            bail!("{message}");
        }
        String::from_utf8(self.stdout).context("The VPN helper returned invalid text")
    }
}

// A process group confines cancellation to the helper and its own children.
// Pipes are nonblocking so timeout/cancellation also works during reads/writes.
struct RunningChild {
    process: Child,
    complete: bool,
}

impl Drop for RunningChild {
    fn drop(&mut self) {
        if !self.complete {
            // Descendants may still hold pipes after the immediate child exits.
            unsafe { libc::kill(-(self.process.id() as i32), libc::SIGKILL) };
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(flags >= 0, "Could not open a helper pipe");
    ensure!(
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        "Could not open a helper pipe"
    );
    Ok(())
}

fn drain(
    pipe: &mut impl Read,
    output: &mut Vec<u8>,
    limit: usize,
    receive: &mut impl FnMut(&[u8]) -> Result<()>,
) -> Result<bool> {
    let mut buffer = [0; 8192];
    // Keep cancellation responsive even when a faulty child writes continuously.
    for _ in 0..16 {
        match pipe.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                ensure!(
                    output.len() + count <= limit,
                    "The VPN helper response was too large"
                );
                output.extend_from_slice(&buffer[..count]);
                receive(&buffer[..count])?;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => bail!("Could not read the VPN helper response"),
        }
    }
    Ok(false)
}

fn capture(
    command: &mut Command,
    input: Option<&str>,
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
    mut receive: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Reply> {
    ensure!(
        input.is_none_or(|value| value.len() <= INPUT_LIMIT),
        "The request is too large"
    );
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        bail!("Cancelled");
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = RunningChild {
        process: command.spawn().context("Could not start the VPN helper")?,
        complete: false,
    };
    let mut stdout = child
        .process
        .stdout
        .take()
        .context("Could not open a helper pipe")?;
    let mut stderr = child
        .process
        .stderr
        .take()
        .context("Could not open a helper pipe")?;
    let mut stdin = child.process.stdin.take();
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    if let Some(pipe) = &stdin {
        nonblocking(pipe)?;
    }
    let input = input.unwrap_or("").as_bytes();
    let mut written = 0;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut status = None;
    let start = Instant::now();
    loop {
        if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            bail!("Cancelled");
        }
        ensure!(
            start.elapsed() < timeout,
            "The operation timed out. Refresh the VPN status before trying again."
        );
        if let Some(pipe) = stdin.as_mut() {
            if written < input.len() {
                match pipe.write(&input[written..]) {
                    Ok(0) => bail!("Could not send data to the VPN helper"),
                    Ok(count) => written += count,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                        stdin = None;
                    }
                    Err(_) => bail!("Could not send data to the VPN helper"),
                }
            }
            if written == input.len() {
                stdin = None;
            }
        }
        if !stdout_done {
            stdout_done = drain(&mut stdout, &mut output, OUTPUT_LIMIT, &mut receive)?;
        }
        if !stderr_done {
            stderr_done = drain(&mut stderr, &mut errors, ERROR_LIMIT, &mut |_| Ok(()))?;
        }
        if status.is_none() {
            status = child
                .process
                .try_wait()
                .context("Could not read the VPN helper status")?;
        }
        if let Some(status) = status
            && stdout_done
            && stderr_done
        {
            child.complete = true;
            ensure!(
                !status.success() || written == input.len(),
                "The VPN helper did not read the complete request"
            );
            return Ok(Reply {
                status,
                stdout: output,
                stderr: errors,
            });
        }
        thread::sleep(Duration::from_millis(20));
    }
}
