use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: u64 = 2 * 1024 * 1024;

struct RunningProcess(Child);

impl Drop for RunningProcess {
    fn drop(&mut self) {
        // Each command owns a fresh process group. Kill network/git children
        // too, including when polling or reading captured output fails.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

/// File-backed output avoids pipe deadlocks, and a deadline bounds network tools.
pub fn output(command: &mut Command, timeout: Duration) -> Result<String> {
    let stdout = tempfile::tempfile()?;
    let stderr = tempfile::tempfile()?;
    let child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout.try_clone()?))
        .stderr(Stdio::from(stderr.try_clone()?))
        .spawn()
        .with_context(|| format!("Start {:?}", command.get_program()))?;
    let mut running = RunningProcess(child);
    let deadline = Instant::now() + timeout;
    let status = loop {
        ensure!(
            stdout.metadata()?.len() <= OUTPUT_LIMIT && stderr.metadata()?.len() <= OUTPUT_LIMIT,
            "Build tool output exceeded 2 MiB"
        );
        if let Some(status) = running.0.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            bail!("{:?} timed out", command.get_program());
        }
        thread::sleep(Duration::from_millis(25));
    };
    // A successful parent can still leave background children behind.
    drop(running);
    let stdout = read_output(stdout)?;
    let stderr = read_output(stderr)?;
    ensure!(
        status.success(),
        "{:?} failed: {}",
        command.get_program(),
        stderr.trim()
    );
    Ok(stdout)
}

fn read_output(mut file: std::fs::File) -> Result<String> {
    use std::io::{Seek, SeekFrom};
    ensure!(
        file.metadata()?.len() <= OUTPUT_LIMIT,
        "Build tool output exceeded 2 MiB"
    );
    file.seek(SeekFrom::Start(0))?;
    let mut output = String::new();
    file.take(OUTPUT_LIMIT).read_to_string(&mut output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_cancels_descendants() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("orphan");
        let result = output(
            Command::new("/bin/sh")
                .args(["-c", "(sleep 0.2; touch \"$1\") & wait", "sh"])
                .arg(&marker),
            Duration::from_millis(25),
        );
        assert!(result.unwrap_err().to_string().contains("timed out"));
        thread::sleep(Duration::from_millis(300));
        assert!(!marker.exists());
    }

    #[test]
    fn completed_parent_does_not_leave_descendants() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("orphan");
        output(
            Command::new("/bin/sh")
                .args(["-c", "(sleep 0.2; touch \"$1\") & exit 0", "sh"])
                .arg(&marker),
            Duration::from_secs(2),
        )
        .unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(!marker.exists());
    }
}
