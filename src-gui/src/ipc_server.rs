// SPDX-License-Identifier: GPL-2.0-or-later

use crate::cli::ControlEndpoint;
use crate::emulator::RemoteBridge;
use anyhow::{Context, Result};
use qutebee_debug::ipc_protocol::{
    encode_hello_response, read_frame, write_frame, IpcFrame, IPC_ERR_INVALID_ARG,
    IPC_ERR_INVALID_STATE, OP_GET_CONTROL_STATE, OP_HELLO, OP_PING, OP_SHUTDOWN, OP_WAIT_FOR_PAUSE,
};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const IPC_THREAD_NAME: &str = "qutebee-ipc";

pub struct IpcServerHandle {
    pub endpoint_url: String,
    shutdown: Arc<AtomicBool>,
    cleanup_socket: Option<PathBuf>,
    thread: Option<JoinHandle<()>>,
}

impl IpcServerHandle {
    pub fn start(
        endpoint: ControlEndpoint,
        explicit_token: Option<String>,
        bridge: RemoteBridge,
    ) -> Result<Self> {
        let shutdown = Arc::new(AtomicBool::new(false));
        match endpoint {
            ControlEndpoint::TcpPort(port) => {
                let token = explicit_token.unwrap_or_else(generate_auth_token);
                let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
                let listener = TcpListener::bind(addr)
                    .with_context(|| format!("Failed to bind IPC TCP listener on {addr}"))?;
                let actual_addr = listener.local_addr()?;
                listener.set_nonblocking(true)?;
                let endpoint_url = format!("tcp://127.0.0.1:{}", actual_addr.port());

                bridge.set_ipc_endpoint(Some(endpoint_url.clone()));
                emit_ready_line(&endpoint_url, &token);

                let shutdown_clone = Arc::clone(&shutdown);
                let thread = thread::Builder::new()
                    .name(IPC_THREAD_NAME.to_string())
                    .spawn(move || {
                        run_accept_loop(
                            "TCP",
                            move || {
                                let (stream, peer) = listener.accept()?;
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_nodelay(true);
                                let _ = stream.set_read_timeout(Some(CLIENT_READ_TIMEOUT));
                                Ok((stream, peer.to_string()))
                            },
                            token,
                            bridge,
                            shutdown_clone,
                        );
                    })?;

                Ok(Self {
                    endpoint_url,
                    shutdown,
                    cleanup_socket: None,
                    thread: Some(thread),
                })
            }
            ControlEndpoint::UnixSocket(path) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    use std::os::unix::net::UnixListener;

                    if path.exists() {
                        let _ = std::fs::remove_file(&path);
                    }
                    if let Some(parent) = path.parent() {
                        if !parent.as_os_str().is_empty() {
                            std::fs::create_dir_all(parent)?;
                        }
                    }
                    let listener = UnixListener::bind(&path).with_context(|| {
                        format!("Failed to bind IPC Unix socket at {}", path.display())
                    })?;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                    listener.set_nonblocking(true)?;

                    let token = explicit_token.unwrap_or_default();
                    let endpoint_url = format!("unix://{}", path.display());
                    bridge.set_ipc_endpoint(Some(endpoint_url.clone()));
                    emit_ready_line(&endpoint_url, &token);

                    let shutdown_clone = Arc::clone(&shutdown);
                    let thread = thread::Builder::new()
                        .name(IPC_THREAD_NAME.to_string())
                        .spawn(move || {
                            run_accept_loop(
                                "Unix",
                                move || {
                                    let (stream, _peer) = listener.accept()?;
                                    let _ = stream.set_nonblocking(false);
                                    let _ = stream.set_read_timeout(Some(CLIENT_READ_TIMEOUT));
                                    Ok((stream, "unix".to_string()))
                                },
                                token,
                                bridge,
                                shutdown_clone,
                            );
                        })?;

                    Ok(Self {
                        endpoint_url,
                        shutdown,
                        cleanup_socket: Some(path),
                        thread: Some(thread),
                    })
                }
                #[cfg(not(unix))]
                {
                    let _ = (path, explicit_token, bridge, shutdown);
                    anyhow::bail!("--control-socket is only supported on Unix (use --control-port on Windows)");
                }
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        if let Some(path) = self.cleanup_socket.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn emit_ready_line(endpoint_url: &str, token: &str) {
    println!("QUTEBEE_IPC_READY endpoint={endpoint_url} token={token}");
    let _ = io::stdout().flush();
    log::info!("Local IPC control listening on {endpoint_url}");
}

fn generate_auth_token() -> String {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(&mut bytes).is_ok() {
                return hex_lower(&bytes);
            }
        }
    }
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u128(now_ns);
    h1.write_u32(std::process::id());
    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(h1.finish());
    h2.write_u128(now_ns.rotate_left(37));
    bytes[0..8].copy_from_slice(&h1.finish().to_le_bytes());
    bytes[8..16].copy_from_slice(&h2.finish().to_le_bytes());
    hex_lower(&bytes)
}

fn hex_lower(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0F) as usize] as char);
    }
    out
}

const CLIENT_READ_TIMEOUT: Duration = Duration::from_millis(250);
const ACCEPT_POLL_SLEEP: Duration = Duration::from_millis(25);
const ACCEPT_ERROR_SLEEP: Duration = Duration::from_millis(50);

fn run_accept_loop<S, A>(
    label: &str,
    mut accept_next: A,
    expected_token: String,
    bridge: RemoteBridge,
    shutdown: Arc<AtomicBool>,
) where
    S: Read + Write,
    A: FnMut() -> io::Result<(S, String)>,
{
    while !shutdown.load(Ordering::Acquire) {
        match accept_next() {
            Ok((stream, peer_desc)) => {
                log::info!("IPC {label} client connected ({peer_desc})");
                handle_client_stream(stream, &expected_token, &bridge, &shutdown);
                log::info!("IPC {label} client disconnected ({peer_desc})");
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_SLEEP);
            }
            Err(err) => {
                log::warn!("IPC {label} accept error: {err}");
                thread::sleep(ACCEPT_ERROR_SLEEP);
            }
        }
    }
}

fn handle_client_stream<S: Read + Write>(
    mut stream: S,
    expected_token: &str,
    bridge: &RemoteBridge,
    shutdown: &Arc<AtomicBool>,
) {
    let mut authenticated = false;
    bridge.set_client_connected(true);

    while !shutdown.load(Ordering::Acquire) {
        let req = match read_frame(&mut stream) {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(err)
                if err.kind() == io::ErrorKind::TimedOut
                    || err.kind() == io::ErrorKind::WouldBlock =>
            {
                continue;
            }
            Err(err) => {
                log::debug!("IPC stream read ended: {err}");
                break;
            }
        };

        if !authenticated {
            if req.opcode != OP_HELLO {
                let _ = write_frame(
                    &mut stream,
                    &IpcFrame::err(
                        req.opcode,
                        IPC_ERR_INVALID_STATE,
                        "Client must send OP_HELLO handshake first",
                    ),
                );
                break;
            }
            let client_token = String::from_utf8_lossy(&req.payload);
            if !expected_token.is_empty() && client_token.as_ref() != expected_token {
                let _ = write_frame(
                    &mut stream,
                    &IpcFrame::err(
                        OP_HELLO,
                        IPC_ERR_INVALID_ARG,
                        "Invalid IPC authentication token",
                    ),
                );
                break;
            }
            authenticated = true;
            if write_frame(
                &mut stream,
                &IpcFrame::ok(OP_HELLO, encode_hello_response()),
            )
            .is_err()
            {
                break;
            }
            continue;
        }

        let resp = match req.opcode {
            OP_HELLO => IpcFrame::ok(OP_HELLO, encode_hello_response()),
            OP_PING | OP_GET_CONTROL_STATE => {
                IpcFrame::ok(req.opcode, bridge.control_state().encode())
            }
            OP_WAIT_FOR_PAUSE => {
                if req.payload.len() < 4 {
                    IpcFrame::err(
                        OP_WAIT_FOR_PAUSE,
                        IPC_ERR_INVALID_ARG,
                        "Missing timeout_ms (u32) payload",
                    )
                } else {
                    let timeout_ms = u32::from_le_bytes([
                        req.payload[0],
                        req.payload[1],
                        req.payload[2],
                        req.payload[3],
                    ]);
                    let (reached, state) = bridge
                        .wait_for_pause(Duration::from_millis(u64::from(timeout_ms)), shutdown);
                    let mut out = Vec::with_capacity(
                        1 + qutebee_debug::ipc_protocol::IpcControlState::WIRE_SIZE,
                    );
                    out.push(u8::from(reached));
                    out.extend_from_slice(&state.encode());
                    IpcFrame::ok(OP_WAIT_FOR_PAUSE, out)
                }
            }
            OP_SHUTDOWN => {
                let _ = write_frame(&mut stream, &IpcFrame::ok(OP_SHUTDOWN, Vec::new()));
                bridge.request_remote_shutdown();
                break;
            }
            _ => bridge.execute_ipc_request(req),
        };

        if write_frame(&mut stream, &resp).is_err() {
            break;
        }
    }

    bridge.set_client_connected(false);
}
