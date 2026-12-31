//! fnOS authorization and authorized control of fnOS apps and Docker containers.
//!
//! fnOS only exposes its app-center and Docker controls to an administrator-approved
//! session. The session is created through the pinned `fnos-cli` binary that ships
//! next to `scheduler-server` (staged by `scripts/prepare-fnos-cli.py`) using the
//! two-step device authorization flow:
//!
//! 1. `login --authorize-only --agent-name fn-app-scheduler` prints a local
//!    authorization URL for the NAS;
//! 2. the administrator opens that page, approves, and copies the one-time code;
//! 3. `login --code <code>` exchanges the code and stores access/refresh tokens
//!    in the private config directory (`$TRIM_PKGVAR/fnos-cli`), where the CLI
//!    refreshes them on its own.
//!
//! Every later `app`/`docker` command reuses that session.

use crate::model::is_valid_id;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::process::Command;

pub const PROFILE: &str = "scheduler";
pub const AGENT_NAME: &str = "fn-app-scheduler";
pub const APP_AUTH_REQUIRED: &str = "请在「设置 → 飞牛授权」中授权「应用中心」";
const APP_DEPENDENCY_UI_REQUIRED: &str =
    "飞牛要求先在应用中心处理应用依赖，请在应用中心检查依赖并启动";
const APP_DIRECT_STARTED: &str = "依赖检查通过，已直接启动并确认运行中";
const APP_CONFIRM_SECONDS: u64 = 60;
const MAX_HTTP_RESPONSE_BYTES: u64 = 1_048_576;
const CLI_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const CONFIRM_SECONDS: u64 = 60;
const INVALID_ADDRESS: &str =
    "请输入这台 NAS 的本机 HTTPS 地址和端口，例如 https://192.168.1.10:5667";
const RAW_STATES: [&str; 8] = [
    "created",
    "running",
    "paused",
    "restarting",
    "removing",
    "exited",
    "stopped",
    "dead",
];
const ENVELOPE_KEYS: [&str; 7] = [
    "items",
    "data",
    "rsp",
    "containers",
    "list",
    "apps",
    "result",
];

static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();

fn default_true() -> bool {
    true
}

/// The saved authorization target. The tokens themselves never live in SQLite;
/// they stay in the CLI's private session directory.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FnosConnection {
    pub url: String,
    #[serde(default)]
    pub tls_insecure: bool,
    #[serde(default)]
    pub app_center: bool,
    #[serde(default = "default_true")]
    pub docker: bool,
}

impl FnosConnection {
    pub fn view(&self) -> Value {
        json!({
            "configured": true,
            "url": self.url,
            "tls_insecure": self.tls_insecure,
            "app_center": self.app_center,
            "docker": self.docker,
        })
    }
}

pub fn disconnected_view() -> Value {
    json!({
        "configured": false,
        "url": "",
        "tls_insecure": false,
        "app_center": false,
        "docker": false,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct FnosTarget {
    pub id: String,
    pub label: String,
    pub state: Option<String>,
    pub image: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Access {
    pub docker: bool,
    pub app_center: bool,
    pub count: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct LocalAddress {
    pub url: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct ContainerRow {
    pub(crate) id: String,
    pub(crate) image: String,
    pub(crate) state: String,
    pub(crate) container_id: String,
}

struct CliReply {
    json: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CliFailureKind {
    DependencyGuard,
    Other,
}

struct CliFailure {
    kind: CliFailureKind,
    message: String,
}

impl CliFailure {
    fn other(message: &str) -> Self {
        Self {
            kind: CliFailureKind::Other,
            message: message.to_string(),
        }
    }
}

/// Stores the CLI session under `<db dir>/fnos-cli` (`$TRIM_PKGVAR/fnos-cli`).
pub fn set_config_dir(dir: PathBuf) {
    let _ = CONFIG_DIR.set(dir);
}

fn config_dir() -> PathBuf {
    if let Ok(value) = std::env::var("SCHEDULER_FNOS_DIR") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(dir) = CONFIG_DIR.get() {
        return dir.clone();
    }
    PathBuf::from("fnos-cli")
}

fn cli_path() -> PathBuf {
    if let Ok(value) = std::env::var("SCHEDULER_FNOS_CLI_BIN") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let mut candidates = vec![
                // Next to the executable.
                dir.join("fnos-cli"),
                dir.join("vendor").join("fnos-cli").join("linux-x64"),
            ];
            if let Some(app_dir) = dir.parent() {
                // Packaged layout: `$TRIM_APPDEST/bin/scheduler-server` with
                // `$TRIM_APPDEST/vendor/fnos-cli/linux-x64`.
                candidates.push(app_dir.join("vendor").join("fnos-cli").join("linux-x64"));
            }
            for candidate in candidates {
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from("fnos-cli")
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn code_regex() -> &'static Regex {
    static VALUE: OnceLock<Regex> = OnceLock::new();
    VALUE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{1,256}$").expect("valid code regex"))
}

fn container_id_regex() -> &'static Regex {
    static VALUE: OnceLock<Regex> = OnceLock::new();
    VALUE.get_or_init(|| Regex::new(r"^[a-f0-9]{12,64}$").expect("valid container id regex"))
}

fn image_regex() -> &'static Regex {
    static VALUE: OnceLock<Regex> = OnceLock::new();
    VALUE.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.:/@-]{0,511}$").expect("valid image regex"))
}

// ---------- Address and value helpers ----------

fn ip_problem(ip: &IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(value) => {
            if value.is_loopback() {
                Some("请填写 NAS 的局域网 IP 地址，不要使用本机回环地址（127.0.0.1）")
            } else if value.is_unspecified() {
                Some("请填写 NAS 的局域网 IP 地址，不要使用 0.0.0.0")
            } else if value.is_link_local() {
                Some("不要使用链路本地地址（169.254.x.x），请填写 NAS 的局域网 IP 地址")
            } else if value.is_multicast() {
                Some("不要使用组播地址，请填写 NAS 的局域网 IP 地址")
            } else {
                None
            }
        }
        IpAddr::V6(value) => {
            let first = value.segments()[0];
            if value.is_loopback() {
                Some("请填写 NAS 的局域网 IP 地址，不要使用本机回环地址（::1）")
            } else if value.is_unspecified() {
                Some("请填写 NAS 的局域网 IP 地址，不要使用 ::")
            } else if (first & 0xffc0) == 0xfe80 {
                Some("不要使用链路本地地址（fe80::），请填写 NAS 的局域网 IP 地址")
            } else if value.is_multicast() {
                Some("不要使用组播地址，请填写 NAS 的局域网 IP 地址")
            } else {
                None
            }
        }
    }
}

/// Validates the NAS HTTPS address used for authorization. The NAS admin UI runs
/// on a random HTTPS port (for example `https://192.168.6.4:36354`), so any port
/// is accepted. Hostnames, loopback, link-local and multicast addresses are
/// rejected with a specific reason: fnOS apps may run in a sandbox where the
/// NAS LAN address is not bound locally, so no socket probe is attempted.
pub fn local_address(raw: &str) -> Result<LocalAddress, String> {
    let raw = raw.trim();
    if raw.is_empty()
        || raw.len() > 140
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(INVALID_ADDRESS.to_string());
    }
    let parsed = url::Url::parse(raw).map_err(|_| INVALID_ADDRESS.to_string())?;
    if parsed.scheme() != "https" {
        return Err("请使用 HTTPS 地址，例如 https://192.168.1.10:5667".to_string());
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(parsed.path(), "" | "/")
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("只需填写地址和端口，不要包含路径或参数，例如 https://192.168.1.10:5667".to_string());
    }
    let host_text = parsed
        .host_str()
        .ok_or_else(|| INVALID_ADDRESS.to_string())?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let ip: IpAddr = host_text.parse().map_err(|_| {
        "请填写 NAS 的局域网 IP 地址（如 192.168.1.10），不要使用域名或 localhost".to_string()
    })?;
    if let Some(problem) = ip_problem(&ip) {
        return Err(problem.to_string());
    }
    let port = parsed.port().unwrap_or(443);
    if port == 0 {
        return Err("端口无效，请填写飞牛管理界面的 HTTPS 端口（如 5667）".to_string());
    }
    let url = if ip.is_ipv6() {
        format!("https://[{host_text}]:{port}")
    } else {
        format!("https://{host_text}:{port}")
    };
    Ok(LocalAddress {
        url,
        host: host_text,
        port,
    })
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(true),
        _ => true,
    }
}

fn find_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(found) = value.get(*key) {
            return Some(found);
        }
    }
    None
}

/// Descends through response envelopes (`data`/`rsp`/...) until the first array.
pub fn extract_list(value: &Value) -> Option<Vec<Value>> {
    let mut current = value;
    for _ in 0..6 {
        if let Some(items) = current.as_array() {
            return Some(items.clone());
        }
        let object = current.as_object()?;
        let mut next = None;
        for key in ENVELOPE_KEYS {
            if let Some(candidate) = object.get(key) {
                if candidate.is_array() || candidate.is_object() {
                    next = Some(candidate);
                    break;
                }
            }
        }
        current = next?;
    }
    None
}

/// Descends through response envelopes until reaching the payload object.
pub fn extract_object(value: &Value) -> Option<Value> {
    const KEYS: [&str; 6] = ["data", "rsp", "container", "inspect", "result", "items"];
    let mut current = value;
    for _ in 0..6 {
        if let Some(array) = current.as_array() {
            if array.len() == 1 {
                current = &array[0];
                continue;
            }
            return None;
        }
        let object = current.as_object()?;
        let mut next = None;
        for key in KEYS {
            if let Some(candidate) = object.get(key) {
                if candidate.is_object() || candidate.is_array() {
                    next = Some(candidate);
                    break;
                }
            }
        }
        match next {
            Some(candidate) => current = candidate,
            None => return Some(current.clone()),
        }
    }
    None
}

fn state_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_ascii_lowercase(),
        Some(Value::Object(object)) => object
            .get("Status")
            .or_else(|| object.get("status"))
            .or_else(|| object.get("State"))
            .or_else(|| object.get("state"))
            .and_then(Value::as_str)
            .map(|text| text.trim().to_ascii_lowercase())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

pub(crate) fn container_rows(reply: &Value) -> Result<Vec<ContainerRow>, String> {
    let rows = extract_list(reply).ok_or_else(|| "无法识别飞牛 Docker 的返回结果".to_string())?;
    let mut targets = Vec::new();
    for row in &rows {
        if !row.is_object() {
            continue;
        }
        let name = match find_field(row, &["name", "Name", "names", "Names"]) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(items)) => items
                .first()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            _ => String::new(),
        };
        let name = name.trim_start_matches('/').to_string();
        let container_id = find_field(row, &["id", "Id", "ID", "containerId"])
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if !is_valid_id(&name) || !container_id_regex().is_match(&container_id) {
            continue;
        }
        let state = state_text(find_field(row, &["state", "State", "status"]));
        let image = find_field(row, &["image", "Image", "imageName"])
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        targets.push(ContainerRow {
            id: name,
            image,
            state,
            container_id,
        });
    }
    if !rows.is_empty() && targets.is_empty() {
        return Err("飞牛 Docker 列表缺少可识别的容器名称和标识".to_string());
    }
    targets.sort_by(|a, b| a.id.to_ascii_lowercase().cmp(&b.id.to_ascii_lowercase()));
    Ok(targets)
}

/// Reads the state from a Docker-style inspect payload (`.State.Status` etc.).
pub fn inspected_state(details: &Value) -> String {
    let state_value = find_field(details, &["State", "state"]).unwrap_or(details);
    if let Some(object) = state_value.as_object() {
        for (field, label) in [
            ("Dead", "dead"),
            ("Paused", "paused"),
            ("Restarting", "restarting"),
        ] {
            let flag = object
                .get(field)
                .or_else(|| object.get(&field.to_ascii_lowercase()));
            if flag.and_then(Value::as_bool) == Some(true) {
                return label.to_string();
            }
        }
        let running = object
            .get("Running")
            .or_else(|| object.get("running"))
            .and_then(Value::as_bool);
        let status = object
            .get("Status")
            .or_else(|| object.get("status"))
            .and_then(Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if running == Some(true) && matches!(status.as_str(), "created" | "exited" | "stopped") {
            return "running".to_string();
        }
        if running == Some(false) && status == "running" {
            return String::new();
        }
        if !RAW_STATES.contains(&status.as_str()) {
            return match running {
                Some(true) => "running".to_string(),
                Some(false) => "stopped".to_string(),
                None => String::new(),
            };
        }
        return status;
    }
    if let Some(text) = state_value.as_str() {
        let status = text.trim().to_ascii_lowercase();
        if RAW_STATES.contains(&status.as_str()) {
            return status;
        }
    }
    String::new()
}

/// Maps a raw Docker state onto the three-state vocabulary used by the UI.
fn ui_state(raw: &str) -> &'static str {
    match raw {
        "running" => "running",
        "exited" | "stopped" | "created" | "dead" => "stopped",
        "paused" => "paused",
        "restarting" => "restarting",
        _ => "unknown",
    }
}

fn state_label(state: &str) -> Option<&'static str> {
    match state {
        "created" => Some("已创建"),
        "running" => Some("运行中"),
        "paused" => Some("已暂停"),
        "restarting" => Some("正在重启"),
        "removing" => Some("正在移除"),
        "exited" => Some("已退出"),
        "stopped" => Some("已停止"),
        "dead" => Some("异常退出"),
        _ => None,
    }
}

fn cli_failure_message(parts: &[&str], stdout: &str, stderr: &str, code: i32) -> String {
    // Authorization output may contain one-time authorization material, so failures
    // are always mapped to fixed messages instead of echoing raw CLI output.
    let head = parts.first().copied().unwrap_or("");
    if head == "login" {
        return "飞牛授权失败，请核对地址或重新获取一次性授权码".to_string();
    }
    let diagnostic = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    let auth_like = [
        "scope",
        "401",
        "403",
        "unauthorized",
        "session",
        "authorization",
        "permission",
    ]
    .iter()
    .any(|word| diagnostic.contains(word));
    if head == "app" {
        if parts.len() >= 2
            && parts[1] == "start"
            && diagnostic
                .contains("app-center start has dependency app changes that require app center ui")
        {
            return APP_DEPENDENCY_UI_REQUIRED.to_string();
        }
        if diagnostic.contains("10500") {
            return "飞牛应用中心拒绝当前状态下的启停操作，请在应用中心检查应用状态".to_string();
        }
        if auth_like {
            return APP_AUTH_REQUIRED.to_string();
        }
        return format!("飞牛应用中心操作失败，CLI 退出码 {code}");
    }
    if auth_like {
        return "飞牛 Docker 授权已失效或权限不足，请在「设置 → 飞牛授权」中重新授权".to_string();
    }
    "飞牛 Docker 拒绝了这次操作，请检查容器状态和 Docker 服务".to_string()
}

// ---------- CLI runner ----------

async fn run_cli(
    parts: &[&str],
    address: Option<&LocalAddress>,
    tls_insecure: bool,
    timeout: Duration,
    json_output: bool,
) -> Result<CliReply, String> {
    run_cli_inner(parts, address, tls_insecure, timeout, json_output)
        .await
        .map_err(|failure| failure.message)
}

async fn run_cli_inner(
    parts: &[&str],
    address: Option<&LocalAddress>,
    tls_insecure: bool,
    timeout: Duration,
    json_output: bool,
) -> Result<CliReply, CliFailure> {
    let config = config_dir();
    if ensure_private_dir(&config).is_err() {
        return Err(CliFailure::other("无法准备飞牛授权目录"));
    }
    let cli = cli_path();
    let mut command = Command::new(&cli);
    command
        .arg("--profile")
        .arg(PROFILE)
        .arg("--scheme")
        .arg("https");
    if let Some(address) = address {
        command
            .arg("--host")
            .arg(&address.host)
            .arg("--port")
            .arg(address.port.to_string());
    }
    if tls_insecure {
        command.arg("--tls-insecure");
    }
    command
        .args(parts)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear()
        .env("PATH", CLI_PATH)
        .env("LANG", "C.UTF-8")
        .env("FNOS_CLI_SESSION_STORAGE", "file")
        .env("FNOS_CLI_CONFIG_DIR", &config);
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Err(CliFailure::other(
                if error.kind() == std::io::ErrorKind::NotFound {
                    "找不到随包提供的飞牛 fnos-cli，请重新安装完整安装包"
                } else {
                    "无法启动飞牛 fnos-cli"
                },
            ));
        }
    };
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(_)) => return Err(CliFailure::other("无法启动飞牛 fnos-cli")),
        Err(_) => {
            return Err(CliFailure::other(if parts.first() == Some(&"app") {
                "飞牛应用中心响应超时，请查看应用状态"
            } else {
                "飞牛 Docker 响应超时，请查看容器或镜像状态"
            }));
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let trimmed = stdout.trim();
    let parsed = if trimmed.is_empty() {
        None
    } else {
        serde_json::from_str::<Value>(trimmed).ok()
    };
    let failed_envelope = parsed.as_ref().is_some_and(|value| {
        value.get("result").and_then(Value::as_str) == Some("fail")
            || value.get("ok").and_then(Value::as_bool) == Some(false)
            || value.get("success").and_then(Value::as_bool) == Some(false)
            || value.get("error").is_some_and(truthy)
    });
    let code = output.status.code().unwrap_or(-1);
    if !output.status.success() || failed_envelope {
        // Only this exact pre-start guard proves the CLI never sent `start/start`;
        // timeouts and other failures must not fall through to a second start call.
        let diagnostic = format!("{stdout}\n{stderr}").to_ascii_lowercase();
        let is_guard = parts.first() == Some(&"app")
            && parts.get(1) == Some(&"start")
            && diagnostic
                .contains("app-center start has dependency app changes that require app center ui");
        return Err(CliFailure {
            kind: if is_guard {
                CliFailureKind::DependencyGuard
            } else {
                CliFailureKind::Other
            },
            message: cli_failure_message(parts, &stdout, &stderr, code),
        });
    }
    if json_output && parsed.is_none() {
        return Err(CliFailure::other("飞牛 fnos-cli 未返回可识别的结果"));
    }
    Ok(CliReply { json: parsed })
}

// ---------- Authorization ----------

fn trusted_authorization_url(link: &str, address: &LocalAddress) -> bool {
    let Ok(parsed) = url::Url::parse(link) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host == address.host && parsed.port().unwrap_or(443) == address.port
}

/// Starts the device authorization: returns the NAS-local URL the administrator
/// opens in a browser. Nothing is persisted until [`confirm`] succeeds.
pub async fn begin(url: &str, tls_insecure: bool) -> Result<String, String> {
    let address = local_address(url)?;
    let reply = run_cli(
        &["login", "--authorize-only", "--agent-name", AGENT_NAME],
        Some(&address),
        tls_insecure,
        Duration::from_secs(40),
        true,
    )
    .await?;
    let value = reply
        .json
        .unwrap_or(Value::Null);
    let pending = value.get("authorization_pending").and_then(Value::as_bool) == Some(true);
    let link = value
        .get("authorization_url")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !pending || !trusted_authorization_url(link, &address) {
        return Err("飞牛未返回有效的本机授权链接".to_string());
    }
    Ok(link.to_string())
}

/// Exchanges the one-time code for tokens and verifies that the CLI persisted
/// both the access and refresh token for background tasks.
pub async fn confirm(url: &str, tls_insecure: bool, code: &str) -> Result<(), String> {
    let address = local_address(url)?;
    let code = code.trim();
    if !code_regex().is_match(code) {
        return Err("请输入飞牛授权页显示的一次性授权码".to_string());
    }
    let reply = run_cli(
        &["login", "--code", code],
        Some(&address),
        tls_insecure,
        Duration::from_secs(60),
        true,
    )
    .await?;
    let value = reply.json.unwrap_or(Value::Null);
    let persisted = value.get("token_persisted").and_then(Value::as_bool) == Some(true)
        && value
            .get("refresh_token_persisted")
            .and_then(Value::as_bool)
            == Some(true);
    if !persisted {
        return Err("飞牛未保存后台任务所需的授权，请重新授权".to_string());
    }
    Ok(())
}

pub async fn logout() {
    let _ = run_cli(&["logout"], None, false, Duration::from_secs(20), false).await;
}

// ---------- Access probing ----------

async fn list_containers_at(
    address: &LocalAddress,
    tls_insecure: bool,
) -> Result<Vec<ContainerRow>, String> {
    let reply = run_cli(
        &["docker", "container", "ls", "--all"],
        Some(address),
        tls_insecure,
        Duration::from_secs(40),
        true,
    )
    .await?;
    let value = reply
        .json
        .as_ref()
        .ok_or_else(|| "无法识别飞牛 Docker 的返回结果".to_string())?;
    container_rows(value)
}

async fn probe_app_list(
    address: &LocalAddress,
    tls_insecure: bool,
) -> Result<Vec<(String, String)>, String> {
    let reply = run_cli(
        &["app", "list"],
        Some(address),
        tls_insecure,
        Duration::from_secs(30),
        true,
    )
    .await?;
    let value = reply
        .json
        .as_ref()
        .ok_or_else(|| "无法读取飞牛应用列表".to_string())?;
    installed_apps(value)
}

/// Checks which scopes the stored session can actually use right now.
pub async fn check_access(connection_url: &str, tls_insecure: bool) -> Result<Access, String> {
    let address = local_address(connection_url)?;
    let mut access = Access {
        docker: false,
        app_center: false,
        count: None,
    };
    let mut docker_error = String::new();
    let mut app_error = String::new();
    match list_containers_at(&address, tls_insecure).await {
        Ok(rows) => {
            access.docker = true;
            access.count = Some(rows.len());
        }
        Err(error) => docker_error = error,
    }
    match probe_app_list(&address, tls_insecure).await {
        Ok(_) => access.app_center = true,
        Err(error) => app_error = error,
    }
    if !access.docker && !access.app_center {
        return Err(format!("应用中心：{app_error}。Docker：{docker_error}"));
    }
    Ok(access)
}

// ---------- Docker containers ----------

pub async fn list_containers(connection: &FnosConnection) -> Result<Vec<FnosTarget>, String> {
    let address = local_address(&connection.url)?;
    let rows = list_containers_at(&address, connection.tls_insecure).await?;
    Ok(rows
        .into_iter()
        .map(|row| FnosTarget {
            label: row.id.clone(),
            state: Some(ui_state(&row.state).to_string()),
            image: Some(row.image),
            id: row.id,
        })
        .collect())
}

async fn inspect_container(
    address: &LocalAddress,
    tls_insecure: bool,
    container_id: &str,
    timeout: Duration,
) -> Result<Value, String> {
    let reply = run_cli(
        &["docker", "container", "inspect", container_id],
        Some(address),
        tls_insecure,
        timeout,
        true,
    )
    .await?;
    let value = reply
        .json
        .as_ref()
        .ok_or_else(|| "无法读取目标容器详情".to_string())?;
    extract_object(value).ok_or_else(|| "无法读取目标容器详情".to_string())
}

/// Reads the state of the requested containers, inspecting any container whose
/// list state is not conclusive (for example exited containers reported as an error).
pub async fn container_states(
    connection: &FnosConnection,
    ids: &[String],
) -> Result<Vec<FnosTarget>, String> {
    let address = local_address(&connection.url)?;
    let insecure = connection.tls_insecure;
    let rows = list_containers_at(&address, insecure).await?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut items = Vec::new();
    for row in rows {
        if !ids.iter().any(|id| id == &row.id) {
            continue;
        }
        let mut state = ui_state(&row.state).to_string();
        if state == "unknown" {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                let timeout = remaining.min(Duration::from_secs(5)).max(Duration::from_millis(500));
                if let Ok(details) = inspect_container(&address, insecure, &row.container_id, timeout).await {
                    let inspected = ui_state(&inspected_state(&details));
                    if inspected != "unknown" {
                        state = inspected.to_string();
                    }
                }
            }
        }
        items.push(FnosTarget {
            label: row.id.clone(),
            state: Some(state),
            image: None,
            id: row.id,
        });
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

async fn confirm_container_state(
    address: &LocalAddress,
    tls_insecure: bool,
    container_id: &str,
    expected: &[&str],
    initial: &str,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(CONFIRM_SECONDS);
    let mut state = initial.to_string();
    let mut last_error = String::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let timeout = remaining.min(Duration::from_secs(10)).max(Duration::from_millis(500));
        match inspect_container(address, tls_insecure, container_id, timeout).await {
            Ok(details) => {
                let current = inspected_state(&details);
                if current.is_empty() {
                    last_error = "飞牛没有返回可识别的容器状态".to_string();
                } else {
                    state = current;
                    last_error.clear();
                    if expected.contains(&state.as_str()) {
                        return Ok(());
                    }
                    if state == "dead" {
                        return Err("容器已异常退出，请查看容器日志".to_string());
                    }
                }
            }
            Err(error) => last_error = error,
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_secs(2))).await;
    }
    let mut summary = format!("飞牛已接收操作，{CONFIRM_SECONDS} 秒内未确认目标状态");
    if let Some(label) = state_label(&state) {
        summary.push_str(&format!("，最后读到的状态为{label}"));
    }
    if !last_error.is_empty() {
        summary.push_str(&format!("。最新一次回读失败，{last_error}"));
    }
    Err(summary)
}

/// Starts, stops or pulls the image of a container through the fnOS Docker API.
pub async fn execute_container(
    connection: &FnosConnection,
    action: &str,
    name: &str,
) -> Result<String, String> {
    if !matches!(action, "start" | "stop" | "pull") {
        return Err("飞牛授权接口暂不支持这条 Docker 操作".to_string());
    }
    if !is_valid_id(name) {
        return Err("容器名称无效".to_string());
    }
    let address = local_address(&connection.url)?;
    let insecure = connection.tls_insecure;
    let rows = list_containers_at(&address, insecure).await?;
    let matches: Vec<&ContainerRow> = rows.iter().filter(|row| row.id == name).collect();
    if matches.len() != 1 {
        return Err(format!("找不到原容器 {name}，请在子任务中重新选择目标"));
    }
    let container = matches[0];
    let container_id = container.container_id.clone();
    let details = inspect_container(&address, insecure, &container_id, Duration::from_secs(30)).await?;
    if action == "pull" {
        let config = find_field(&details, &["Config", "config"])
            .cloned()
            .unwrap_or(Value::Null);
        let image = find_field(&config, &["Image", "image"])
            .and_then(Value::as_str)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| container.image.clone());
        if !image_regex().is_match(&image) || image.starts_with("sha256:") {
            return Err("无法确认容器配置的镜像引用".to_string());
        }
        run_cli(
            &["docker", "image", "pull", image.as_str(), "--yes"],
            Some(&address),
            insecure,
            Duration::from_secs(900),
            false,
        )
        .await?;
        run_cli(
            &["docker", "image", "inspect", image.as_str()],
            Some(&address),
            insecure,
            Duration::from_secs(30),
            true,
        )
        .await?;
        return Ok(format!("已拉取并在飞牛确认镜像 {image}"));
    }
    let raw_state = inspected_state(&details);
    let expected: &[&str] = if action == "start" {
        &["running"]
    } else {
        &["exited", "stopped", "created"]
    };
    let allowed: &[&str] = if action == "start" {
        &["exited", "stopped", "created"]
    } else {
        &["running", "paused"]
    };
    if expected.contains(&raw_state.as_str()) {
        return Ok(if action == "start" {
            format!("{name} 已在运行，未重复启动")
        } else {
            format!("{name} 已停止，未重复停止")
        });
    }
    if !allowed.contains(&raw_state.as_str()) {
        return Err("容器状态未知或正在切换，未提交启停操作".to_string());
    }
    run_cli(
        &["docker", "container", action, container_id.as_str(), "--yes"],
        Some(&address),
        insecure,
        Duration::from_secs(90),
        false,
    )
    .await?;
    confirm_container_state(&address, insecure, &container_id, expected, &raw_state).await?;
    Ok(format!(
        "{name} 已{}，已读回确认",
        if action == "start" { "启动" } else { "停止" }
    ))
}

// ---------- fnOS applications ----------

fn installed_apps(reply: &Value) -> Result<Vec<(String, String)>, String> {
    let rows = extract_list(reply).ok_or_else(|| "无法读取飞牛应用状态".to_string())?;
    let mut apps = Vec::new();
    for row in &rows {
        let Some(name) = row.get("appName").and_then(Value::as_str) else {
            continue;
        };
        if !is_valid_id(name) {
            continue;
        }
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        apps.push((name.to_string(), status));
    }
    if !rows.is_empty() && apps.is_empty() {
        return Err("无法读取飞牛应用状态".to_string());
    }
    Ok(apps)
}

/// Reads application states through the authorized app-center API (`app list`).
pub async fn app_states(
    connection: &FnosConnection,
    ids: &[String],
) -> Result<Vec<FnosTarget>, String> {
    let address = local_address(&connection.url)?;
    let apps = probe_app_list(&address, connection.tls_insecure).await?;
    let mut items = Vec::new();
    for id in ids {
        let status = apps
            .iter()
            .find(|(name, _)| name == id)
            .map(|(_, status)| status.as_str());
        let state = match status {
            Some("running") => "running",
            Some("stopped") | Some("nostart") => "stopped",
            _ => "unknown",
        };
        items.push(FnosTarget {
            id: id.clone(),
            label: String::new(),
            state: Some(state.to_string()),
            image: None,
        });
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

async fn app_status(
    address: &LocalAddress,
    tls_insecure: bool,
    target: &str,
) -> Result<Value, String> {
    let reply = run_cli(
        &["app", "status", target],
        Some(address),
        tls_insecure,
        Duration::from_secs(50),
        true,
    )
    .await?;
    let value = reply
        .json
        .ok_or_else(|| "无法确认应用身份，未提交启停操作".to_string())?;
    let record = extract_object(&value).unwrap_or(Value::Null);
    let record = if record.get("appName").is_some() {
        record
    } else {
        value
    };
    if record.get("appName").and_then(Value::as_str) != Some(target) {
        return Err("无法确认应用身份，未提交启停操作".to_string());
    }
    Ok(record)
}

// ---------- Direct app-center native HTTP (fallback for the CLI dependency guard) ----------

#[derive(Clone, Debug)]
struct SessionCredentials {
    access_token: String,
    access_code: Option<String>,
}

/// Reads the `fnos-cli` file session without ever writing to it. Token refresh,
/// rotation and file locking stay owned by `fnos-cli`.
fn session_credentials() -> Result<SessionCredentials, String> {
    let path = config_dir()
        .join("profiles")
        .join(format!("{PROFILE}.json"));
    let text = std::fs::read_to_string(path).map_err(|_| APP_AUTH_REQUIRED.to_string())?;
    let value: Value = serde_json::from_str(&text).map_err(|_| APP_AUTH_REQUIRED.to_string())?;
    let access_token = value
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| APP_AUTH_REQUIRED.to_string())?;
    if !access_token.chars().all(|c| c.is_ascii_graphic()) {
        return Err(APP_AUTH_REQUIRED.to_string());
    }
    let access_code = value
        .get("accessCode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(str::to_string);
    if let Some(code) = access_code.as_deref() {
        if !code.chars().all(|c| c.is_ascii_graphic()) {
            return Err(APP_AUTH_REQUIRED.to_string());
        }
    }
    Ok(SessionCredentials {
        access_token: access_token.to_string(),
        access_code,
    })
}

/// Used only when the user explicitly enabled `tls_insecure` for a NAS with a
/// self-signed HTTPS certificate, mirroring `fnos-cli --tls-insecure`.
#[derive(Debug)]
struct NoServerCertVerifier;

impl ureq::rustls::client::danger::ServerCertVerifier for NoServerCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &ureq::rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[ureq::rustls::pki_types::CertificateDer<'_>],
        _server_name: &ureq::rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: ureq::rustls::pki_types::UnixTime,
    ) -> Result<ureq::rustls::client::danger::ServerCertVerified, ureq::rustls::Error> {
        Ok(ureq::rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &ureq::rustls::pki_types::CertificateDer<'_>,
        _dss: &ureq::rustls::DigitallySignedStruct,
    ) -> Result<ureq::rustls::client::danger::HandshakeSignatureValid, ureq::rustls::Error> {
        Ok(ureq::rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &ureq::rustls::pki_types::CertificateDer<'_>,
        _dss: &ureq::rustls::DigitallySignedStruct,
    ) -> Result<ureq::rustls::client::danger::HandshakeSignatureValid, ureq::rustls::Error> {
        Ok(ureq::rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<ureq::rustls::SignatureScheme> {
        use ureq::rustls::SignatureScheme;
        vec![
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ED25519,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
        ]
    }
}

// `ureq` itself builds its default TLS connector from the ring provider; keep the
// same backend for the custom verifier (aws-lc-rs is not enabled).
#[allow(deprecated)]
fn app_http_agent(tls_insecure: bool, timeout_secs: u64) -> Result<ureq::Agent, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs))
        .redirects(0);
    if tls_insecure {
        let config = ureq::rustls::ClientConfig::builder_with_provider(
            ureq::rustls::crypto::ring::default_provider().into(),
        )
        .with_protocol_versions(&[&ureq::rustls::version::TLS12, &ureq::rustls::version::TLS13])
        .map_err(|_| "无法初始化飞牛 HTTPS 配置".to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoServerCertVerifier))
        .with_no_client_auth();
        builder = builder.tls_config(Arc::new(config));
    }
    Ok(builder.build())
}

struct NativeReply {
    status: u16,
    body: Option<Value>,
}

fn post_app_center_blocking(
    url: String,
    payload: Value,
    credentials: SessionCredentials,
    tls_insecure: bool,
    timeout_secs: u64,
) -> Result<NativeReply, String> {
    use std::io::Read;
    let agent = app_http_agent(tls_insecure, timeout_secs)?;
    let mut request = agent
        .post(&url)
        .set("Content-Type", "application/json; charset=utf-8")
        .set("Accept", "application/json")
        .set(
            "Authorization",
            &format!("Bearer {}", credentials.access_token),
        );
    if let Some(code) = credentials.access_code.as_deref() {
        request = request
            .set("x-access-code", code)
            .set("x-access-source", "app");
    }
    let response = match request.send_json(payload) {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(_) => return Err("飞牛应用中心连接失败或响应超时，请查看应用当前状态".to_string()),
    };
    let status = response.status();
    let mut text = String::new();
    response
        .into_reader()
        .take(MAX_HTTP_RESPONSE_BYTES)
        .read_to_string(&mut text)
        .map_err(|_| "读取飞牛应用中心响应失败".to_string())?;
    let body = if text.trim().is_empty() {
        None
    } else {
        serde_json::from_str::<Value>(text.trim()).ok()
    };
    Ok(NativeReply { status, body })
}

async fn post_app_center_once(
    address: &LocalAddress,
    tls_insecure: bool,
    path: &str,
    payload: Value,
    timeout_secs: u64,
    credentials: SessionCredentials,
) -> Result<NativeReply, String> {
    let url = format!("{}{}", address.url.trim_end_matches('/'), path);
    tokio::task::spawn_blocking(move || {
        post_app_center_blocking(url, payload, credentials, tls_insecure, timeout_secs)
    })
    .await
    .map_err(|_| "飞牛应用中心请求失败".to_string())?
}

async fn refresh_session_token(address: &LocalAddress, tls_insecure: bool) -> Result<(), String> {
    run_cli(
        &["login", "--refresh"],
        Some(address),
        tls_insecure,
        Duration::from_secs(40),
        true,
    )
    .await
    .map(|_| ())
    .map_err(|_| APP_AUTH_REQUIRED.to_string())
}

/// POSTs to `/ogh/ac/h/*` and retries at most once after a 401 via
/// `fnos-cli login --refresh`. Timeouts/transport errors are never retried here,
/// so a start request whose outcome is unknown is not submitted twice.
async fn post_app_center_with_refresh(
    address: &LocalAddress,
    tls_insecure: bool,
    path: &str,
    payload: Value,
    timeout_secs: u64,
) -> Result<NativeReply, String> {
    for attempt in 0..2 {
        let credentials = session_credentials()?;
        let reply = post_app_center_once(
            address,
            tls_insecure,
            path,
            payload.clone(),
            timeout_secs,
            credentials,
        )
        .await?;
        let unauthorized = reply.status == 401
            || reply
                .body
                .as_ref()
                .and_then(|value| value.get("code"))
                .and_then(Value::as_i64)
                == Some(401);
        if unauthorized {
            if attempt == 0 {
                refresh_session_token(address, tls_insecure).await?;
                continue;
            }
            return Err(APP_AUTH_REQUIRED.to_string());
        }
        return Ok(reply);
    }
    Err(APP_AUTH_REQUIRED.to_string())
}

/// Decides whether `start/check` proves that no dependency action is needed.
/// Only entries with satisfied top-level flags (`isInstalled`, `isMatch`,
/// `canInstall`) and no stopped runnable dependency pass. Inner
/// `installedAppInfo.isMatch` is intentionally ignored: fnOS reports `false`
/// there for satisfied `nostart` runtimes (nodejs/python). Missing or malformed
/// `dependencyApps` is treated conservatively as "needs App Center UI".
pub(crate) fn start_check_allows_direct_start(data: &Value) -> bool {
    let Some(object) = data.as_object() else {
        return false;
    };
    if object.get("isSystemVersionMatch").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    let Some(deps) = object.get("dependencyApps").and_then(Value::as_array) else {
        return false;
    };
    for dep in deps {
        let Some(item) = dep.as_object() else {
            return false;
        };
        if item.get("isInstalled").and_then(Value::as_bool) != Some(true) {
            return false;
        }
        if item.get("isMatch").and_then(Value::as_bool) != Some(true) {
            return false;
        }
        if item.get("canInstall").and_then(Value::as_bool) == Some(true) {
            return false;
        }
        if let Some(status) = item
            .get("installedAppInfo")
            .and_then(Value::as_object)
            .and_then(|info| info.get("status"))
            .and_then(Value::as_str)
        {
            let status = status.trim().to_ascii_lowercase();
            // `ignoreDependencies: true` does not start a stopped dependency.
            if !status.is_empty() && status != "nostart" && status != "running" {
                return false;
            }
        }
    }
    true
}

fn app_center_api_ok(body: &Value) -> bool {
    if let Some(code) = body.get("code") {
        return code.as_i64() == Some(0);
    }
    if let Some(result) = body.get("result").and_then(Value::as_str) {
        return result.eq_ignore_ascii_case("succ");
    }
    false
}

fn app_record_status(record: &Value) -> String {
    record
        .get("status")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

async fn confirm_app_running(
    address: &LocalAddress,
    insecure: bool,
    target: &str,
) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(APP_CONFIRM_SECONDS);
    loop {
        if let Ok(record) = app_status(address, insecure, target).await {
            if app_record_status(&record) == "running" {
                return Ok(APP_DIRECT_STARTED.to_string());
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_secs(2))).await;
    }
    Err(format!(
        "飞牛已接收启动请求，但 {APP_CONFIRM_SECONDS} 秒内未确认应用进入运行状态，请在应用中心查看"
    ))
}

/// Fallback used only after `fnos-cli app start` rejected with its dependency
/// guard before sending `start/start`. Re-checks dependencies semantically and,
/// when already satisfied, sends the exact native request `fnos-cli` itself sends
/// (`ignoreDependencies: true`) and confirms the target reaches `running`.
async fn start_with_verified_dependencies(
    address: &LocalAddress,
    insecure: bool,
    target: &str,
) -> Result<String, String> {
    let check_reply = post_app_center_with_refresh(
        address,
        insecure,
        "/ogh/ac/h/app-center/v1/start/check",
        json!({ "appName": target, "language": "zh-CN" }),
        30,
    )
    .await?;
    if !(200..300).contains(&check_reply.status) {
        return Err("飞牛应用中心依赖检查未通过，请在应用中心检查依赖并启动".to_string());
    }
    let check_body = check_reply.body.unwrap_or(Value::Null);
    if !app_center_api_ok(&check_body) {
        if check_body.get("code").and_then(Value::as_i64) == Some(10500) {
            return Err(
                "飞牛应用中心拒绝当前状态下的启停操作，请在应用中心检查应用状态".to_string(),
            );
        }
        return Err("飞牛应用中心依赖检查未通过，请在应用中心检查依赖并启动".to_string());
    }
    let Some(data) = check_body.get("data") else {
        return Err(APP_DEPENDENCY_UI_REQUIRED.to_string());
    };
    if !start_check_allows_direct_start(data) {
        return Err(APP_DEPENDENCY_UI_REQUIRED.to_string());
    }

    let start_reply = post_app_center_with_refresh(
        address,
        insecure,
        "/ogh/ac/h/app-center/v1/start/start",
        json!({ "appName": target, "ignoreDependencies": true, "language": "zh-CN" }),
        60,
    )
    .await?;
    if !(200..300).contains(&start_reply.status) {
        return Err("飞牛应用中心拒绝了启动请求，请在应用中心检查应用状态".to_string());
    }
    let start_body = start_reply.body.unwrap_or(Value::Null);
    if !app_center_api_ok(&start_body) {
        if start_body.get("code").and_then(Value::as_i64) == Some(10500) {
            return Err(
                "飞牛应用中心拒绝当前状态下的启停操作，请在应用中心检查应用状态".to_string(),
            );
        }
        return Err("飞牛应用中心未能接受启动请求，请在应用中心检查应用状态".to_string());
    }

    confirm_app_running(address, insecure, target).await
}

/// Starts or stops an fnOS application through the authorized app center.
pub async fn execute_app(
    connection: &FnosConnection,
    action: &str,
    target: &str,
) -> Result<String, String> {
    let address = local_address(&connection.url)?;
    execute_app_at(&address, connection.tls_insecure, action, target).await
}

pub(crate) async fn execute_app_at(
    address: &LocalAddress,
    insecure: bool,
    action: &str,
    target: &str,
) -> Result<String, String> {
    if !matches!(action, "start" | "stop") {
        return Err("飞牛应用只支持启动和停止".to_string());
    }
    if !is_valid_id(target) {
        return Err("应用标识无效".to_string());
    }
    let record = app_status(address, insecure, target).await?;
    let state = record
        .get("status")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(state.as_str(), "running" | "stopped") {
        return Err("应用状态未知或正在切换，未提交启停操作".to_string());
    }
    if action == "start" && state == "running" {
        return Ok("应用已在运行，未重复启动".to_string());
    }
    if action == "stop" && state == "stopped" {
        return Ok("应用已停止，未重复停止".to_string());
    }
    if action == "stop" {
        run_cli(
            &["app", "stop", target, "--yes"],
            Some(address),
            insecure,
            Duration::from_secs(180),
            false,
        )
        .await?;
        return Ok("飞牛应用中心已完成停止请求".to_string());
    }
    match run_cli_inner(
        &["app", "start", target, "--yes"],
        Some(address),
        insecure,
        Duration::from_secs(180),
        false,
    )
    .await
    {
        Ok(_) => Ok("飞牛应用中心已完成启动请求".to_string()),
        Err(failure) if failure.kind == CliFailureKind::DependencyGuard => {
            start_with_verified_dependencies(address, insecure, target).await
        }
        Err(failure) => Err(failure.message),
    }
}

#[cfg(test)]
mod tests {
    use super::app_http_agent;

    #[test]
    fn http_agent_builds_for_default_and_insecure_tls() {
        assert!(app_http_agent(false, 5).is_ok());
        assert!(app_http_agent(true, 5).is_ok());
    }
}
