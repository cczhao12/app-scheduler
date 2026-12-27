use crate::exec::{app_states, container_states, list_apps, list_containers, send_bark};
use crate::model::is_valid_id;
use crate::schedule::parse_local;
use crate::store::{Plan, VERSION};
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
    X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use chrono::Local;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const PREFIX: &str = "/app/fn-app-scheduler";

static INDEX_HTML: &str = include_str!("../web/index.html");
static STYLE_CSS: &str = include_str!("../web/style.css");
static UI_JS: &str = include_str!("../web/ui.js");
static VIEWS_JS: &str = include_str!("../web/views.js");
static EDITOR_JS: &str = include_str!("../web/editor.js");
static APP_JS: &str = include_str!("../web/app.js");
static ICON_PNG: &[u8] = include_bytes!("../web/icon.png");

#[derive(Clone)]
pub struct AppState {
    pub plan: Arc<Plan>,
    pub local_mode: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Owner {
    pub uid: String,
    pub username: Option<String>,
}

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad(message: impl Into<String>) -> Self {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        ApiError {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    fn from_store(message: String) -> Self {
        let status = if message.contains("数据库暂不可用") {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError { status, message }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = Json(json!({ "error": self.message })).into_response();
        *response.status_mut() = self.status;
        response
    }
}

fn header_single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let values: Vec<_> = headers.get_all(name).iter().collect();
    if values.len() != 1 {
        return None;
    }
    values[0].to_str().ok()
}

/// Validates the identity headers injected by the fnOS gateway. Admin access is
/// required, and duplicate identity headers are rejected.
pub fn gateway_owner(headers: &HeaderMap) -> Option<Owner> {
    if header_single(headers, "x-trim-isadmin") != Some("true") {
        return None;
    }
    let uid = header_single(headers, "x-trim-userid")?;
    if uid.is_empty() || uid.len() > 12 || !uid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let username = {
        let values: Vec<_> = headers.get_all("x-trim-username").iter().collect();
        if values.len() != 1 {
            None
        } else {
            let bytes = values[0].as_bytes();
            // The gateway may forward a UTF-8 display name either as raw bytes
            // or as a Latin-1 string; accept both representations.
            let decoded = match std::str::from_utf8(bytes) {
                Ok(value) => value.to_string(),
                Err(_) => bytes.iter().map(|byte| *byte as char).collect(),
            };
            let value = decoded.trim().to_string();
            let count = value.chars().count();
            (count > 0 && count <= 128 && value.chars().all(|c| !c.is_control())).then_some(value)
        }
    };
    Some(Owner {
        uid: uid.to_string(),
        username,
    })
}

async fn api_guard(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let owner = if state.local_mode {
        let uid = header_single(request.headers(), "x-trim-userid")
            .filter(|value| !value.is_empty() && value.len() <= 32)
            .unwrap_or("local")
            .to_string();
        Owner {
            uid,
            username: Some("本机调试".to_string()),
        }
    } else {
        match gateway_owner(request.headers()) {
            Some(owner) => owner,
            None => return ApiError::forbidden("请用飞牛管理员账号打开此应用").into_response(),
        }
    };
    if request.method() == Method::POST {
        let headers = request.headers();
        let guard = header_single(headers, "x-scheduler-request") == Some("1")
            || header_single(headers, "x-powerplan-request") == Some("1");
        let json_type = headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false);
        let cross_site = headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| matches!(value, "cross-site" | "same-site"));
        if !guard || !json_type || cross_site {
            return ApiError::forbidden("仅接受管理界面发出的操作").into_response();
        }
    }
    request.extensions_mut().insert(owner);
    next.run(request).await
}

fn asset_response(name: &str) -> Option<Response> {
    let (bytes, content_type): (&[u8], &str) = match name {
        "style.css" => (STYLE_CSS.as_bytes(), "text/css; charset=utf-8"),
        "ui.js" => (UI_JS.as_bytes(), "text/javascript; charset=utf-8"),
        "views.js" => (VIEWS_JS.as_bytes(), "text/javascript; charset=utf-8"),
        "editor.js" => (EDITOR_JS.as_bytes(), "text/javascript; charset=utf-8"),
        "app.js" => (APP_JS.as_bytes(), "text/javascript; charset=utf-8"),
        "icon.png" => (ICON_PNG, "image/png"),
        _ => return None,
    };
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Some(response)
}

async fn index() -> Response {
    let mut response = Response::new(Body::from(INDEX_HTML));
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn asset(Path(name): Path<String>) -> Response {
    asset_response(&name).unwrap_or_else(|| {
        let mut response = Response::new(Body::from("Not Found"));
        *response.status_mut() = StatusCode::NOT_FOUND;
        response
    })
}

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; \
             frame-ancestors 'self'; form-action 'none'",
        ),
    );
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

async fn health() -> Json<Value> {
    Json(json!({ "ok": true, "version": VERSION }))
}

async fn get_state(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<Json<Value>, ApiError> {
    let mut snapshot = state.plan.snapshot().map_err(ApiError::from_store)?;
    if let Some(object) = snapshot.as_object_mut() {
        object.insert("user".to_string(), json!(owner));
    }
    Ok(Json(snapshot))
}

async fn get_preview(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let after = match query.get("after") {
        Some(raw) if !raw.is_empty() => {
            let parsed = parse_local(raw).ok_or_else(|| ApiError::bad("预览时间无效"))?;
            let now = Local::now();
            if parsed < now - chrono::Duration::days(2) || parsed > now + chrono::Duration::days(2)
            {
                return Err(ApiError::bad("预览已过期，请刷新"));
            }
            Some(parsed)
        }
        _ => None,
    };
    state
        .plan
        .preview(after)
        .map(Json)
        .map_err(ApiError::from_store)
}

async fn get_bark(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    state
        .plan
        .bark_view()
        .map(Json)
        .map_err(ApiError::from_store)
}

async fn save_bark(
    State(state): State<AppState>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    state.plan.save_bark(&data).map_err(ApiError::from_store)?;
    state
        .plan
        .bark_view()
        .map(Json)
        .map_err(ApiError::from_store)
}

async fn test_bark(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let settings = state.plan.bark_settings().map_err(ApiError::from_store)?;
    let result = tokio::task::spawn_blocking(move || {
        send_bark(
            &settings,
            "定时启停测试通知",
            "Bark 通知已配置成功，任务失败时会在这里提醒你。",
        )
    })
    .await
    .unwrap_or_else(|_| Err("测试通知任务异常".to_string()));
    match result {
        Ok(()) => {
            let _ = state.plan.record_bark_status(true, "发送成功");
        }
        Err(error) => {
            let _ = state.plan.record_bark_status(false, &error);
        }
    }
    state
        .plan
        .bark_view()
        .map(Json)
        .map_err(ApiError::from_store)
}

async fn get_targets(
    State(_state): State<AppState>,
    Path(kind): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let items = match kind.as_str() {
        "app" => list_apps(),
        "container" => list_containers().await,
        _ => return Err(ApiError::bad("不支持的目标类型")),
    };
    Ok(Json(match items {
        Ok(items) => json!({ "ok": true, "items": items }),
        Err(message) => json!({ "ok": false, "message": message }),
    }))
}

async fn get_target_states(
    State(state): State<AppState>,
    Path(kind): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.plan.snapshot().map_err(ApiError::from_store)?;
    let mut ids: Vec<String> = snapshot
        .get("tasks")
        .and_then(Value::as_array)
        .map(|tasks| {
            tasks
                .iter()
                .flat_map(|task| {
                    task.get("steps")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                })
                .filter(|step| step.get("kind").and_then(Value::as_str) == Some(kind.as_str()))
                .filter_map(|step| {
                    step.get("target")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .filter(|target| is_valid_id(target))
                .collect::<HashSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    ids.sort();
    if ids.is_empty() {
        return Ok(Json(json!({ "items": [] })));
    }
    let items = match kind.as_str() {
        "app" => app_states(&ids).await.map_err(ApiError::from_store)?,
        "container" => container_states(&ids).await.map_err(ApiError::from_store)?,
        _ => return Err(ApiError::bad("不支持的目标类型")),
    };
    Ok(Json(json!({ "items": items })))
}

fn parse_id(raw: &str) -> Result<i64, ApiError> {
    raw.parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| ApiError::bad("找不到此任务"))
}

async fn create_task(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let id = state
        .plan
        .save_task(&owner.uid, &data, None)
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn edit_task(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(raw_id): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&raw_id)?;
    state
        .plan
        .save_task(&owner.uid, &data, Some(id))
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_task(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&raw_id)?;
    state.plan.delete_task(id).map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn enable_task(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&raw_id)?;
    let enabled = data
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| ApiError::bad("状态无效"))?;
    state
        .plan
        .set_enabled(id, enabled)
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn run_task(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(raw_id): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&raw_id)?;
    let trigger = data
        .get("trigger_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    state
        .plan
        .manual(id, &owner.uid, trigger)
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn timing_task(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&raw_id)?;
    let action = data
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::bad("无法识别此临时操作"))?;
    let until = data.get("until").and_then(Value::as_str);
    state
        .plan
        .set_timing(id, action, until)
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "id": id })))
}

async fn export_plans(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    state
        .plan
        .export_plans()
        .map(Json)
        .map_err(ApiError::from_store)
}

async fn import_plans(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let count = state
        .plan
        .import_plans(&data, &owner.uid)
        .map_err(ApiError::from_store)?;
    Ok(Json(json!({ "count": count })))
}

fn api_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/state", get(get_state))
        .route("/preview", get(get_preview))
        .route("/bark", get(get_bark).post(save_bark))
        .route("/bark/test", post(test_bark))
        .route("/targets/{kind}", get(get_targets))
        .route("/target-states/{kind}", get(get_target_states))
        .route("/tasks", post(create_task))
        .route("/tasks/{id}/edit", post(edit_task))
        .route("/tasks/{id}/delete", post(delete_task))
        .route("/tasks/{id}/run", post(run_task))
        .route("/tasks/{id}/enabled", post(enable_task))
        .route("/tasks/{id}/timing", post(timing_task))
        .route("/plans/export", get(export_plans))
        .route("/plans/import", post(import_plans))
        .layer(middleware::from_fn_with_state(state, api_guard))
}

pub fn app_router(state: AppState) -> Router {
    let mut router = Router::new()
        .route("/", get(index))
        .route(
            PREFIX,
            get(|| async { Redirect::permanent(&format!("{PREFIX}/")) }),
        )
        .route(&format!("{PREFIX}/"), get(index))
        .route("/assets/{name}", get(asset))
        .route(&format!("{PREFIX}/assets/{{name}}"), get(asset))
        .route("/icon.png", get(icon))
        .route(&format!("{PREFIX}/icon.png"), get(icon));
    router = router
        .nest("/api", api_router(state.clone()))
        .nest(&format!("{PREFIX}/api"), api_router(state.clone()));
    router
        .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn icon() -> Response {
    let mut response = Response::new(Body::from(ICON_PNG));
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}
