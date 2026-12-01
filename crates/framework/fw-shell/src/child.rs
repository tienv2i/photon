//! Preliminary child-process spawn, readiness polling, graceful termination,
//! and bounded NDJSON stdio pipe communication for L1 orchestration.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::is_socket_alive;

/// Default line limit (1 MiB) for NDJSON stdio worker frames.
pub const MAX_STDIO_FRAME_BYTES: usize = 1024 * 1024;

/// Specification for spawning a managed child process with optional IPC socket readiness.
#[derive(Debug, Clone)]
pub struct ChildSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub current_dir: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub socket_path: Option<PathBuf>,
    pub graceful_shutdown_timeout: Duration,
    pub kill_on_drop: bool,
}

impl ChildSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            current_dir: None,
            env: BTreeMap::new(),
            socket_path: None,
            graceful_shutdown_timeout: Duration::from_secs(2),
            kill_on_drop: true,
        }
    }

    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn current_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(dir.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, val: impl Into<String>) -> Self {
        self.env.insert(key.into(), val.into());
        self
    }

    pub fn socket_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.socket_path = Some(path.into());
        self
    }

    pub fn graceful_shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.graceful_shutdown_timeout = timeout;
        self
    }

    pub fn kill_on_drop(mut self, kill: bool) -> Self {
        self.kill_on_drop = kill;
        self
    }

    fn build_command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        if let Some(dir) = &self.current_dir {
            cmd.current_dir(dir);
        }
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        if let Some(sock) = &self.socket_path {
            cmd.env("PHOTON_CHILD_SOCKET", sock);
        }
        cmd
    }
}

/// Handle to a spawned child process (socket-based or fire-and-observe).
pub struct ChildHandle {
    child: Child,
    socket_path: Option<PathBuf>,
    graceful_shutdown_timeout: Duration,
    kill_on_drop: bool,
    reaped: bool,
}

impl ChildHandle {
    pub fn spawn(spec: ChildSpec) -> io::Result<Self> {
        let mut cmd = spec.build_command();
        cmd.stdin(Stdio::null());
        let child = cmd.spawn()?;
        Ok(Self {
            child,
            socket_path: spec.socket_path,
            graceful_shutdown_timeout: spec.graceful_shutdown_timeout,
            kill_on_drop: spec.kill_on_drop,
            reaped: false,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.reaped {
            return Ok(None);
        }
        let res = self.child.try_wait()?;
        if res.is_some() {
            self.reaped = true;
        }
        Ok(res)
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.try_wait(), Ok(None)) && !self.reaped
    }

    /// Wait until `socket_path` accepts connections, failing fast if the child exits early.
    pub fn wait_socket_ready(&mut self, timeout: Duration) -> io::Result<()> {
        let Some(sock) = self.socket_path.clone() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ChildHandle has no socket_path configured",
            ));
        };
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    format!("child exited ({status}) before binding {}", sock.display()),
                ));
            }
            if is_socket_alive(&sock) {
                return Ok(());
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "timed out waiting for child socket {} after {timeout:?}",
                        sock.display()
                    ),
                ));
            }
            std::thread::sleep(rem.min(Duration::from_millis(20)));
        }
    }

    /// Gracefully signal (`SIGTERM` on Unix) and wait up to `graceful_shutdown_timeout`,
    /// escalating to `SIGKILL` if the child does not exit in time.
    pub fn terminate(&mut self, graceful_timeout: Duration) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.try_wait()? {
            return Ok(Some(status));
        }
        if self.reaped {
            return Ok(None);
        }

        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            let _ = unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }

        let deadline = Instant::now() + graceful_timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(Some(status));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            std::thread::sleep(rem.min(Duration::from_millis(20)));
        }

        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(Some(status))
    }
}

impl Drop for ChildHandle {
    fn drop(&mut self) {
        if self.kill_on_drop && !self.reaped {
            let _ = self.terminate(self.graceful_shutdown_timeout);
        }
    }
}

/// Bounded NDJSON request/response pipe over a child's `stdin`/`stdout`.
pub struct StdioChildPipe {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    graceful_shutdown_timeout: Duration,
    reaped: bool,
}

impl StdioChildPipe {
    pub fn spawn(spec: ChildSpec) -> io::Result<Self> {
        let mut cmd = spec.build_command();
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "missing child stdin handle")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "missing child stdout handle")
        })?;
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
            graceful_shutdown_timeout: spec.graceful_shutdown_timeout,
            reaped: false,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn send_json<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "child stdin already closed",
            ));
        };
        let encoded = serde_json::to_string(msg)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if encoded.len() > MAX_STDIO_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "outgoing NDJSON frame ({} bytes) exceeds limit ({MAX_STDIO_FRAME_BYTES})",
                    encoded.len()
                ),
            ));
        }
        stdin.write_all(encoded.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    /// Read one bounded NDJSON line from child stdout. Returns `Ok(None)` on clean EOF.
    pub fn recv_json<R: DeserializeOwned>(&mut self) -> io::Result<Option<R>> {
        let mut buf = Vec::new();
        loop {
            let available = self.stdout.fill_buf()?;
            if available.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                if buf.len() + pos > MAX_STDIO_FRAME_BYTES {
                    self.stdout.consume(pos + 1);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "incoming child NDJSON frame exceeds limit",
                    ));
                }
                buf.extend_from_slice(&available[..pos]);
                self.stdout.consume(pos + 1);
                break;
            }
            let chunk_len = available.len();
            if buf.len() + chunk_len > MAX_STDIO_FRAME_BYTES {
                self.stdout.consume(chunk_len);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incoming child NDJSON frame exceeds limit",
                ));
            }
            buf.extend_from_slice(available);
            self.stdout.consume(chunk_len);
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        let parsed = serde_json::from_slice(&buf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Some(parsed))
    }

    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.reaped {
            return Ok(None);
        }
        let res = self.child.try_wait()?;
        if res.is_some() {
            self.reaped = true;
        }
        Ok(res)
    }

    pub fn terminate(&mut self) -> io::Result<Option<ExitStatus>> {
        self.close_stdin();
        if let Some(status) = self.try_wait()? {
            return Ok(Some(status));
        }
        if self.reaped {
            return Ok(None);
        }
        let deadline = Instant::now() + self.graceful_shutdown_timeout;
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(Some(status));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            std::thread::sleep(rem.min(Duration::from_millis(15)));
        }
        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(Some(status))
    }
}

impl Drop for StdioChildPipe {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.terminate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct PingMsg {
        seq: u32,
        text: String,
    }

    #[cfg(unix)]
    #[test]
    fn stdio_child_pipe_exchanges_bounded_ndjson_and_terminates() {
        let mut pipe = StdioChildPipe::spawn(ChildSpec::new("cat")).expect("spawn cat");
        let sent = PingMsg {
            seq: 1,
            text: "hello-child".to_owned(),
        };
        pipe.send_json(&sent).unwrap();
        let got: PingMsg = pipe.recv_json().unwrap().expect("json line");
        assert_eq!(got, sent);

        pipe.close_stdin();
        assert_eq!(pipe.recv_json::<PingMsg>().unwrap(), None);
        let status = pipe.terminate().unwrap().expect("exit status");
        assert!(status.success());
    }

    #[cfg(unix)]
    #[test]
    fn child_handle_detects_early_exit_before_socket_ready() {
        let sock =
            std::env::temp_dir().join(format!("fw-child-missing-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let mut child = ChildHandle::spawn(
            ChildSpec::new("sh")
                .args(["-c", "exit 7"])
                .socket_path(&sock),
        )
        .expect("spawn sh");
        let err = child
            .wait_socket_ready(Duration::from_secs(2))
            .expect_err("early exit must fail fast");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }
}
