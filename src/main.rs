mod exec;
mod model;
mod runner;
mod schedule;
mod server;
mod store;
#[cfg(test)]
mod tests;

use crate::server::{app_router, AppState};
use crate::store::{Plan, VERSION};
use axum::serve::Listener;
use std::io;
use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, UnixListener, UnixStream};

const GATEWAY_UNITS: [&str; 2] = ["trim_open_gateway.service", "trim_http_cgi.service"];

fn usage() -> ! {
    eprintln!(
        "fn-app-scheduler {VERSION}\n\
         Usage:\n  \
         scheduler-server --socket <app.sock> --db <plan.sqlite3>\n  \
         scheduler-server --listen <127.0.0.1:8787> --db <plan.sqlite3>   (local development only)"
    );
    std::process::exit(2);
}

struct GatewayListener {
    inner: UnixListener,
}

struct PeerInfo {
    pid: i32,
    uid: u32,
}

fn peer_info(stream: &UnixStream) -> Option<PeerInfo> {
    let fd = stream.as_raw_fd();
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut libc::ucred as *mut libc::c_void,
            &mut length,
        )
    };
    if result != 0 {
        return None;
    }
    Some(PeerInfo {
        pid: credentials.pid,
        uid: credentials.uid,
    })
}

fn cgroup_allows(pid: i32) -> bool {
    let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
        return false;
    };
    for line in text.lines() {
        let path = line.split(':').next_back().unwrap_or("");
        if path.starts_with("/system.slice/")
            && GATEWAY_UNITS
                .iter()
                .any(|unit| path.split('/').any(|part| part == *unit))
        {
            return true;
        }
    }
    false
}

/// The Unix socket is intentionally world-connectable (0666) so the fnOS
/// gateway can reach it. Only root or the gateway's own cgroup may proceed.
fn peer_allowed(stream: &UnixStream) -> bool {
    match peer_info(stream) {
        Some(peer) => peer.uid == 0 || cgroup_allows(peer.pid),
        None => false,
    }
}

impl Listener for GatewayListener {
    type Io = UnixStream;
    type Addr = tokio::net::unix::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.inner.accept().await {
                Ok((stream, address)) => {
                    if peer_allowed(&stream) {
                        return (stream, address);
                    }
                    drop(stream);
                }
                Err(error) => {
                    eprintln!("unix accept error: {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

fn spawn_background(plan: Arc<Plan>) {
    tokio::spawn(runner::ticker(plan.clone()));
    tokio::spawn(runner::worker(plan.clone()));
    tokio::spawn(runner::boot_recovery(plan));
}

async fn run_socket(socket: PathBuf, db: PathBuf) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 {
        return Err("定时启停必须使用飞牛分配的普通应用账号运行".to_string());
    }
    let plan = Arc::new(Plan::open(&db)?);
    if socket.exists() {
        std::fs::remove_file(&socket)
            .map_err(|error| format!("无法清理旧的网关套接字：{error}"))?;
    }
    let listener =
        UnixListener::bind(&socket).map_err(|error| format!("无法创建网关套接字：{error}"))?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666))
        .map_err(|error| format!("无法设置网关套接字权限：{error}"))?;
    let state = AppState {
        plan: plan.clone(),
        local_mode: false,
    };
    spawn_background(plan);
    println!("fn-app-scheduler {VERSION} listening on unix:{socket:?}");
    let result = axum::serve(GatewayListener { inner: listener }, app_router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    let _ = std::fs::remove_file(&socket);
    result.map_err(|error| format!("服务异常退出：{error}"))
}

async fn run_tcp(address: SocketAddr, db: PathBuf) -> Result<(), String> {
    let plan = Arc::new(Plan::open(&db)?);
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("无法监听 {address}：{error}"))?;
    let state = AppState {
        plan: plan.clone(),
        local_mode: true,
    };
    spawn_background(plan);
    println!("fn-app-scheduler {VERSION} listening on http://{address} (local development mode)");
    axum::serve(listener, app_router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|error| format!("服务异常退出：{error}"))
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("fn-app-scheduler {VERSION}");
        return;
    }
    let mut socket: Option<PathBuf> = None;
    let mut listen: Option<String> = None;
    let mut db: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--socket" => {
                index += 1;
                socket = args.get(index).map(PathBuf::from);
            }
            "--listen" => {
                index += 1;
                listen = args.get(index).cloned();
            }
            "--db" => {
                index += 1;
                db = args.get(index).map(PathBuf::from);
            }
            _ => usage(),
        }
        index += 1;
    }
    let Some(db) = db else { usage() };
    let result = match (socket, listen) {
        (Some(socket), None) => run_socket(socket, db).await,
        (None, Some(listen)) => match listen.parse::<SocketAddr>() {
            Ok(address) if address.ip().is_loopback() => run_tcp(address, db).await,
            _ => Err("本地调试只允许监听回环地址，例如 127.0.0.1:8787".to_string()),
        },
        _ => usage(),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
