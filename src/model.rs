use crate::schedule::{daily_window, selected_steps};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const MAX_STEPS: usize = 16;
pub const MAX_TRIGGERS: usize = 12;
pub const MAX_TIMES: usize = 12;
pub const MAX_TASKS: i64 = 200;
pub const PROTECTED_APPS: [&str; 2] = ["fn-app-scheduler", "python312"];

pub const KIND_IKUAI_REASON: &str = "原任务包含已移除的爱快端口映射步骤，请编辑或删除此任务";
pub const KIND_REBUILD_REASON: &str = "旧版 Docker 重建步骤不再受支持，请编辑任务并停用该步骤";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Trigger {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub times: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Step {
    pub kind: String,
    pub target: String,
    pub action: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub trigger_ids: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Workflow {
    #[serde(default)]
    pub triggers: Vec<Trigger>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub resume_on_boot: bool,
}

#[derive(Clone, Debug)]
pub struct ValidatedPlan {
    pub name: String,
    pub enabled: bool,
    pub workflow: Workflow,
}

#[derive(Clone, Debug)]
pub struct TaskRecord {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub target: String,
    pub action: String,
    pub time: String,
    pub days_mask: i64,
    pub enabled: bool,
    pub owner: String,
    pub last_run: Option<String>,
    pub workflow: Workflow,
    pub pause_until: Option<String>,
    pub skip_slot: Option<String>,
    pub block_reason: Option<String>,
}

pub fn is_valid_id(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    value.len() <= 128 && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub fn is_valid_clock(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
        && (bytes[0] - b'0') * 10 + (bytes[1] - b'0') < 24
        && (bytes[3] - b'0') * 10 + (bytes[4] - b'0') < 60
}

pub fn is_valid_date(value: &str) -> bool {
    if value.len() != 10 || value.as_bytes()[4] != b'-' || value.as_bytes()[7] != b'-' {
        return false;
    }
    match NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        Ok(date) => {
            (1970..=9998).contains(&chrono::Datelike::year(&date))
                && date.format("%Y-%m-%d").to_string() == value
        }
        Err(_) => false,
    }
}

pub fn legacy_workflow(
    time: &str,
    days_mask: i64,
    kind: &str,
    target: &str,
    action: &str,
) -> Workflow {
    let days: Vec<u32> = (0..7).filter(|day| days_mask & (1 << day) != 0).collect();
    Workflow {
        triggers: vec![Trigger {
            id: "weekly".to_string(),
            kind: "weekly".to_string(),
            minutes: None,
            times: vec![time.to_string()],
            time_ids: None,
            days: Some(days),
            date: None,
        }],
        steps: vec![Step {
            kind: kind.to_string(),
            target: target.to_string(),
            action: action.to_string(),
            enabled: true,
            trigger_ids: vec![],
        }],
        resume_on_boot: false,
    }
}

/// Explains why a task imported from an older version cannot run until it is edited.
pub fn block_reason(workflow: &Workflow) -> Option<String> {
    let mut removed_ikuai = false;
    let mut unsupported_rebuild = false;
    let mut unsupported_kind = false;
    for step in workflow.steps.iter().filter(|step| step.enabled) {
        match step.kind.as_str() {
            "app" => {
                if !matches!(step.action.as_str(), "start" | "stop") {
                    unsupported_kind = true;
                }
            }
            "container" => {
                if matches!(step.action.as_str(), "rebuild" | "update") {
                    unsupported_rebuild = true;
                } else if !matches!(step.action.as_str(), "start" | "stop" | "pull") {
                    unsupported_kind = true;
                }
            }
            "ikuai" => removed_ikuai = true,
            _ => unsupported_kind = true,
        }
    }
    if removed_ikuai {
        Some(KIND_IKUAI_REASON.to_string())
    } else if unsupported_rebuild {
        Some(KIND_REBUILD_REASON.to_string())
    } else if unsupported_kind {
        Some("任务包含无法识别的步骤，请编辑后保存".to_string())
    } else {
        None
    }
}

fn valid_days(values: Option<Vec<u32>>, first: u32, last: u32) -> Result<Vec<u32>, String> {
    let mut days = values.ok_or_else(|| "请选择执行日".to_string())?;
    if days.is_empty() || days.len() > (last - first + 1) as usize {
        return Err("请选择执行日".to_string());
    }
    if days.iter().any(|day| *day < first || *day > last) {
        return Err("请选择执行日".to_string());
    }
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

fn validate_trigger(raw: Trigger) -> Result<Trigger, String> {
    if !is_valid_id(&raw.id) {
        return Err("执行时间标识无效".to_string());
    }
    match raw.kind.as_str() {
        "interval" => {
            let minutes = raw
                .minutes
                .ok_or_else(|| "间隔应为 1 至 10080 分钟".to_string())?;
            if !(1..=10080).contains(&minutes) {
                return Err("间隔应为 1 至 10080 分钟".to_string());
            }
            Ok(Trigger {
                id: raw.id,
                kind: "interval".to_string(),
                minutes: Some(minutes),
                times: vec![],
                time_ids: None,
                days: None,
                date: None,
            })
        }
        mode @ ("weekly" | "monthly" | "once") => {
            if raw.times.is_empty() || raw.times.len() > MAX_TIMES {
                return Err("每条规则请选择 1 至 12 个有效时间".to_string());
            }
            if raw.times.iter().any(|clock| !is_valid_clock(clock)) {
                return Err("每条规则请选择 1 至 12 个有效时间".to_string());
            }
            let (times, time_ids) = match raw.time_ids {
                None => {
                    let mut times = raw.times.clone();
                    times.sort();
                    times.dedup();
                    (times, None)
                }
                Some(ids) => {
                    if ids.len() != raw.times.len() || ids.iter().any(|key| !is_valid_id(key)) {
                        return Err("规则内的时间标识无效".to_string());
                    }
                    let unique: HashSet<&String> = raw.times.iter().collect();
                    if unique.len() != raw.times.len() {
                        return Err("同一条规则里的时间不能重复".to_string());
                    }
                    let mut pairs: Vec<(String, String)> =
                        raw.times.into_iter().zip(ids.into_iter()).collect();
                    pairs.sort_by(|a, b| a.0.cmp(&b.0));
                    let (times, ids): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
                    (times, Some(ids))
                }
            };
            let mut trigger = Trigger {
                id: raw.id,
                kind: mode.to_string(),
                minutes: None,
                times,
                time_ids,
                days: None,
                date: None,
            };
            match mode {
                "weekly" => trigger.days = Some(valid_days(raw.days, 0, 6)?),
                "monthly" => trigger.days = Some(valid_days(raw.days, 1, 31)?),
                _ => {
                    let date = raw.date.ok_or_else(|| "请选择执行日期".to_string())?;
                    if !is_valid_date(&date) {
                        return Err("请选择有效的执行日期".to_string());
                    }
                    trigger.date = Some(date);
                }
            }
            Ok(trigger)
        }
        _ => Err("请选择执行周期".to_string()),
    }
}

fn validate_step(raw: Step, keys: &HashSet<String>) -> Result<Step, String> {
    let kind = raw.kind.as_str();
    if !matches!(kind, "app" | "container") {
        if kind == "ikuai" {
            return Err("爱快端口映射模块已移除，请选择飞牛应用或 Docker 容器".to_string());
        }
        return Err("请选择目标类型".to_string());
    }
    let action = raw.action.as_str();
    let allowed: &[&str] = if kind == "container" {
        &["start", "stop", "pull"]
    } else {
        &["start", "stop"]
    };
    if !allowed.contains(&action) {
        return Err("请选择有效的动作".to_string());
    }
    if !is_valid_id(&raw.target) {
        return Err("请从列表选择目标".to_string());
    }
    if kind == "app" && PROTECTED_APPS.contains(&raw.target.to_ascii_lowercase().as_str()) {
        return Err("此应用是调度器或其必需组件".to_string());
    }
    if raw.trigger_ids.len() > keys.len() || raw.trigger_ids.iter().any(|key| !keys.contains(key)) {
        return Err("子任务的执行时间已不存在".to_string());
    }
    let mut trigger_ids = Vec::new();
    for key in raw.trigger_ids {
        if !trigger_ids.contains(&key) {
            trigger_ids.push(key);
        }
    }
    Ok(Step {
        kind: kind.to_string(),
        target: raw.target,
        action: action.to_string(),
        enabled: raw.enabled,
        trigger_ids,
    })
}

fn legacy_to_modern(data: &Value) -> Result<Value, String> {
    if data.get("triggers").is_some() || data.get("steps").is_some() {
        return Ok(data.clone());
    }
    let days_mask = data
        .get("days")
        .and_then(Value::as_i64)
        .ok_or_else(|| "请设置执行周期".to_string())?;
    let time = data
        .get("time")
        .and_then(Value::as_str)
        .ok_or_else(|| "请填写执行时间".to_string())?;
    let days: Vec<u32> = (0..7).filter(|day| days_mask & (1 << day) != 0).collect();
    let mut plan = data.clone();
    let object = plan
        .as_object_mut()
        .ok_or_else(|| "请求格式不正确".to_string())?;
    object.insert(
        "triggers".to_string(),
        serde_json::json!([{
            "id": "weekly", "type": "weekly", "days": days, "times": [time]
        }]),
    );
    let mut step = serde_json::Map::new();
    for key in ["kind", "target", "action"] {
        if let Some(value) = object.get(key) {
            step.insert(key.to_string(), value.clone());
        }
    }
    step.insert("trigger_ids".to_string(), serde_json::json!([]));
    step.insert("enabled".to_string(), serde_json::json!(true));
    object.insert("steps".to_string(), Value::Array(vec![Value::Object(step)]));
    object.remove("workflow");
    Ok(plan)
}

/// Validates a JSON plan and returns its normalized form. The accepted shape is
/// compatible with the upstream project's workflow format, including legacy
/// single-action rows and per-clock `time_ids`.
pub fn validate_plan(data: &Value) -> Result<ValidatedPlan, String> {
    if !data.is_object() {
        return Err("请求格式不正确".to_string());
    }
    let modern = legacy_to_modern(data)?;
    let name = modern
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let name_len = name.chars().count();
    if !(1..=60).contains(&name_len) {
        return Err("任务名称应为 1 到 60 个字符".to_string());
    }
    let enabled = modern
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "启用状态无效".to_string())?;
    let raw_triggers: Vec<Trigger> = modern
        .get("triggers")
        .cloned()
        .ok_or_else(|| "执行时间规则格式无效".to_string())
        .and_then(|value| {
            serde_json::from_value(value).map_err(|_| "执行时间规则格式无效".to_string())
        })?;
    let raw_steps: Vec<Step> = modern
        .get("steps")
        .cloned()
        .ok_or_else(|| "子任务格式无效".to_string())
        .and_then(|value| {
            serde_json::from_value(value).map_err(|_| "子任务格式无效".to_string())
        })?;
    if raw_triggers.len() > MAX_TRIGGERS {
        return Err("最多添加 12 条执行时间规则".to_string());
    }
    if raw_steps.is_empty() || raw_steps.len() > MAX_STEPS {
        return Err("请添加 1 至 16 个子任务".to_string());
    }
    let triggers: Vec<Trigger> = raw_triggers
        .into_iter()
        .map(validate_trigger)
        .collect::<Result<_, _>>()?;
    let mut keys = HashSet::new();
    for rule in &triggers {
        if !keys.insert(rule.id.clone()) {
            return Err("执行时间标识重复".to_string());
        }
        if let Some(ids) = &rule.time_ids {
            for key in ids {
                if !keys.insert(key.clone()) {
                    return Err("执行时间标识重复".to_string());
                }
            }
        }
    }
    let steps: Vec<Step> = raw_steps
        .into_iter()
        .map(|step| validate_step(step, &keys))
        .collect::<Result<_, _>>()?;
    for rule in &triggers {
        if let Some(ids) = &rule.time_ids {
            for (clock, key) in rule.times.iter().zip(ids.iter()) {
                let active: HashSet<String> = [rule.id.clone(), key.clone()].into_iter().collect();
                if selected_steps(&steps, Some(&active), true).is_empty() {
                    return Err(format!("规则中的 {clock} 还没有分配子任务"));
                }
            }
        } else {
            let active: HashSet<String> = [rule.id.clone()].into_iter().collect();
            if selected_steps(&steps, Some(&active), true).is_empty() {
                return Err("每条执行规则至少要分配一个子任务".to_string());
            }
        }
    }
    let resume_on_boot = match modern.get("resume_on_boot") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        _ => return Err("开机恢复设置无效".to_string()),
    };
    let workflow = Workflow {
        triggers,
        steps,
        resume_on_boot,
    };
    if resume_on_boot && daily_window(&workflow).is_none() {
        return Err("开机恢复需要同一目标的每天启动和每天停止各一条".to_string());
    }
    Ok(ValidatedPlan {
        name,
        enabled,
        workflow,
    })
}
