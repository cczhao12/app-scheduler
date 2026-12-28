use crate::fnos::{self, FnosConnection};
use crate::model::{is_valid_id, PROTECTED_APPS};
use crate::store::Plan;
use chrono::Local;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::process::Command;
use tokio::task::JoinSet;

const CLI_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const APP_NOT_FOUND: &str = "找不到飞牛的 appcenter-cli";
const APP_PERMISSION: &str = "应用中心拒绝访问，请在「设置 → 飞牛授权」中授权「应用中心」";
const DOCKER_PERMISSION_HINT: &str =
    "如应用账号没有 Docker 权限，请在「设置 → 飞牛授权」中授权本机飞牛 Docker 后重试";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TargetItem {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

fn ansi_regex() -> &'static Regex {
    static VALUE: OnceLock<Regex> = OnceLock::new();
    VALUE.get_or_init(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").expect("valid ANSI regex"))
}

/// Removes terminal control sequences, CLI spinners and blank lines, keeping
/// the tail of the output so run records remain useful but bounded.
pub fn clean_output(message: &str) -> String {
    clean_output_limit(message, 12000)
}

pub fn clean_output_limit(message: &str, limit: usize) -> String {
    let text = ansi_regex().replace_all(message, "");
    let text = text.replace('\x08', "").replace('\r', "\n");
    let mut cleaned: Vec<String> = text
        .lines()
        .map(|line| {
            let trimmed = line.trim_end();
            // Strip the rotating spinner prefix used by appcenter-cli progress output.
            let mut value = trimmed.trim_start();
            if value.starts_with(['\\', '|', '/', '-']) {
                let rest = value[1..].trim_start();
                let lower = rest.to_ascii_lowercase();
                if lower.starts_with("starting") || lower.starts_with("stopping") {
                    value = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic() || c == '.');
                }
            }
            value.trim_end().to_string()
        })
        .filter(|line| !line.is_empty())
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    let joined = cleaned.join("\n");
    let count = joined.chars().count();
    if count <= limit {
        return joined;
    }
    let skip = count - limit;
    cleaned = vec![joined.chars().skip(skip).collect()];
    cleaned.pop().unwrap_or_default()
}

fn appcenter_bin() -> String {
    std::env::var("SCHEDULER_APPCENTER_BIN").unwrap_or_else(|_| "appcenter-cli".to_string())
}

fn docker_bin() -> String {
    std::env::var("SCHEDULER_DOCKER_BIN").unwrap_or_else(|_| "docker".to_string())
}

fn apps_dir() -> PathBuf {
    std::env::var("SCHEDULER_APPS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/var/apps"))
}

#[derive(Clone, Debug)]
struct CommandResult {
    ok: bool,
    message: String,
}

async fn run_command(
    program: &str,
    args: &[&str],
    timeout: Duration,
    not_found: &str,
) -> CommandResult {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env_clear()
        .env("PATH", CLI_PATH)
        .env("LANG", "C.UTF-8");
    for key in ["HOME", "DOCKER_HOST", "DOCKER_CONFIG"] {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let message = if error.kind() == std::io::ErrorKind::NotFound {
                not_found.to_string()
            } else {
                format!("无法运行 {program}：{error}")
            };
            return CommandResult { ok: false, message };
        }
    };
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return CommandResult {
                ok: false,
                message: format!("运行 {program} 失败：{error}"),
            }
        }
        Err(_) => {
            return CommandResult {
                ok: false,
                message: "执行超时，请查看目标状态".to_string(),
            }
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let mut message = String::new();
    if !stdout.is_empty() {
        message.push_str(&stdout);
    }
    if !stderr.is_empty() {
        if !message.is_empty() {
            message.push('\n');
        }
        message.push_str(&stderr);
    }
    let code = output.status.code();
    if message.is_empty() && !output.status.success() {
        message = format!("退出码 {}", code.unwrap_or(-1));
    }
    let ok = output.status.success() && !message.to_ascii_lowercase().contains("[error]");
    let _ = code;
    CommandResult { ok, message }
}

async fn app_status(target: &str) -> CommandResult {
    run_command(
        &appcenter_bin(),
        &["status", target],
        Duration::from_secs(50),
        APP_NOT_FOUND,
    )
    .await
}

fn permission_denied(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("not authorized")
        || message.contains("无权")
        || message.contains("找不到飞牛")
}

async fn execute_app(
    action: &str,
    target: &str,
    fnos: Option<&FnosConnection>,
) -> Result<String, String> {
    // With an authorized app-center scope, go through the administrator-approved
    // fnOS session; otherwise keep using the local appcenter-cli.
    if let Some(connection) = fnos.filter(|connection| connection.app_center) {
        return fnos::execute_app(connection, action, target).await;
    }
    let status = app_status(target).await;
    if !status.ok {
        let mut message = clean_output(&status.message);
        if permission_denied(&status.message) {
            message.push_str("\n请在「设置 → 飞牛授权」中授权「应用中心」，然后重试");
        }
        return Err(message);
    }
    let state = status.message.trim().to_string();
    if !matches!(state.as_str(), "running" | "stopped" | "nostart") {
        return Err("应用状态未知或正在切换，未提交启停操作".to_string());
    }
    if action == "start" && state == "running" {
        return Ok("应用已在运行，未重复启动".to_string());
    }
    if action == "stop" && matches!(state.as_str(), "stopped" | "nostart") {
        return Ok("应用已停止，未重复停止".to_string());
    }
    let result = run_command(
        &appcenter_bin(),
        &[action, target],
        Duration::from_secs(50),
        APP_NOT_FOUND,
    )
    .await;
    let message = clean_output(&result.message);
    if result.ok {
        Ok(message)
    } else if permission_denied(&result.message) {
        Err(format!(
            "{message}\n请在「设置 → 飞牛授权」中授权「应用中心」，然后重试"
        ))
    } else {
        Err(message)
    }
}

async fn docker(args: &[&str], timeout: Duration) -> CommandResult {
    run_command(
        &docker_bin(),
        args,
        timeout,
        "找不到 Docker 命令，请检查飞牛 Docker 服务",
    )
    .await
}

fn with_docker_hint(message: String) -> String {
    let lower = message.to_ascii_lowercase();
    if lower.contains("permission denied") || message.contains("无权") {
        format!("{message}\n{DOCKER_PERMISSION_HINT}")
    } else {
        message
    }
}

async fn execute_container(
    action: &str,
    target: &str,
    fnos: Option<&FnosConnection>,
) -> Result<String, String> {
    // With an authorized Docker scope, container actions run through the
    // administrator-approved fnOS session; otherwise fall back to the local CLI.
    if let Some(connection) = fnos.filter(|connection| connection.docker) {
        return fnos::execute_container(connection, action, target).await;
    }
    if action == "pull" {
        let image = docker(
            &["inspect", "--format", "{{.Config.Image}}", target],
            Duration::from_secs(30),
        )
        .await;
        if !image.ok {
            return Err(with_docker_hint(format!(
                "无法读取容器镜像：{}",
                clean_output(&image.message)
            )));
        }
        let image_name = image.message.trim().trim_matches('"');
        if image_name.is_empty() || image_name.starts_with("{{") {
            return Err("无法读取容器镜像名称".to_string());
        }
        let pulled = docker(&["pull", image_name], Duration::from_secs(600)).await;
        let message = clean_output(&pulled.message);
        return if pulled.ok {
            if message.is_empty() {
                Ok(format!("已拉取镜像 {image_name}"))
            } else {
                Ok(message)
            }
        } else {
            Err(with_docker_hint(message))
        };
    }
    let status = docker(
        &["inspect", "--format", "{{.State.Status}}", target],
        Duration::from_secs(30),
    )
    .await;
    if !status.ok {
        return Err(with_docker_hint(format!(
            "无法读取容器状态：{}",
            clean_output(&status.message)
        )));
    }
    let state = status.message.trim().trim_matches('"').to_ascii_lowercase();
    if action == "start" {
        if state == "running" {
            return Ok("容器已在运行，未重复启动".to_string());
        }
        if !matches!(state.as_str(), "exited" | "created" | "dead") {
            return Err(format!("容器状态为 {state}，未提交启动操作"));
        }
        let started = docker(&["start", target], Duration::from_secs(120)).await;
        let message = clean_output(&started.message);
        return if started.ok {
            if message.is_empty() {
                Ok("容器已启动".to_string())
            } else {
                Ok(message)
            }
        } else {
            Err(with_docker_hint(message))
        };
    }
    if state == "running" {
        let stopped = docker(&["stop", "-t", "30", target], Duration::from_secs(120)).await;
        let message = clean_output(&stopped.message);
        return if stopped.ok {
            if message.is_empty() {
                Ok("容器已停止".to_string())
            } else {
                Ok(message)
            }
        } else {
            Err(with_docker_hint(message))
        };
    }
    if matches!(state.as_str(), "exited" | "created" | "dead") {
        return Ok("容器已停止，未重复停止".to_string());
    }
    Err(format!("容器状态为 {state}，未提交停止操作"))
}

pub async fn execute_step(
    kind: &str,
    action: &str,
    target: &str,
    fnos: Option<&FnosConnection>,
) -> Result<String, String> {
    if !is_valid_id(target) {
        return Err("目标标识无效".to_string());
    }
    match kind {
        "app" => {
            if PROTECTED_APPS.contains(&target.to_ascii_lowercase().as_str()) {
                return Err("此应用是调度器或其必需组件".to_string());
            }
            if !matches!(action, "start" | "stop") {
                return Err("无效的应用操作".to_string());
            }
            execute_app(action, target, fnos).await
        }
        "container" => {
            if !matches!(action, "start" | "stop" | "pull") {
                return Err("无效的容器操作".to_string());
            }
            execute_container(action, target, fnos).await
        }
        _ => Err("目标类型已不再受支持，请编辑任务".to_string()),
    }
}

fn read_limited(path: &Path, limit: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() > 1 {
        let bytes = value.as_bytes();
        let first = bytes[0] as char;
        let last = bytes[bytes.len() - 1] as char;
        if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
            return value[1..value.len() - 1].trim().to_string();
        }
    }
    value.to_string()
}

fn parse_manifest_fields(text: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if matches!(
            key,
            "appname" | "display_name" | "ctl_stop" | "desktop_uidir" | "desktop_applaunchname"
        ) {
            fields.insert(key.to_string(), unquote(value));
        }
    }
    fields
}

fn translated_name(package: &Path, section: &str, key: &str) -> Option<String> {
    for locale in ["zh-CN", "zh_CN", "zh", "en-US", "en_US", "en"] {
        for base in [package.join("i18n"), package.join("target").join("i18n")] {
            let path = base.join(locale);
            let Some(text) = read_limited(&path, 64 * 1024) else {
                continue;
            };
            let mut current = "";
            for line in text.lines() {
                let line = line.trim().trim_start_matches('\u{feff}');
                if line.starts_with('[') && line.ends_with(']') {
                    current = &line[1..line.len() - 1];
                    continue;
                }
                if current.trim() != section {
                    continue;
                }
                if let Some((name, value)) = line.split_once('=') {
                    if name.trim() == key {
                        let value = unquote(value);
                        if !value.is_empty() && !value.contains("${") {
                            return Some(value);
                        }
                    }
                }
            }
        }
    }
    None
}

fn display_name(package: &Path, id: &str, label: &str) -> String {
    if !label.is_empty() && !label.contains("${") {
        return label.to_string();
    }
    if let Some(inner) = label
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
    {
        if let Some((section, key)) = inner.split_once('.') {
            if let Some(name) = translated_name(package, section, key) {
                return name;
            }
        }
    }
    let builtin = match id {
        "fygo-browser" => Some("Chrome 浏览器"),
        "trim.media" => Some("飞牛影视"),
        "trim.music" => Some("飞牛音乐"),
        "trim.preview" => Some("文件预览"),
        _ => None,
    };
    if let Some(name) = builtin {
        return name.to_string();
    }
    if let Some(inner) = label
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
    {
        if let Some((section, key)) = inner.split_once('.') {
            if let Some(name) = translated_name(package, section, key) {
                return name;
            }
        }
    }
    id.to_string()
}

/// Discovers installed fnOS applications from their manifests. Only metadata is
/// read; no other application's private files are scanned.
pub fn list_apps() -> Result<Vec<TargetItem>, String> {
    let root = apps_dir();
    let entries =
        std::fs::read_dir(&root).map_err(|_| "应用账号无法读取飞牛的已安装应用清单".to_string())?;
    let mut apps = Vec::new();
    for entry in entries.flatten() {
        let package = entry.path();
        let Some(id) = package
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        if !is_valid_id(&id)
            || PROTECTED_APPS.contains(&id.to_ascii_lowercase().as_str())
            || !package.is_dir()
        {
            continue;
        }
        let Some(manifest) = read_limited(&package.join("manifest"), 64 * 1024) else {
            continue;
        };
        let fields = parse_manifest_fields(&manifest);
        if fields.get("appname").map(String::as_str) != Some(id.as_str()) {
            continue;
        }
        if fields
            .get("ctl_stop")
            .is_some_and(|value| value.eq_ignore_ascii_case("false"))
        {
            continue;
        }
        let label = display_name(
            &package,
            &id,
            fields.get("display_name").map(String::as_str).unwrap_or(""),
        );
        apps.push(TargetItem {
            id,
            label: label.chars().take(128).collect(),
            state: None,
            image: None,
        });
    }
    apps.sort_by(|a, b| (a.label.to_lowercase(), &a.id).cmp(&(b.label.to_lowercase(), &b.id)));
    Ok(apps)
}

fn from_fnos(items: Vec<fnos::FnosTarget>) -> Vec<TargetItem> {
    items
        .into_iter()
        .map(|item| TargetItem {
            id: item.id,
            label: item.label,
            state: item.state,
            image: item.image,
        })
        .collect()
}

pub async fn app_states(
    ids: &[String],
    fnos_connection: Option<&FnosConnection>,
) -> Result<Vec<TargetItem>, String> {
    if let Some(connection) = fnos_connection.filter(|connection| connection.app_center) {
        return fnos::app_states(connection, ids).await.map(from_fnos);
    }
    let mut set = JoinSet::new();
    for id in ids {
        let id = id.clone();
        set.spawn(async move {
            let reply = app_status(&id).await;
            (id, reply)
        });
    }
    let mut items = Vec::new();
    let mut auth_failures = 0usize;
    while let Some(joined) = set.join_next().await {
        let Ok((id, reply)) = joined else {
            continue;
        };
        if !reply.ok && reply.message.contains(APP_NOT_FOUND) {
            return Err(APP_NOT_FOUND.to_string());
        }
        if !reply.ok && permission_denied(&reply.message) {
            auth_failures += 1;
        }
        let raw = reply.message.trim().to_ascii_lowercase();
        let state = match raw.as_str() {
            "running" if reply.ok => "running",
            "stopped" | "nostart" if reply.ok => "stopped",
            _ => "unknown",
        };
        items.push(TargetItem {
            id,
            label: String::new(),
            state: Some(state.to_string()),
            image: None,
        });
    }
    if auth_failures == ids.len() && !ids.is_empty() {
        return Err(APP_PERMISSION.to_string());
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

pub async fn list_containers(
    fnos_connection: Option<&FnosConnection>,
) -> Result<Vec<TargetItem>, String> {
    if let Some(connection) = fnos_connection.filter(|connection| connection.docker) {
        return fnos::list_containers(connection).await.map(from_fnos);
    }
    let result = docker(
        &["ps", "-a", "--no-trunc", "--format", "{{json .}}"],
        Duration::from_secs(30),
    )
    .await;
    if !result.ok {
        return Err(with_docker_hint(format!(
            "无法读取 Docker 容器列表：{}",
            clean_output(&result.message)
        )));
    }
    let mut items = Vec::new();
    for line in result.message.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let names = value.get("Names").and_then(Value::as_str).unwrap_or("");
        let Some(name) = names
            .split(',')
            .next()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let name = name.trim_start_matches('/');
        if !is_valid_id(name) {
            continue;
        }
        items.push(TargetItem {
            id: name.to_string(),
            label: name.to_string(),
            state: value
                .get("State")
                .and_then(Value::as_str)
                .map(str::to_string),
            image: value
                .get("Image")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    items.sort_by(|a, b| (a.label.to_lowercase(), &a.id).cmp(&(b.label.to_lowercase(), &b.id)));
    Ok(items)
}

pub async fn container_states(
    ids: &[String],
    fnos_connection: Option<&FnosConnection>,
) -> Result<Vec<TargetItem>, String> {
    if let Some(connection) = fnos_connection.filter(|connection| connection.docker) {
        return fnos::container_states(connection, ids)
            .await
            .map(from_fnos);
    }
    let mut set = JoinSet::new();
    for id in ids {
        let id = id.clone();
        set.spawn(async move {
            let reply = docker(
                &["inspect", "--format", "{{.State.Status}}", &id],
                Duration::from_secs(20),
            )
            .await;
            let state = if reply.ok {
                let raw = reply.message.trim().trim_matches('"').to_ascii_lowercase();
                match raw.as_str() {
                    "running" => "running".to_string(),
                    "exited" | "created" | "dead" => "stopped".to_string(),
                    "paused" => "paused".to_string(),
                    "restarting" => "restarting".to_string(),
                    other => other.to_string(),
                }
            } else {
                "unknown".to_string()
            };
            TargetItem {
                id,
                label: String::new(),
                state: Some(state),
                image: None,
            }
        });
    }
    let mut items = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(item) = joined {
            items.push(item);
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(items)
}

pub fn normalize_bark_server(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("请填写 Bark 服务器地址".to_string());
    }
    if raw.len() > 300 || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Bark 服务器地址无效".to_string());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "Bark 服务器地址无效".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Bark 服务器地址需以 http:// 或 https:// 开头".to_string());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Bark 服务器地址不能包含查询参数".to_string());
    }
    let normalized = raw.trim_end_matches('/').to_string();
    if normalized.ends_with("/push") {
        // Already a push endpoint.
    } else if parsed.path().trim_matches('/').is_empty() {
        // The push suffix is appended when sending.
    }
    if normalized.len() < 8 {
        return Err("Bark 服务器地址无效".to_string());
    }
    Ok(normalized)
}

pub fn validate_device_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("请填写 Bark 设备 Key".to_string());
    }
    if key.len() > 256 || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Bark 设备 Key 格式无效".to_string());
    }
    Ok(key.to_string())
}

pub fn send_bark(
    settings: &crate::store::BarkSettings,
    title: &str,
    body: &str,
) -> Result<(), String> {
    let base = normalize_bark_server(&settings.server_url)?;
    let key = validate_device_key(&settings.device_key)?;
    let url = if base.ends_with("/push") {
        base
    } else {
        format!("{base}/push")
    };
    let mut payload = json!({
        "device_key": key,
        "title": title,
        "body": body,
        "level": if settings.level.is_empty() { "active" } else { settings.level.as_str() },
    });
    if let Some(object) = payload.as_object_mut() {
        if !settings.group_name.is_empty() {
            object.insert(
                "group".to_string(),
                Value::String(settings.group_name.clone()),
            );
        }
        if !settings.icon.is_empty() {
            object.insert("icon".to_string(), Value::String(settings.icon.clone()));
        }
        if !settings.sound.is_empty() {
            object.insert("sound".to_string(), Value::String(settings.sound.clone()));
        }
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .redirects(0)
        .build();
    let response = match agent
        .post(&url)
        .set("Content-Type", "application/json; charset=utf-8")
        .send_json(payload)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!(
                "Bark 服务返回 HTTP {code}，请检查服务器地址和设备 Key"
            ));
        }
        Err(_) => return Err("Bark 连接失败，请检查服务器地址和 NAS 网络".to_string()),
    };
    let mut text = String::new();
    let _ = response.into_reader().take(4096).read_to_string(&mut text);
    if let Ok(value) = serde_json::from_str::<Value>(text.trim()) {
        if let Some(code) = value.get("code").and_then(Value::as_i64) {
            if code != 200 {
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("未接受消息");
                return Err(format!(
                    "Bark 服务未接受消息（{}）：{}",
                    code,
                    message.chars().take(80).collect::<String>()
                ));
            }
        }
    }
    Ok(())
}

fn sanitize_reason(reason: &str) -> String {
    let mut text = reason.to_string();
    let patterns = [
        (r"(?i)(https?://)[^\s/@]+@", "${1}[隐藏]@"),
        (r"(?i)(https?://[^\s?]+)\?\S+", "${1}?[隐藏]"),
        (
            r"(?i)(\b(?:password|secret|token|key)\s*[:=]\s*)\S+",
            "${1}[隐藏]",
        ),
    ];
    for (pattern, replacement) in patterns {
        if let Ok(regex) = Regex::new(pattern) {
            text = regex.replace_all(&text, replacement).into_owned();
        }
    }
    let count = text.chars().count();
    if count > 320 {
        text = text.chars().skip(count - 320).collect();
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        "执行失败".to_string()
    } else {
        trimmed.to_string()
    }
}

fn action_label(action: &str) -> &str {
    match action {
        "start" => "启动",
        "stop" => "停止",
        "pull" => "拉取镜像",
        "rebuild" => "重建容器",
        "update" => "有更新时重建",
        other => other,
    }
}

pub fn failure_text(
    task_name: &str,
    target: &str,
    action: &str,
    timestamp: &str,
    reason: &str,
) -> (String, String) {
    let title = "定时启停任务失败".to_string();
    let body = format!(
        "任务：{task_name}\n操作：{} {target}\n时间：{timestamp}\n原因：{}",
        action_label(action),
        sanitize_reason(reason)
    );
    (title, body)
}

/// Sends a failure notification when Bark is enabled. Delivery problems are
/// recorded in settings and never change the run result itself.
pub async fn notify_failure(
    plan: std::sync::Arc<Plan>,
    task_name: String,
    target: String,
    action: String,
    reason: String,
) {
    let settings = match plan.bark_settings() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("bark settings unavailable: {error}");
            return;
        }
    };
    if !settings.enabled || settings.device_key.is_empty() {
        return;
    }
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let (title, body) = failure_text(&task_name, &target, &action, &timestamp, &reason);
    let result = tokio::task::spawn_blocking(move || send_bark(&settings, &title, &body)).await;
    let outcome = match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("Bark 通知任务异常".to_string()),
    };
    match outcome {
        Ok(()) => {
            let _ = plan.record_bark_status(true, "发送成功");
        }
        Err(error) => {
            eprintln!("bark delivery failed: {error}");
            let _ = plan.record_bark_status(false, &error);
        }
    }
}
