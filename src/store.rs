use crate::exec::clean_output;
use crate::fnos::{self, FnosConnection};
use crate::model::{
    block_reason, legacy_workflow, validate_plan, Step, TaskRecord, Workflow, MAX_TASKS,
};
use crate::schedule::{
    held, iso, manual_keys, matching_keys, next_scheduled, parse_local, preview_events,
    recovery_step, selected_steps, slot_key,
};
use chrono::{DateTime, Duration, Local, NaiveDateTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration as StdDuration;
use tokio::sync::Notify;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DB_ERROR: &str = "任务数据库暂不可用，请稍后再试";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepResult {
    pub kind: String,
    pub target: String,
    pub action: String,
    #[serde(default = "queued_state")]
    pub state: String,
    #[serde(default)]
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

fn queued_state() -> String {
    "queued".to_string()
}

#[derive(Clone, Debug)]
pub struct RunWork {
    pub id: i64,
    pub name: String,
    pub results: Vec<StepResult>,
}

#[derive(Clone, Debug)]
pub struct BarkSettings {
    pub enabled: bool,
    pub server_url: String,
    pub device_key: String,
    pub group_name: String,
    pub icon: String,
    pub level: String,
    pub sound: String,
    pub last_ok: Option<bool>,
    pub last_message: String,
    pub last_at: String,
}

pub struct Plan {
    db: Mutex<Connection>,
    pub work: Notify,
}

fn dbe(error: rusqlite::Error) -> String {
    eprintln!("database error: {error}");
    DB_ERROR.to_string()
}

fn column_exists(tx: &Transaction<'_>, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut statement = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn create_schema(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tasks (
            id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, kind TEXT NOT NULL,
            target TEXT NOT NULL, action TEXT NOT NULL, time TEXT NOT NULL,
            days INTEGER NOT NULL, enabled INTEGER NOT NULL, owner TEXT NOT NULL,
            last_run TEXT, workflow TEXT
        );
        CREATE TABLE IF NOT EXISTS runs (
            id INTEGER PRIMARY KEY, task_id INTEGER NOT NULL, name TEXT NOT NULL,
            kind TEXT NOT NULL, target TEXT NOT NULL, action TEXT NOT NULL,
            slot TEXT, queued TEXT NOT NULL, owner TEXT NOT NULL, state TEXT NOT NULL,
            message TEXT NOT NULL DEFAULT '', UNIQUE(task_id, slot)
        );
        CREATE INDEX IF NOT EXISTS runs_state ON runs(state, id);
        CREATE TABLE IF NOT EXISTS seen (
            task_id INTEGER NOT NULL, slot TEXT NOT NULL, PRIMARY KEY(task_id, slot)
        );
        CREATE TABLE IF NOT EXISTS task_timing (
            task_id INTEGER PRIMARY KEY, pause_until TEXT, skip_slot TEXT
        );
        CREATE TABLE IF NOT EXISTS scheduler_state (
            key TEXT PRIMARY KEY, value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS bark_settings (
            id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL DEFAULT 0,
            server_url TEXT NOT NULL DEFAULT 'https://api.day.app',
            device_key TEXT NOT NULL DEFAULT '', group_name TEXT NOT NULL DEFAULT '',
            icon TEXT NOT NULL DEFAULT '', level TEXT NOT NULL DEFAULT 'active',
            sound TEXT NOT NULL DEFAULT '', last_ok INTEGER,
            last_message TEXT NOT NULL DEFAULT '', last_at TEXT NOT NULL DEFAULT ''
        );
        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY, value TEXT NOT NULL
        );",
    )?;
    for (column, kind) in [("last_run", "TEXT"), ("workflow", "TEXT")] {
        if !column_exists(tx, "tasks", column)? {
            tx.execute(&format!("ALTER TABLE tasks ADD COLUMN {column} {kind}"), [])?;
        }
    }
    for (column, kind) in [
        ("results", "TEXT"),
        ("started_at", "TEXT"),
        ("finished_at", "TEXT"),
        ("elapsed_ms", "INTEGER"),
    ] {
        if !column_exists(tx, "runs", column)? {
            tx.execute(&format!("ALTER TABLE runs ADD COLUMN {column} {kind}"), [])?;
        }
    }
    // Remove credentials and configuration left behind by upstream features that
    // this edition does not use. The fnOS authorization written below uses its
    // own `fnos_connection` key and its tokens live in the CLI session directory.
    tx.execute_batch(
        "DROP TABLE IF EXISTS notification_preferences;
         DROP TABLE IF EXISTS notification_destinations;
         DROP TABLE IF EXISTS ikuai_connection;
         DELETE FROM scheduler_state WHERE key='docker_connection';
         INSERT OR IGNORE INTO bark_settings(id) VALUES (1);
         INSERT OR REPLACE INTO meta(key,value) VALUES ('schema_version','1');",
    )?;
    Ok(())
}

fn row_workflow(
    raw: Option<String>,
    time: &str,
    days: i64,
    kind: &str,
    target: &str,
    action: &str,
) -> Workflow {
    raw.and_then(|text| serde_json::from_str::<Workflow>(&text).ok())
        .unwrap_or_else(|| legacy_workflow(time, days, kind, target, action))
}

fn load_tasks(conn: &Connection) -> rusqlite::Result<Vec<TaskRecord>> {
    let mut statement = conn.prepare(
        "SELECT t.id,t.name,t.kind,t.target,t.action,t.time,t.days,t.enabled,t.owner,t.last_run,
                t.workflow,tt.pause_until,tt.skip_slot
         FROM tasks t LEFT JOIN task_timing tt ON tt.task_id=t.id
         ORDER BY t.time, t.id",
    )?;
    let rows = statement.query_map([], |row| {
        let time: String = row.get(5)?;
        let days: i64 = row.get(6)?;
        let kind: String = row.get(2)?;
        let target: String = row.get(3)?;
        let action: String = row.get(4)?;
        let workflow = row_workflow(row.get(10)?, &time, days, &kind, &target, &action);
        let reason = block_reason(&workflow);
        Ok(TaskRecord {
            id: row.get(0)?,
            name: row.get(1)?,
            kind,
            target,
            action,
            time,
            days_mask: days,
            enabled: row.get::<_, i64>(7)? != 0,
            owner: row.get(8)?,
            last_run: row.get(9)?,
            workflow,
            pause_until: row.get(11)?,
            skip_slot: row.get(12)?,
            block_reason: reason,
        })
    })?;
    rows.collect()
}

fn load_seen(conn: &Connection) -> rusqlite::Result<HashSet<(i64, String)>> {
    let mut statement = conn.prepare("SELECT task_id, slot FROM seen")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut seen = HashSet::new();
    for row in rows {
        seen.insert(row?);
    }
    Ok(seen)
}

fn load_runs(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut statement = conn.prepare(
        "SELECT id,task_id,name,kind,target,action,slot,queued,owner,state,message,results,
                started_at,finished_at,elapsed_ms
         FROM runs ORDER BY id DESC LIMIT 100",
    )?;
    let rows = statement.query_map([], |row| {
        let mut results: Vec<StepResult> = row
            .get::<_, Option<String>>(11)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let state: String = row.get(9)?;
        let raw_message: String = row.get(10)?;
        let message = clean_output(&raw_message);
        if state == "unknown" || state == "skipped" {
            for step in &mut results {
                if step.state == "running" {
                    step.state = "unknown".to_string();
                }
                if step.state == "queued" {
                    step.state = "skipped".to_string();
                }
                if (step.state == "skipped" || step.state == "unknown") && step.message.is_empty() {
                    step.message = message.clone();
                }
            }
        }
        let mut state = state;
        if state == "success"
            && row.get::<_, String>(3)? == "app"
            && message.to_lowercase().contains("[error]")
        {
            state = "failure".to_string();
        }
        Ok(json!({
            "id": row.get::<_, i64>(0)?,
            "task_id": row.get::<_, i64>(1)?,
            "name": row.get::<_, String>(2)?,
            "kind": row.get::<_, String>(3)?,
            "target": row.get::<_, String>(4)?,
            "action": row.get::<_, String>(5)?,
            "slot": row.get::<_, Option<String>>(6)?,
            "queued": row.get::<_, String>(7)?,
            "owner": row.get::<_, String>(8)?,
            "state": state,
            "message": message,
            "results": results,
            "started_at": row.get::<_, Option<String>>(12)?,
            "finished_at": row.get::<_, Option<String>>(13)?,
            "elapsed_ms": row.get::<_, Option<i64>>(14)?,
        }))
    })?;
    rows.collect()
}

fn write_task_values(
    name: &str,
    enabled: bool,
    workflow: &Workflow,
    owner: &str,
) -> (
    String,
    String,
    String,
    String,
    String,
    i64,
    bool,
    String,
    String,
) {
    let first = &workflow.steps[0];
    let weekly = workflow.triggers.iter().find(|rule| rule.kind == "weekly");
    let clock = weekly
        .and_then(|rule| rule.times.first())
        .cloned()
        .unwrap_or_default();
    let days: i64 = weekly
        .and_then(|rule| rule.days.as_ref())
        .map(|days| days.iter().fold(0i64, |mask, day| mask | (1i64 << day)))
        .unwrap_or(0);
    let workflow_json = serde_json::to_string(workflow).unwrap_or_else(|_| "{}".to_string());
    (
        name.to_string(),
        first.kind.clone(),
        first.target.clone(),
        first.action.clone(),
        clock,
        days,
        enabled,
        owner.to_string(),
        workflow_json,
    )
}

impl Plan {
    pub fn open(path: &Path) -> Result<Plan, String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建数据目录：{error}"))?;
            }
        }
        // The authorized fnOS CLI session lives next to the database
        // (`$TRIM_PKGVAR/fnos-cli`), never inside the database itself.
        let fnos_dir = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join("fnos-cli"),
            _ => std::path::PathBuf::from("fnos-cli"),
        };
        fnos::set_config_dir(fnos_dir);
        let mut conn = Connection::open(path).map_err(dbe)?;
        conn.busy_timeout(StdDuration::from_secs(10)).map_err(dbe)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .map_err(dbe)?;
        {
            let tx = conn.transaction().map_err(dbe)?;
            create_schema(&tx).map_err(dbe)?;
            tx.commit().map_err(dbe)?;
        }
        // A run interrupted by a restart is never replayed silently.
        conn.execute(
            "UPDATE runs SET state='skipped', message='服务重启，未补跑' WHERE state='queued'",
            [],
        )
        .map_err(dbe)?;
        conn.execute(
            "UPDATE runs SET state='unknown', message='服务中断，请检查目标状态' WHERE state='running'",
            [],
        )
        .map_err(dbe)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(Plan {
            db: Mutex::new(conn),
            work: Notify::new(),
        })
    }

    pub fn snapshot(&self) -> Result<Value, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let now = Local::now();
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let seen = load_seen(&conn).map_err(dbe)?;
        let runs = load_runs(&conn).map_err(dbe)?;
        let mut task_rows = Vec::new();
        for task in &tasks {
            let next_run = next_scheduled(task, now, &seen).map(iso);
            let pause_until = task
                .pause_until
                .as_deref()
                .and_then(parse_local)
                .filter(|pause| *pause > now)
                .map(|pause| iso(pause));
            let now_slot = slot_key(now);
            let skip_slot = task
                .skip_slot
                .as_deref()
                .filter(|slot| *slot >= now_slot.as_str())
                .map(str::to_string);
            let days: Vec<u32> = (0..7)
                .filter(|day| task.days_mask & (1 << day) != 0)
                .collect();
            task_rows.push(json!({
                "id": task.id,
                "name": task.name,
                "kind": task.kind,
                "target": task.target,
                "action": task.action,
                "time": task.time,
                "days": days,
                "enabled": task.enabled,
                "owner": task.owner,
                "last_run": task.last_run,
                "triggers": task.workflow.triggers,
                "steps": task.workflow.steps,
                "resume_on_boot": task.workflow.resume_on_boot,
                "block_reason": task.block_reason,
                "blocked": task.block_reason.is_some(),
                "pause_until": pause_until,
                "skip_slot": skip_slot,
                "next_run": next_run,
            }));
        }
        let fnos = match self.fnos_connection_locked(&conn) {
            Ok(Some(connection)) => connection.view(),
            _ => fnos::disconnected_view(),
        };
        Ok(json!({
            "tasks": task_rows,
            "runs": runs,
            "clock": iso(now),
            "version": VERSION,
            "fnos": fnos,
        }))
    }

    pub fn preview(&self, after: Option<DateTime<Local>>) -> Result<Value, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let now = Local::now();
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let seen = load_seen(&conn).map_err(dbe)?;
        Ok(preview_events(&tasks, now, &seen, after))
    }

    pub fn save_task(
        &self,
        owner: &str,
        data: &Value,
        task_id: Option<i64>,
    ) -> Result<i64, String> {
        let validated = validate_plan(data)?;
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let values = write_task_values(
            &validated.name,
            validated.enabled,
            &validated.workflow,
            owner,
        );
        let id = match task_id {
            None => {
                let count: i64 = tx
                    .query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
                    .map_err(dbe)?;
                if count >= MAX_TASKS {
                    return Err("计划数量上限为 200".to_string());
                }
                tx.execute(
                    "INSERT INTO tasks (name,kind,target,action,time,days,enabled,owner,workflow)
                     VALUES (?,?,?,?,?,?,?,?,?)",
                    params![
                        values.0,
                        values.1,
                        values.2,
                        values.3,
                        values.4,
                        values.5,
                        values.6 as i64,
                        values.7,
                        values.8
                    ],
                )
                .map_err(dbe)?;
                tx.last_insert_rowid()
            }
            Some(id) => {
                let changed = tx
                    .execute(
                        "UPDATE tasks SET name=?,kind=?,target=?,action=?,time=?,days=?,enabled=?,owner=?,workflow=?
                         WHERE id=?",
                        params![
                            values.0, values.1, values.2, values.3, values.4, values.5,
                            values.6 as i64, values.7, values.8, id
                        ],
                    )
                    .map_err(dbe)?;
                if changed == 0 {
                    return Err("找不到此任务".to_string());
                }
                tx.execute(
                    "UPDATE runs SET state='skipped', message='任务已变更'
                     WHERE task_id=? AND state='queued'",
                    params![id],
                )
                .map_err(dbe)?;
                id
            }
        };
        tx.commit().map_err(dbe)?;
        Ok(id)
    }

    pub fn delete_task(&self, task_id: i64) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let changed = tx
            .execute("DELETE FROM tasks WHERE id=?", params![task_id])
            .map_err(dbe)?;
        if changed == 0 {
            return Err("找不到此任务".to_string());
        }
        tx.execute(
            "UPDATE runs SET state='skipped', message='任务已删除'
             WHERE task_id=? AND state='queued'",
            params![task_id],
        )
        .map_err(dbe)?;
        tx.execute("DELETE FROM task_timing WHERE task_id=?", params![task_id])
            .map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        Ok(())
    }

    pub fn set_enabled(&self, task_id: i64, enabled: bool) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let changed = tx
            .execute(
                "UPDATE tasks SET enabled=? WHERE id=?",
                params![enabled as i64, task_id],
            )
            .map_err(dbe)?;
        if changed == 0 {
            return Err("找不到此任务".to_string());
        }
        if !enabled {
            tx.execute(
                "UPDATE runs SET state='skipped', message='任务已停用'
                 WHERE task_id=? AND slot IS NOT NULL AND state='queued'",
                params![task_id],
            )
            .map_err(dbe)?;
        }
        tx.commit().map_err(dbe)?;
        Ok(())
    }

    pub fn set_timing(
        &self,
        task_id: i64,
        action: &str,
        until: Option<&str>,
    ) -> Result<(), String> {
        let now = Local::now();
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let seen = load_seen(&conn).map_err(dbe)?;
        let task = tasks
            .iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| "找不到此任务".to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let mut pause = task.pause_until.clone();
        let mut skip = task.skip_slot.clone();
        match action {
            "pause" => {
                let value = until.ok_or_else(|| "请填写恢复日期和时间".to_string())?;
                if value.len() != 16 || !value.contains('T') {
                    return Err("请填写恢复日期和时间".to_string());
                }
                let naive = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
                    .map_err(|_| "请填写恢复日期和时间".to_string())?;
                let resume = match Local.from_local_datetime(&naive) {
                    chrono::LocalResult::Single(value) => value,
                    chrono::LocalResult::Ambiguous(first, _) => first,
                    chrono::LocalResult::None => return Err("请填写恢复日期和时间".to_string()),
                };
                if resume.format("%Y-%m-%dT%H:%M").to_string() != value || resume <= now {
                    return Err("恢复时间必须晚于当前 NAS 时间".to_string());
                }
                pause = Some(iso(resume));
                tx.execute(
                    "UPDATE runs SET state='skipped', message='计划已暂停'
                     WHERE task_id=? AND slot IS NOT NULL AND state='queued'",
                    params![task_id],
                )
                .map_err(dbe)?;
            }
            "resume" => pause = None,
            "undo" => skip = None,
            "skip" => {
                if skip
                    .as_deref()
                    .is_none_or(|value| value < slot_key(now).as_str())
                {
                    let upcoming = next_scheduled(task, now, &seen)
                        .ok_or_else(|| "这条计划没有下一次定时执行".to_string())?;
                    skip = Some(slot_key(upcoming));
                }
            }
            _ => return Err("无法识别此临时操作".to_string()),
        }
        tx.execute(
            "INSERT OR REPLACE INTO task_timing (task_id, pause_until, skip_slot) VALUES (?,?,?)",
            params![task_id, pause, skip],
        )
        .map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        Ok(())
    }

    fn enqueue(
        tx: &Transaction<'_>,
        task: &TaskRecord,
        steps: &[&Step],
        queued: &str,
        owner: &str,
        slot: Option<&str>,
        skipped: &str,
    ) -> rusqlite::Result<bool> {
        let first = steps[0];
        let state = if skipped.is_empty() {
            "queued"
        } else {
            "skipped"
        };
        let results: Vec<StepResult> = steps
            .iter()
            .map(|step| StepResult {
                kind: step.kind.clone(),
                target: step.target.clone(),
                action: step.action.clone(),
                state: state.to_string(),
                message: skipped.to_string(),
                started_at: None,
                finished_at: None,
                elapsed_ms: None,
                exit_code: None,
            })
            .collect();
        let results_json = serde_json::to_string(&results).unwrap_or_else(|_| "[]".to_string());
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO runs (task_id,name,kind,target,action,owner,slot,queued,state,message,results)
             VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            params![
                task.id,
                task.name,
                first.kind,
                first.target,
                first.action,
                owner,
                slot,
                queued,
                state,
                skipped,
                results_json
            ],
        )?;
        Ok(inserted > 0 && skipped.is_empty())
    }

    pub fn manual(
        &self,
        task_id: i64,
        owner: &str,
        trigger_id: Option<&str>,
    ) -> Result<(), String> {
        let now = Local::now();
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let task = tasks
            .iter()
            .find(|task| task.id == task_id)
            .ok_or_else(|| "找不到此任务".to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let busy: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM runs WHERE task_id=? AND state IN ('queued','running') LIMIT 1",
                params![task_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(dbe)?;
        if busy.is_some() {
            return Err("此任务已有执行请求".to_string());
        }
        if let Some(reason) = &task.block_reason {
            return Err(reason.clone());
        }
        let keys = match trigger_id {
            Some(key) => Some(manual_keys(&task.workflow.triggers, key)?),
            None => None,
        };
        let steps = selected_steps(&task.workflow.steps, keys.as_ref(), false);
        if steps.is_empty() {
            return Err("没有已启用的子任务".to_string());
        }
        let queued = Self::enqueue(&tx, task, &steps, &iso(now), owner, None, "").map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        drop(conn);
        if queued {
            self.work.notify_one();
        }
        Ok(())
    }

    /// Marks every due task for the current minute and queues its run. Called
    /// once per minute (and immediately after startup) by the scheduler loop.
    pub fn tick(&self, now: DateTime<Local>) -> Result<(), String> {
        let slot = slot_key(now);
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let seen = load_seen(&conn).map_err(dbe)?;
        let mut due = Vec::new();
        for task in &tasks {
            if !task.enabled || held(task, now) || seen.contains(&(task.id, slot.clone())) {
                continue;
            }
            let keys = matching_keys(&task.workflow.triggers, now);
            if keys.is_empty() {
                continue;
            }
            let steps = selected_steps(&task.workflow.steps, Some(&keys), false);
            if !steps.is_empty() {
                due.push((task, steps));
            }
        }
        if due.is_empty() {
            return Ok(());
        }
        let mut queued_any = false;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        for (task, steps) in &due {
            let marked = tx
                .execute(
                    "INSERT OR IGNORE INTO seen (task_id, slot) VALUES (?,?)",
                    params![task.id, slot],
                )
                .map_err(dbe)?;
            if marked == 0 {
                continue;
            }
            let busy: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM runs WHERE task_id=? AND state IN ('queued','running') LIMIT 1",
                    params![task.id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(dbe)?;
            let skipped = if busy.is_some() {
                "上一轮尚未完成"
            } else {
                ""
            };
            if Self::enqueue(
                &tx,
                task,
                steps,
                &iso(now),
                &task.owner,
                Some(&slot),
                skipped,
            )
            .map_err(dbe)?
            {
                queued_any = true;
            }
        }
        let cutoff = (now.date_naive() - Duration::days(32))
            .format("%Y-%m-%d")
            .to_string();
        tx.execute("DELETE FROM seen WHERE slot < ?", params![cutoff])
            .map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        drop(conn);
        if queued_any {
            self.work.notify_one();
        }
        Ok(())
    }

    pub fn claim_next_run(&self) -> Result<Option<RunWork>, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let row = tx
            .query_row(
                "SELECT id,task_id,name,slot,results,kind,target,action,state
                 FROM runs WHERE state='queued' ORDER BY id LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                },
            )
            .optional()
            .map_err(dbe)?;
        let Some((id, task_id, name, slot, raw_results, kind, target, action, state)) = row else {
            return Ok(None);
        };
        if state != "queued" {
            return Ok(None);
        }
        let mut results: Vec<StepResult> = raw_results
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if results.is_empty() {
            results.push(StepResult {
                kind,
                target,
                action,
                state: "queued".to_string(),
                message: String::new(),
                started_at: None,
                finished_at: None,
                elapsed_ms: None,
                exit_code: None,
            });
        }
        let started = iso(Local::now());
        tx.execute(
            "UPDATE runs SET state='running', started_at=? WHERE id=?",
            params![started, id],
        )
        .map_err(dbe)?;
        tx.execute(
            "UPDATE tasks SET last_run=? WHERE id=?",
            params![started, task_id],
        )
        .map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        let _ = (task_id, slot);
        Ok(Some(RunWork { id, name, results }))
    }

    pub fn update_run_results(&self, run_id: i64, results: &[StepResult]) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let json_text = serde_json::to_string(results).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "UPDATE runs SET results=? WHERE id=?",
            params![json_text, run_id],
        )
        .map_err(dbe)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_run(
        &self,
        run_id: i64,
        ok: bool,
        results: &[StepResult],
        message: &str,
        finished_at: &str,
        elapsed_ms: i64,
    ) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let json_text = serde_json::to_string(results).unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "UPDATE runs SET state=?, message=?, results=?, finished_at=?, elapsed_ms=? WHERE id=?",
            params![
                if ok { "success" } else { "failure" },
                message,
                json_text,
                finished_at,
                elapsed_ms,
                run_id
            ],
        )
        .map_err(dbe)?;
        conn.execute(
            "DELETE FROM runs WHERE state NOT IN ('queued','running')
             AND id < (SELECT min(id) FROM (SELECT id FROM runs ORDER BY id DESC LIMIT 1000))",
            [],
        )
        .map_err(dbe)?;
        Ok(())
    }

    pub fn export_plans(&self) -> Result<Value, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let plans: Vec<Value> = tasks
            .iter()
            .map(|task| {
                json!({
                    "name": task.name,
                    "enabled": task.enabled,
                    "triggers": task.workflow.triggers,
                    "steps": task.workflow.steps,
                    "resume_on_boot": task.workflow.resume_on_boot,
                })
            })
            .collect();
        Ok(json!({
            "format": "fn-app-scheduler-rust",
            "version": 1,
            "exported_at": iso(Local::now()),
            "plans": plans,
        }))
    }

    pub fn import_plans(&self, data: &Value, owner: &str) -> Result<usize, String> {
        let format = data.get("format").and_then(Value::as_str).unwrap_or("");
        if !matches!(format, "fn-app-scheduler-rust" | "fn-app-scheduler") {
            return Err("无法识别的备份文件格式".to_string());
        }
        if data.get("version").and_then(Value::as_u64) != Some(1) {
            return Err("不支持的备份文件版本".to_string());
        }
        let plans = data
            .get("plans")
            .and_then(Value::as_array)
            .ok_or_else(|| "备份文件中没有计划列表".to_string())?;
        if plans.is_empty() {
            return Err("备份文件中没有可导入的计划".to_string());
        }
        if plans.len() > MAX_TASKS as usize {
            return Err("备份中的计划数量超过 200 条".to_string());
        }
        let mut validated = Vec::new();
        for plan in plans {
            let mut draft = plan.clone();
            if let Some(object) = draft.as_object_mut() {
                object.insert("enabled".to_string(), Value::Bool(false));
                if !object.contains_key("name")
                    || object
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                {
                    object.insert(
                        "name".to_string(),
                        Value::String(
                            object
                                .get("target")
                                .and_then(Value::as_str)
                                .unwrap_or("导入的计划")
                                .chars()
                                .take(60)
                                .collect(),
                        ),
                    );
                }
            }
            let name = draft
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("导入的计划")
                .chars()
                .take(60)
                .collect::<String>();
            let parsed =
                validate_plan(&draft).map_err(|error| format!("计划「{name}」无效：{error}"))?;
            validated.push(parsed);
        }
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let existing: i64 = tx
            .query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
            .map_err(dbe)?;
        if existing + validated.len() as i64 > MAX_TASKS {
            return Err("导入后会超过 200 条计划，请缩小备份范围".to_string());
        }
        for plan in &validated {
            let values = write_task_values(&plan.name, plan.enabled, &plan.workflow, owner);
            tx.execute(
                "INSERT INTO tasks (name,kind,target,action,time,days,enabled,owner,workflow)
                 VALUES (?,?,?,?,?,?,?,?,?)",
                params![
                    values.0,
                    values.1,
                    values.2,
                    values.3,
                    values.4,
                    values.5,
                    values.6 as i64,
                    values.7,
                    values.8
                ],
            )
            .map_err(dbe)?;
        }
        tx.commit().map_err(dbe)?;
        Ok(validated.len())
    }

    fn fnos_connection_locked(
        &self,
        conn: &Connection,
    ) -> Result<Option<FnosConnection>, String> {
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM scheduler_state WHERE key='fnos_connection'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(dbe)?;
        Ok(raw
            .and_then(|text| serde_json::from_str::<FnosConnection>(&text).ok())
            .filter(|connection| !connection.url.trim().is_empty()))
    }

    /// Returns the saved fnOS authorization target (if any).
    pub fn fnos_connection(&self) -> Result<Option<FnosConnection>, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        self.fnos_connection_locked(&conn)
    }

    pub fn fnos_view(&self) -> Result<Value, String> {
        Ok(self
            .fnos_connection()?
            .map(|connection| connection.view())
            .unwrap_or_else(fnos::disconnected_view))
    }

    /// Persists the authorization target and its verified scopes, or clears it.
    pub fn save_fnos_connection(
        &self,
        connection: Option<&FnosConnection>,
    ) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        match connection {
            Some(connection) => {
                let value = serde_json::to_string(connection)
                    .map_err(|_| "无法保存飞牛授权设置".to_string())?;
                conn.execute(
                    "INSERT OR REPLACE INTO scheduler_state (key,value) VALUES ('fnos_connection',?)",
                    params![value],
                )
                .map_err(dbe)?;
            }
            None => {
                conn.execute(
                    "DELETE FROM scheduler_state WHERE key='fnos_connection'",
                    [],
                )
                .map_err(dbe)?;
            }
        }
        Ok(())
    }

    pub fn bark_settings(&self) -> Result<BarkSettings, String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        conn.query_row(
            "SELECT enabled,server_url,device_key,group_name,icon,level,sound,last_ok,last_message,last_at
             FROM bark_settings WHERE id=1",
            [],
            |row| {
                Ok(BarkSettings {
                    enabled: row.get::<_, i64>(0)? != 0,
                    server_url: row.get(1)?,
                    device_key: row.get(2)?,
                    group_name: row.get(3)?,
                    icon: row.get(4)?,
                    level: row.get(5)?,
                    sound: row.get(6)?,
                    last_ok: row.get::<_, Option<i64>>(7)?.map(|value| value != 0),
                    last_message: row.get(8)?,
                    last_at: row.get(9)?,
                })
            },
        )
        .map_err(dbe)
    }

    pub fn bark_view(&self) -> Result<Value, String> {
        let settings = self.bark_settings()?;
        Ok(json!({
            "enabled": settings.enabled,
            "server_url": settings.server_url,
            "group": settings.group_name,
            "icon": settings.icon,
            "level": settings.level,
            "sound": settings.sound,
            "key_set": !settings.device_key.is_empty(),
            "last": settings.last_ok.map(|ok| json!({
                "ok": ok,
                "message": settings.last_message,
                "at": settings.last_at,
            })),
        }))
    }

    pub fn save_bark(&self, data: &Value) -> Result<(), String> {
        let current = self.bark_settings()?;
        let enabled = data
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(|| "启用状态无效".to_string())?;
        let raw_server = data.get("server_url").and_then(Value::as_str).unwrap_or("");
        let server_url = crate::exec::normalize_bark_server(raw_server)?;
        let key = data
            .get("device_key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let group = data
            .get("group")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(40)
            .collect::<String>();
        let icon = data
            .get("icon")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(300)
            .collect::<String>();
        let level = data
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("active")
            .trim()
            .to_string();
        if !matches!(level.as_str(), "active" | "timeSensitive" | "passive") {
            return Err("请选择有效的通知级别".to_string());
        }
        let sound = data
            .get("sound")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(60)
            .collect::<String>();
        if icon.chars().any(char::is_control) || sound.chars().any(char::is_control) {
            return Err("通知参数包含无效字符".to_string());
        }
        let device_key = if key.is_empty() {
            if current.device_key.is_empty() || server_url != current.server_url {
                return Err(if server_url != current.server_url {
                    "更换 Bark 服务器时请重新填写设备 Key".to_string()
                } else {
                    "请填写 Bark 设备 Key".to_string()
                });
            }
            current.device_key.clone()
        } else {
            crate::exec::validate_device_key(key)?
        };
        if enabled && device_key.is_empty() {
            return Err("开启失败通知前请填写 Bark 设备 Key".to_string());
        }
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        conn.execute(
            "UPDATE bark_settings SET enabled=?, server_url=?, device_key=?, group_name=?, icon=?, level=?, sound=? WHERE id=1",
            params![enabled as i64, server_url, device_key, group, icon, level, sound],
        )
        .map_err(dbe)?;
        Ok(())
    }

    pub fn record_bark_status(&self, ok: bool, message: &str) -> Result<(), String> {
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        conn.execute(
            "UPDATE bark_settings SET last_ok=?, last_message=?, last_at=? WHERE id=1",
            params![ok as i64, message, iso(Local::now())],
        )
        .map_err(dbe)?;
        Ok(())
    }

    pub fn recover_on_boot(&self, boot_id: &str, now: DateTime<Local>) -> Result<usize, String> {
        if boot_id.len() != 36 || !boot_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            return Err("无法识别本次开机标识".to_string());
        }
        let conn = self.db.lock().map_err(|_| DB_ERROR.to_string())?;
        let previous: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='boot'", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(dbe)?;
        if previous.as_deref() == Some(boot_id) {
            return Ok(0);
        }
        let tasks = load_tasks(&conn).map_err(dbe)?;
        let seen = load_seen(&conn).map_err(dbe)?;
        let mut regular: HashSet<(String, String)> = HashSet::new();
        let mut candidates: HashMap<(String, String), Vec<(TaskRecord, Step)>> = HashMap::new();
        for task in &tasks {
            if task.enabled && !held(task, now) {
                let keys = matching_keys(&task.workflow.triggers, now);
                if !keys.is_empty() {
                    for step in selected_steps(&task.workflow.steps, Some(&keys), false) {
                        regular.insert((step.kind.clone(), step.target.clone()));
                    }
                }
            }
            if task.enabled && !seen.contains(&(task.id, slot_key(now))) {
                if let Some(step) = recovery_step(task, now) {
                    candidates
                        .entry((step.kind.clone(), step.target.clone()))
                        .or_default()
                        .push((task.clone(), step));
                }
            }
        }
        let tx = conn.unchecked_transaction().map_err(dbe)?;
        let mut queued_any = false;
        for (key, matches) in &candidates {
            if regular.contains(key) {
                continue;
            }
            let actions: HashSet<&str> = matches
                .iter()
                .map(|(_, step)| step.action.as_str())
                .collect();
            if actions.len() > 1 {
                continue;
            }
            let (task, step) = &matches[0];
            let slot = format!("boot:{boot_id}");
            let steps = vec![step];
            if Self::enqueue(&tx, task, &steps, &iso(now), &task.owner, Some(&slot), "")
                .map_err(dbe)?
            {
                queued_any = true;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta (key,value) VALUES ('boot',?)",
            params![boot_id],
        )
        .map_err(dbe)?;
        tx.commit().map_err(dbe)?;
        drop(conn);
        if queued_any {
            self.work.notify_one();
        }
        Ok(queued_any as usize)
    }
}
