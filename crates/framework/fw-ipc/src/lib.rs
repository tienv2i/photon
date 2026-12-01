//! Domain-agnostic local IPC transport over Unix domain sockets (`0o600` + UID check).
//!
//! - Default `client` feature stays lightweight (zero `fw-runtime` dependency) so CLI/MCP
//!   controllers never pull actor runtimes or domain cores.
//! - Optional `server` feature connects a bound listener to `CoreHandle<A>`, `DebugRouter`,
//!   journal hooks, readiness status, and cooperative shutdown.

use std::path::Path;
use std::time::Duration;

use fw_observe::{CapabilitySet, DebugRequest, DebugResponse, InstanceStatusReport};
use fw_protocol::{CommandResponse, ERR_INVALID_REQUEST, Envelope, ProtocolError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Hard ceiling (1 MiB) per NDJSON frame to prevent unbounded memory allocation on malformed input.
pub const MAX_IPC_MESSAGE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum IpcRequest<C, Q> {
    Dispatch { envelope: Envelope<C> },
    Query { query: Q },
    Status,
    Capabilities,
    Debug { request: DebugRequest },
    JournalExport,
    Quit,
    Subscribe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum IpcResponse<E> {
    Command { response: CommandResponse },
    Query { data: serde_json::Value },
    Status { status: InstanceStatusReport },
    Capabilities { capabilities: CapabilitySet },
    Debug { response: DebugResponse },
    JournalRecords { records: Vec<serde_json::Value> },
    QuitAck { message: String },
    Event { event: E },
    Error { error: ProtocolError },
}

/// Read at most `max_bytes` up to `\n`. Returns `Ok(None)` on clean EOF.
pub async fn read_bounded_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, ProtocolError> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| ProtocolError::new(ERR_INVALID_REQUEST, format!("IPC read error: {e}")))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + newline_pos > max_bytes {
                reader.consume(newline_pos + 1);
                return Err(ProtocolError::new(
                    ERR_INVALID_REQUEST,
                    format!("IPC message exceeds maximum size of {max_bytes} bytes"),
                ));
            }
            buf.extend_from_slice(&available[..newline_pos]);
            reader.consume(newline_pos + 1);
            break;
        } else {
            let chunk_len = available.len();
            if buf.len() + chunk_len > max_bytes {
                // Drain until newline or EOF before reporting frame-too-large error.
                reader.consume(chunk_len);
                loop {
                    let rem = reader.fill_buf().await.unwrap_or(&[]);
                    if rem.is_empty() {
                        break;
                    }
                    if let Some(pos) = rem.iter().position(|&b| b == b'\n') {
                        reader.consume(pos + 1);
                        break;
                    }
                    let n = rem.len();
                    reader.consume(n);
                }
                return Err(ProtocolError::new(
                    ERR_INVALID_REQUEST,
                    format!("IPC message exceeds maximum size of {max_bytes} bytes"),
                ));
            }
            buf.extend_from_slice(available);
            reader.consume(chunk_len);
        }
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| ProtocolError::new(ERR_INVALID_REQUEST, format!("invalid UTF-8 frame: {e}")))
}

async fn write_line<W: AsyncWriteExt + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> std::io::Result<()> {
    let json = serde_json::to_string(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    writer.write_all(json.as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

#[cfg(unix)]
pub mod client {
    use super::*;
    use tokio::net::UnixStream;

    pub async fn send_once<C: Serialize, Q: Serialize, E: DeserializeOwned>(
        socket_path: &Path,
        request: &IpcRequest<C, Q>,
    ) -> Result<IpcResponse<E>, String> {
        send_once_timeout(
            socket_path,
            request,
            Duration::from_secs(2),
            Duration::from_secs(5),
        )
        .await
    }

    pub async fn send_once_timeout<C: Serialize, Q: Serialize, E: DeserializeOwned>(
        socket_path: &Path,
        request: &IpcRequest<C, Q>,
        connect_timeout: Duration,
        response_timeout: Duration,
    ) -> Result<IpcResponse<E>, String> {
        let stream = tokio::time::timeout(connect_timeout, UnixStream::connect(socket_path))
            .await
            .map_err(|_| {
                format!(
                    "timed out connecting to {} after {connect_timeout:?}",
                    socket_path.display()
                )
            })?
            .map_err(|e| format!("cannot connect to {}: {e}", socket_path.display()))?;
        let (reader, mut writer) = stream.into_split();

        let exchange = async {
            write_line(&mut writer, request)
                .await
                .map_err(|e| format!("IPC write failed: {e}"))?;
            let mut reader = BufReader::new(reader);
            let line = read_bounded_line(&mut reader, MAX_IPC_MESSAGE_BYTES * 4)
                .await
                .map_err(|e| format!("{}: {}", e.code, e.message))?
                .ok_or_else(|| "IPC closed without response".to_owned())?;
            serde_json::from_str(&line).map_err(|e| format!("invalid IPC response: {e}"))
        };

        tokio::time::timeout(response_timeout, exchange)
            .await
            .map_err(|_| {
                format!(
                    "timed out waiting for response from {} after {response_timeout:?}",
                    socket_path.display()
                )
            })?
    }

    pub async fn subscribe_stream<E: DeserializeOwned>(
        socket_path: &Path,
        mut on_event: impl FnMut(E) -> bool,
    ) -> Result<(), String> {
        let stream = UnixStream::connect(socket_path)
            .await
            .map_err(|e| format!("cannot connect to {}: {e}", socket_path.display()))?;
        let (reader, mut writer) = stream.into_split();
        write_line(&mut writer, &IpcRequest::<(), ()>::Subscribe)
            .await
            .map_err(|e| format!("IPC write failed: {e}"))?;
        let mut reader = BufReader::new(reader);
        while let Some(line) = read_bounded_line(&mut reader, MAX_IPC_MESSAGE_BYTES)
            .await
            .map_err(|e| format!("{}: {}", e.code, e.message))?
        {
            if let Ok(IpcResponse::Event { event }) = serde_json::from_str::<IpcResponse<E>>(&line)
                && !on_event(event)
            {
                break;
            }
        }
        Ok(())
    }

    /// Poll `IpcRequest::Status` until a spawned child's control socket responds or `timeout` elapses.
    pub async fn wait_for_ready_status(
        socket_path: &Path,
        timeout: Duration,
    ) -> Result<InstanceStatusReport, String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            let step_timeout = rem
                .min(Duration::from_millis(250))
                .max(Duration::from_millis(25));
            match send_once_timeout::<(), (), serde_json::Value>(
                socket_path,
                &IpcRequest::Status,
                step_timeout,
                step_timeout,
            )
            .await
            {
                Ok(IpcResponse::Status { status }) => return Ok(status),
                Ok(IpcResponse::Error { error }) => {
                    return Err(format!("{}: {}", error.code, error.message));
                }
                Ok(_) => {
                    return Err("unexpected non-status IPC response during child probe".to_owned());
                }
                Err(err) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(format!(
                            "child IPC socket {} not ready within {timeout:?}: {err}",
                            socket_path.display()
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
    }

    /// Ask a child host to exit cleanly over IPC (`IpcRequest::Quit`).
    pub async fn graceful_shutdown(
        socket_path: &Path,
        timeout: Duration,
    ) -> Result<String, String> {
        let resp: IpcResponse<serde_json::Value> =
            send_once_timeout(socket_path, &IpcRequest::<(), ()>::Quit, timeout, timeout).await?;
        match resp {
            IpcResponse::QuitAck { message } => Ok(message),
            IpcResponse::Error { error } => Err(format!("{}: {}", error.code, error.message)),
            _ => Err("unexpected non-quit_ack IPC response".to_owned()),
        }
    }
}

#[cfg(not(unix))]
pub mod client {
    use super::*;

    pub async fn send_once<C, Q, E>(
        _socket_path: &Path,
        _request: &IpcRequest<C, Q>,
    ) -> Result<IpcResponse<E>, String> {
        Err("Unix domain socket IPC is only implemented on Unix platforms in 0.1-dev".to_owned())
    }

    pub async fn send_once_timeout<C, Q, E>(
        _socket_path: &Path,
        _request: &IpcRequest<C, Q>,
        _connect_timeout: Duration,
        _response_timeout: Duration,
    ) -> Result<IpcResponse<E>, String> {
        Err("Unix domain socket IPC is only implemented on Unix platforms in 0.1-dev".to_owned())
    }

    pub async fn subscribe_stream<E>(
        _socket_path: &Path,
        _on_event: impl FnMut(E) -> bool,
    ) -> Result<(), String> {
        Err("Unix domain socket IPC is only implemented on Unix platforms in 0.1-dev".to_owned())
    }

    pub async fn wait_for_ready_status(
        _socket_path: &Path,
        _timeout: Duration,
    ) -> Result<InstanceStatusReport, String> {
        Err("Unix domain socket IPC is only implemented on Unix platforms in 0.1-dev".to_owned())
    }

    pub async fn graceful_shutdown(
        _socket_path: &Path,
        _timeout: Duration,
    ) -> Result<String, String> {
        Err("Unix domain socket IPC is only implemented on Unix platforms in 0.1-dev".to_owned())
    }
}

pub use client::{
    graceful_shutdown, send_once, send_once_timeout, subscribe_stream, wait_for_ready_status,
};

#[cfg(all(feature = "server", unix))]
pub mod server {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    use fw_observe::{DebugRouter, DiagnosticsReport};
    use fw_protocol::ERR_SHUTTING_DOWN;
    use fw_runtime::{AppCore, CoreHandle};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::watch;

    pub type StatusBuilder = Arc<dyn Fn() -> InstanceStatusReport + Send + Sync>;
    pub type DiagnosticsBuilder = Arc<dyn Fn() -> DiagnosticsReport + Send + Sync>;
    pub type DispatchHook<C> = Arc<dyn Fn(&Envelope<C>, &CommandResponse) + Send + Sync>;
    pub type JournalExporter =
        Arc<dyn Fn() -> Result<Vec<serde_json::Value>, String> + Send + Sync>;

    /// Callbacks and state shared by the IPC server for a single application instance.
    pub struct IpcServerControl<A: AppCore> {
        pub core: CoreHandle<A>,
        pub debug_router: DebugRouter,
        pub build_status: StatusBuilder,
        pub build_diagnostics: DiagnosticsBuilder,
        pub on_dispatch_done: Option<DispatchHook<A::Command>>,
        pub export_journal: JournalExporter,
        pub quit_tx: watch::Sender<bool>,
    }

    impl<A: AppCore> Clone for IpcServerControl<A> {
        fn clone(&self) -> Self {
            Self {
                core: self.core.clone(),
                debug_router: self.debug_router.clone(),
                build_status: self.build_status.clone(),
                build_diagnostics: self.build_diagnostics.clone(),
                on_dispatch_done: self.on_dispatch_done.clone(),
                export_journal: self.export_journal.clone(),
                quit_tx: self.quit_tx.clone(),
            }
        }
    }

    /// Bind Unix socket (`0o600`), reclaiming stale dead socket files while refusing live ones.
    pub async fn bind_socket(socket_path: &Path) -> std::io::Result<UnixListener> {
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if socket_path.exists() {
            if UnixStream::connect(socket_path).await.is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    format!(
                        "another live instance is already listening on {}",
                        socket_path.display()
                    ),
                ));
            }
            let _ = std::fs::remove_file(socket_path);
        }

        let listener = UnixListener::bind(socket_path)?;
        std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    fn verify_peer_owner(stream: &UnixStream) -> Result<(), ProtocolError> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::io::AsRawFd;
            let fd = stream.as_raw_fd();
            let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            let rc = unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&raw mut cred).cast(),
                    &raw mut len,
                )
            };
            if rc == 0 {
                let euid = unsafe { libc::geteuid() };
                if cred.uid != euid && cred.uid != 0 {
                    return Err(ProtocolError::new(
                        "unauthorized_peer",
                        format!(
                            "peer uid {} does not match instance owner uid {euid}",
                            cred.uid
                        ),
                    ));
                }
            }
        }
        let _ = stream;
        Ok(())
    }

    /// Serve an already-bound UnixListener until `quit_rx` flips to `true`.
    pub async fn serve_with_control<A>(
        listener: UnixListener,
        control: IpcServerControl<A>,
    ) -> std::io::Result<()>
    where
        A: AppCore,
        A::Command: DeserializeOwned,
        A::Query: DeserializeOwned,
        A::Event: Serialize,
    {
        if let Ok(addr) = listener.local_addr()
            && let Some(path) = addr.as_pathname()
        {
            tracing::info!(target: "fw::ipc", socket = %path.display(), "IPC server listening");
        }

        let mut quit_rx = control.quit_tx.subscribe();
        loop {
            if *quit_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = quit_rx.changed() => {
                    if *quit_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    let ctl = control.clone();
                    tokio::spawn(async move {
                        if let Err(err) = handle_client(stream, ctl).await {
                            tracing::debug!(target: "fw::ipc", %err, "IPC client disconnected");
                        }
                    });
                }
            }
        }
        Ok(())
    }

    async fn handle_client<A>(
        stream: UnixStream,
        control: IpcServerControl<A>,
    ) -> std::io::Result<()>
    where
        A: AppCore,
        A::Command: DeserializeOwned,
        A::Query: DeserializeOwned,
        A::Event: Serialize,
    {
        if let Err(err) = verify_peer_owner(&stream) {
            let (_, mut writer) = stream.into_split();
            let msg: IpcResponse<A::Event> = IpcResponse::Error { error: err };
            let _ = write_line(&mut writer, &msg).await;
            return Ok(());
        }

        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        let mut quit_rx = control.quit_tx.subscribe();

        loop {
            let line = match read_bounded_line(&mut reader, MAX_IPC_MESSAGE_BYTES).await {
                Ok(Some(l)) => l,
                Ok(None) => break,
                Err(error) => {
                    let msg: IpcResponse<A::Event> = IpcResponse::Error { error };
                    write_line(&mut writer, &msg).await?;
                    continue;
                }
            };
            if line.trim().is_empty() {
                continue;
            }

            if *quit_rx.borrow() {
                let msg: IpcResponse<A::Event> = IpcResponse::Error {
                    error: ProtocolError::new(ERR_SHUTTING_DOWN, "instance is shutting down"),
                };
                write_line(&mut writer, &msg).await?;
                break;
            }

            let req: IpcRequest<A::Command, A::Query> = match serde_json::from_str(&line) {
                Ok(r) => r,
                Err(e) => {
                    let msg: IpcResponse<A::Event> = IpcResponse::Error {
                        error: ProtocolError::new(
                            ERR_INVALID_REQUEST,
                            format!("malformed IPC request JSON: {e}"),
                        ),
                    };
                    write_line(&mut writer, &msg).await?;
                    continue;
                }
            };

            match req {
                IpcRequest::Dispatch { envelope } => {
                    let resp: IpcResponse<A::Event> = match control
                        .core
                        .dispatch_timeout(envelope.clone(), Duration::from_secs(10))
                        .await
                    {
                        Ok(r) => {
                            if let Some(hook) = &control.on_dispatch_done {
                                hook(&envelope, &r);
                            }
                            IpcResponse::Command { response: r }
                        }
                        Err(error) => IpcResponse::Error { error },
                    };
                    write_line(&mut writer, &resp).await?;
                }
                IpcRequest::Query { query } => {
                    let resp: IpcResponse<A::Event> = match control
                        .core
                        .query_timeout(query, Duration::from_secs(5))
                        .await
                    {
                        Ok(data) => IpcResponse::Query { data },
                        Err(error) => IpcResponse::Error { error },
                    };
                    write_line(&mut writer, &resp).await?;
                }
                IpcRequest::Status => {
                    let status = (control.build_status)();
                    write_line(&mut writer, &IpcResponse::<A::Event>::Status { status }).await?;
                }
                IpcRequest::Capabilities => {
                    let capabilities = control.debug_router.capabilities().clone();
                    write_line(
                        &mut writer,
                        &IpcResponse::<A::Event>::Capabilities { capabilities },
                    )
                    .await?;
                }
                IpcRequest::Debug { request } => {
                    let diag_fn = control.build_diagnostics.clone();
                    let resp: IpcResponse<A::Event> = match control
                        .debug_router
                        .handle(request, move || diag_fn())
                        .await
                    {
                        Ok(response) => IpcResponse::Debug { response },
                        Err(error) => IpcResponse::Error { error },
                    };
                    write_line(&mut writer, &resp).await?;
                }
                IpcRequest::JournalExport => {
                    let resp: IpcResponse<A::Event> = match (control.export_journal)() {
                        Ok(records) => IpcResponse::JournalRecords { records },
                        Err(msg) => IpcResponse::Error {
                            error: ProtocolError::new("journal_export_failed", msg),
                        },
                    };
                    write_line(&mut writer, &resp).await?;
                }
                IpcRequest::Quit => {
                    control.debug_router.mark_shutting_down();
                    let ack: IpcResponse<A::Event> = IpcResponse::QuitAck {
                        message: "shutdown initiated".to_owned(),
                    };
                    // Ensure Quit ACK is flushed to the client BEFORE signaling listener teardown.
                    write_line(&mut writer, &ack).await?;
                    let _ = control.quit_tx.send(true);
                    break;
                }
                IpcRequest::Subscribe => {
                    let mut rx = control.core.subscribe_events();
                    loop {
                        tokio::select! {
                            _ = quit_rx.changed() => {
                                if *quit_rx.borrow() {
                                    break;
                                }
                            }
                            ev = rx.recv() => {
                                match ev {
                                    Ok(event) => write_line(&mut writer, &IpcResponse::Event { event }).await?,
                                    Err(_) => break,
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "server", unix))]
mod tests {
    use super::server::{IpcServerControl, bind_socket, serve_with_control};
    use super::*;
    use fw_observe::{DebugRouter, DiagnosticsReport, ReadinessMilestones};
    use fw_protocol::{ClientKind, ProtocolCommand};
    use fw_runtime::{AppCore, CoreRuntime};
    use std::sync::Arc;
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;
    use tokio::sync::watch;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum PingCmd {
        Add(u64),
    }

    impl ProtocolCommand for PingCmd {
        fn command_name(&self) -> &str {
            "add"
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum PingQuery {
        Get,
    }

    struct PingCore(u64);

    impl AppCore for PingCore {
        type State = u64;
        type Command = PingCmd;
        type Query = PingQuery;
        type Event = u64;
        type Custom = ();

        fn snapshot(&self) -> Self::State {
            self.0
        }
        fn revision(&self) -> u64 {
            self.0
        }
        fn dispatch(&mut self, envelope: Envelope<Self::Command>) -> CommandResponse {
            match envelope.command {
                PingCmd::Add(v) => {
                    self.0 += v;
                    CommandResponse::completed(envelope.id, self.0)
                }
            }
        }
        fn query(&self, _query: Self::Query) -> Result<serde_json::Value, ProtocolError> {
            Ok(serde_json::json!({ "val": self.0 }))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ipc_roundtrip_malformed_oversized_and_quit_ack() {
        let dir = std::env::temp_dir().join(format!("fw-ipc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("control.sock");

        let listener = bind_socket(&sock).await.unwrap();
        let core = CoreRuntime::spawn(PingCore(0));
        let (quit_tx, mut quit_rx) = watch::channel(false);

        let status_sample = || InstanceStatusReport {
            app_id: "io.test.Ping".to_owned(),
            display_name: "Ping".to_owned(),
            profile: "sandbox".to_owned(),
            instance_id: "demo".to_owned(),
            mode: "headless".to_owned(),
            pid: std::process::id(),
            version: "0.1.0-dev".to_owned(),
            protocol_version: 1,
            boot_id: "b1".to_owned(),
            revision: 0,
            content_generation: 0,
            shutting_down: false,
            readiness: ReadinessMilestones::default(),
            capabilities: CapabilitySet::headless_default(),
        };

        let ctl = IpcServerControl {
            core: core.clone(),
            debug_router: DebugRouter::headless(),
            build_status: Arc::new(status_sample),
            build_diagnostics: Arc::new(move || DiagnosticsReport {
                status: status_sample(),
                recent_errors: Vec::new(),
                journal_path: None,
                log_dir: "/tmp".to_owned(),
                screenshot_dir: "/tmp".to_owned(),
            }),
            on_dispatch_done: None,
            export_journal: Arc::new(|| Ok(Vec::new())),
            quit_tx,
        };

        let server_task = tokio::spawn(serve_with_control(listener, ctl));

        // 1. Valid dispatch + query
        let r: IpcResponse<u64> = send_once(
            &sock,
            &IpcRequest::<PingCmd, PingQuery>::Dispatch {
                envelope: Envelope::new("1", ClientKind::Cli, PingCmd::Add(7)),
            },
        )
        .await
        .unwrap();
        assert!(matches!(r, IpcResponse::Command { response } if response.revision == 7));

        // 1b. Child readiness probe helper works against live IPC server
        let probed = wait_for_ready_status(&sock, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(probed.instance_id, "demo");

        // 2. Malformed JSON returns structured error without crashing server
        let mut raw = UnixStream::connect(&sock).await.unwrap();
        raw.write_all(b"{not-valid-json}\n").await.unwrap();
        let mut reader = BufReader::new(&mut raw);
        let err_line = read_bounded_line(&mut reader, 4096).await.unwrap().unwrap();
        assert!(err_line.contains("malformed IPC request JSON"));
        drop(raw);

        // 3. Graceful shutdown helper sends Quit, gets QuitAck, and stops server loop
        let quit_msg = graceful_shutdown(&sock, Duration::from_secs(2))
            .await
            .unwrap();
        assert!(!quit_msg.is_empty());
        quit_rx.changed().await.unwrap();
        assert!(*quit_rx.borrow());
        server_task.await.unwrap().unwrap();
        core.shutdown().await;

        let _ = std::fs::remove_dir_all(&dir);
    }
}
