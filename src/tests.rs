use crate::exec::{clean_output, failure_text, normalize_bark_server, validate_device_key};
use crate::fnos;
use crate::model::{block_reason, validate_plan, Step, TaskRecord, Trigger, Workflow};
use crate::schedule::{
    daily_window, manual_keys, next_scheduled, preview_events, recovery_step, selected_steps,
};
use crate::server::gateway_owner;
use crate::store::Plan;
use axum::http::HeaderMap;
use chrono::{Local, TimeZone};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;

fn at(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> chrono::DateTime<Local> {
    Local
        .with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

fn daily_plan(name: &str, start: &str, stop: &str) -> Value {
    json!({
        "name": name,
        "enabled": true,
        "triggers": [
            {"id": "t1", "type": "weekly", "days": [0,1,2,3,4,5,6], "times": [start]},
            {"id": "t2", "type": "weekly", "days": [0,1,2,3,4,5,6], "times": [stop]}
        ],
        "steps": [
            {"kind": "app", "target": "trim.media", "action": "start", "enabled": true, "trigger_ids": ["t1"]},
            {"kind": "app", "target": "trim.media", "action": "stop", "enabled": true, "trigger_ids": ["t2"]}
        ],
        "resume_on_boot": false
    })
}

fn task(id: i64, workflow: Workflow, enabled: bool) -> TaskRecord {
    TaskRecord {
        id,
        name: format!("Task {id}"),
        kind: "app".to_string(),
        target: "trim.media".to_string(),
        action: "start".to_string(),
        time: "12:00".to_string(),
        days_mask: 127,
        enabled,
        owner: "1".to_string(),
        last_run: None,
        workflow,
        pause_until: None,
        skip_slot: None,
        block_reason: None,
    }
}

fn temp_db(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("fas-test-{label}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("plan.sqlite3")
}

#[test]
fn validates_daily_plan_and_rejects_removed_features() {
    let plan = daily_plan("影视启停", "12:00", "22:00");
    let parsed = validate_plan(&plan).unwrap();
    assert_eq!(parsed.name, "影视启停");
    assert_eq!(parsed.workflow.triggers.len(), 2);
    assert_eq!(parsed.workflow.steps.len(), 2);

    let mut protected = daily_plan("x", "12:00", "22:00");
    protected["steps"][0]["target"] = json!("fn-app-scheduler");
    assert!(validate_plan(&protected).unwrap_err().contains("调度器"));

    let mut ikuai = daily_plan("x", "12:00", "22:00");
    ikuai["steps"][0]["kind"] = json!("ikuai");
    ikuai["steps"][0]["action"] = json!("start");
    assert!(validate_plan(&ikuai).unwrap_err().contains("爱快"));

    let mut legacy = json!({
        "name": "旧格式", "enabled": true, "kind": "app", "target": "trim.media",
        "action": "start", "time": "08:30", "days": 31
    });
    let parsed = validate_plan(&legacy).unwrap();
    assert_eq!(parsed.workflow.triggers[0].kind, "weekly");
    assert_eq!(parsed.workflow.triggers[0].days, Some(vec![0, 1, 2, 3, 4]));
    legacy["days"] = json!(0);
    assert!(validate_plan(&legacy).is_err());
}

#[test]
fn validates_time_bindings_and_boot_recovery_requirement() {
    let plan = json!({
        "name": "绑定", "enabled": true,
        "triggers": [{"id": "r1", "type": "weekly", "days": [0,1,2,3,4,5,6],
            "times": ["22:00", "12:00"], "time_ids": ["night", "noon"]}],
        "steps": [
            {"kind": "app", "target": "trim.media", "action": "start", "trigger_ids": ["noon"]},
            {"kind": "app", "target": "trim.media", "action": "stop", "trigger_ids": ["night"]}
        ],
        "resume_on_boot": true
    });
    let parsed = validate_plan(&plan).unwrap();
    let trigger = &parsed.workflow.triggers[0];
    assert_eq!(trigger.times, vec!["12:00", "22:00"]);
    assert_eq!(
        trigger.time_ids.as_ref().unwrap(),
        &vec!["noon".to_string(), "night".to_string()]
    );
    assert!(daily_window(&parsed.workflow).is_some());

    let mut missing = plan.clone();
    missing["resume_on_boot"] = json!(false);
    // Both steps now point only at noon, leaving 22:00 unassigned.
    missing["steps"][1]["trigger_ids"] = json!(["noon"]);
    assert!(validate_plan(&missing).unwrap_err().contains("22:00"));

    // A disabled step is still an assignment, but it is not part of a daily window.
    let mut disabled = plan.clone();
    disabled["resume_on_boot"] = json!(false);
    disabled["steps"][1]["enabled"] = json!(false);
    let parsed = validate_plan(&disabled).unwrap();
    assert!(daily_window(&parsed.workflow).is_none());

    let keys = manual_keys(&parsed.workflow.triggers, "noon").unwrap();
    assert!(keys.contains("r1") && keys.contains("noon"));
    let steps = selected_steps(&parsed.workflow.steps, Some(&keys), false);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].action, "start");
}

#[test]
fn computes_next_slots_for_weekly_interval_and_once() {
    let workflow = validate_plan(&daily_plan("d", "12:00", "22:00"))
        .unwrap()
        .workflow;
    let record = task(1, workflow, true);
    let now = at(2026, 12, 28, 11, 0, 0); // Monday
    let seen = HashSet::new();
    assert_eq!(
        next_scheduled(&record, now, &seen).unwrap(),
        at(2026, 12, 28, 12, 0, 0)
    );
    assert_eq!(
        next_scheduled(&record, at(2026, 12, 28, 13, 0, 0), &seen).unwrap(),
        at(2026, 12, 28, 22, 0, 0)
    );
    // At exactly 12:00 the current minute is handled by tick(), not next_run.
    assert_eq!(
        next_scheduled(&record, at(2026, 12, 28, 12, 0, 0), &seen).unwrap(),
        at(2026, 12, 28, 22, 0, 0)
    );

    let interval = Workflow {
        triggers: vec![Trigger {
            id: "i".into(),
            kind: "interval".into(),
            minutes: Some(5),
            times: vec![],
            time_ids: None,
            days: None,
            date: None,
        }],
        steps: vec![Step {
            kind: "container".into(),
            target: "movie".into(),
            action: "start".into(),
            enabled: true,
            trigger_ids: vec!["i".into()],
        }],
        resume_on_boot: false,
    };
    let interval_task = task(2, interval, true);
    let slot = next_scheduled(&interval_task, at(2026, 12, 28, 10, 1, 30), &seen).unwrap();
    assert_eq!(slot, at(2026, 12, 28, 10, 5, 0));

    let once = Workflow {
        triggers: vec![Trigger {
            id: "o".into(),
            kind: "once".into(),
            minutes: None,
            times: vec!["09:00".into()],
            time_ids: None,
            days: None,
            date: Some("2027-03-01".into()),
        }],
        steps: vec![Step {
            kind: "app".into(),
            target: "trim.media".into(),
            action: "stop".into(),
            enabled: true,
            trigger_ids: vec!["o".into()],
        }],
        resume_on_boot: false,
    };
    let once_task = task(3, once, true);
    assert_eq!(
        next_scheduled(&once_task, now, &seen).unwrap(),
        at(2027, 3, 1, 9, 0, 0)
    );
}

#[test]
fn respects_pause_skip_and_block_reasons() {
    let workflow = validate_plan(&daily_plan("d", "12:00", "22:00"))
        .unwrap()
        .workflow;
    let mut record = task(1, workflow, true);
    let now = at(2026, 12, 28, 11, 0, 0);
    let seen = HashSet::new();
    record.pause_until = Some(at(2026, 12, 28, 22, 0, 1).to_rfc3339());
    assert_eq!(
        next_scheduled(&record, now, &seen).unwrap(),
        at(2026, 12, 29, 12, 0, 0)
    );
    record.pause_until = None;
    record.skip_slot = Some("2026-12-28 12:00".to_string());
    assert_eq!(
        next_scheduled(&record, now, &seen).unwrap(),
        at(2026, 12, 28, 22, 0, 0)
    );
    let mut seen = HashSet::new();
    seen.insert((1, "2026-12-28 22:00".to_string()));
    assert_eq!(
        next_scheduled(&record, now, &seen).unwrap(),
        at(2026, 12, 29, 12, 0, 0)
    );
    record.block_reason = Some("blocked".to_string());
    assert!(next_scheduled(&record, now, &HashSet::new()).is_none());

    let ikuai = Workflow {
        triggers: vec![],
        steps: vec![Step {
            kind: "ikuai".into(),
            target: "rule.1".into(),
            action: "start".into(),
            enabled: true,
            trigger_ids: vec![],
        }],
        resume_on_boot: false,
    };
    assert!(block_reason(&ikuai).unwrap().contains("爱快"));
}

#[test]
fn preview_groups_events_and_flags_conflicts() {
    let start = validate_plan(&daily_plan("A", "12:00", "22:00"))
        .unwrap()
        .workflow;
    let mut stop_plan = daily_plan("B", "12:00", "21:00");
    stop_plan["steps"][0]["action"] = json!("stop");
    stop_plan["steps"][1]["action"] = json!("start");
    let other = validate_plan(&stop_plan).unwrap().workflow;
    let tasks = vec![task(1, start, true), task(2, other, true)];
    let now = at(2026, 12, 28, 11, 0, 0);
    let preview = preview_events(&tasks, now, &HashSet::new(), None);
    let events = preview["events"].as_array().unwrap();
    assert_eq!(events.len(), 4);
    let noon: Vec<&Value> = events
        .iter()
        .filter(|event| event["at"].as_str().unwrap().contains("12:00"))
        .collect();
    assert_eq!(noon.len(), 2);
    assert_eq!(noon[0]["conflicts"], json!(["trim.media"]));
    assert_eq!(noon[1]["conflicts"], json!(["trim.media"]));
    assert_eq!(events[0]["steps"][0]["action"], "start");
    assert_eq!(events[0]["steps"][0]["target"], "trim.media");
}

#[test]
fn boot_recovery_picks_the_latest_daily_window() {
    let raw = daily_plan("d", "12:00", "22:00");
    let mut parsed = validate_plan(&raw).unwrap();
    parsed.workflow.resume_on_boot = true;
    let record = task(1, parsed.workflow, true);
    let noon = at(2026, 12, 28, 13, 0, 0);
    let step = recovery_step(&record, noon).unwrap();
    assert_eq!(step.action, "start");
    let night = at(2026, 12, 28, 23, 0, 0);
    let step = recovery_step(&record, night).unwrap();
    assert_eq!(step.action, "stop");
    let morning = at(2026, 12, 28, 8, 0, 0);
    let step = recovery_step(&record, morning).unwrap();
    assert_eq!(step.action, "stop");
    assert!(recovery_step(&record, at(2026, 12, 28, 12, 0, 30)).is_none());
}

#[test]
fn gateway_headers_must_be_single_and_admin() {
    let mut headers = HeaderMap::new();
    headers.insert("x-trim-isadmin", "true".parse().unwrap());
    headers.insert("x-trim-userid", "1000".parse().unwrap());
    headers.insert(
        "x-trim-username",
        axum::http::HeaderValue::from_bytes("张三".as_bytes()).unwrap(),
    );
    let owner = gateway_owner(&headers).unwrap();
    assert_eq!(owner.uid, "1000");
    assert_eq!(owner.username.as_deref(), Some("张三"));
    headers.append("x-trim-userid", "1001".parse().unwrap());
    assert!(gateway_owner(&headers).is_none());
    let mut headers = HeaderMap::new();
    headers.insert("x-trim-isadmin", "false".parse().unwrap());
    headers.insert("x-trim-userid", "1000".parse().unwrap());
    assert!(gateway_owner(&headers).is_none());
}

#[test]
fn cleans_cli_output_and_sanitizes_failure_text() {
    let raw = "\u{1b}[32m/ Starting...\u{1b}[0m\r\nline one  \n\n\x08line two\n";
    let cleaned = clean_output(raw);
    assert!(cleaned.contains("line one"));
    assert!(cleaned.contains("line two"));
    assert!(!cleaned.contains('\u{1b}'));
    assert!(!cleaned.contains("/ Starting"));
    let (title, body) = failure_text(
        "夜间任务",
        "movie",
        "stop",
        "2026-12-28 22:00:00",
        "failed https://user:pass@example.com/path?token=abc password=hunter2",
    );
    assert_eq!(title, "定时启停任务失败");
    assert!(body.contains("任务：夜间任务"));
    assert!(body.contains("操作：停止 movie"));
    assert!(!body.contains("hunter2"));
    assert!(!body.contains("user:pass"));
    assert!(!body.contains("token=abc"));
}

#[test]
fn validates_bark_configuration_helpers() {
    assert_eq!(
        normalize_bark_server("https://api.day.app/").unwrap(),
        "https://api.day.app"
    );
    assert_eq!(
        normalize_bark_server("https://bark.example.com/push/").unwrap(),
        "https://bark.example.com/push"
    );
    assert!(normalize_bark_server("ftp://example.com").is_err());
    assert!(normalize_bark_server("https://example.com/?x=1").is_err());
    assert!(validate_device_key("abc123").is_ok());
    assert!(validate_device_key("bad key").is_err());
}

#[test]
fn store_lifecycle_tick_manual_timing_and_backup() {
    let db = temp_db("store");
    let plan = Plan::open(&db).unwrap();
    let draft = daily_plan("影视", "12:00", "22:00");
    let id = plan.save_task("1", &draft, None).unwrap();
    let snapshot = plan.snapshot().unwrap();
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 1);
    assert!(snapshot["tasks"][0]["next_run"].is_string());

    // Scheduled tick queues exactly one run for the current minute.
    let now = at(2026, 12, 28, 12, 0, 5);
    plan.tick(now).unwrap();
    plan.tick(now).unwrap();
    let work = plan.claim_next_run().unwrap().unwrap();
    assert_eq!(work.name, "影视");
    assert_eq!(work.results.len(), 1);
    assert_eq!(work.results[0].action, "start");
    plan.finish_run(work.id, true, &work.results, "ok", &now.to_rfc3339(), 12)
        .unwrap();
    assert!(plan.claim_next_run().unwrap().is_none());

    // A busy task gets a skipped row rather than running twice.
    plan.manual(id, "1", None).unwrap();
    plan.tick(now + chrono::Duration::minutes(1)).unwrap();
    let _first = plan.claim_next_run().unwrap().unwrap();
    // Simulate a run stuck while the next minute fires.
    let now2 = at(2026, 12, 28, 12, 1, 0);
    plan.tick(now2).unwrap();

    // Timing: skip next, pause, resume, undo.
    assert!(plan
        .set_timing(id, "pause", Some("2020-01-01T00:00"))
        .is_err());
    plan.set_timing(id, "skip", None).unwrap();
    let snapshot = plan.snapshot().unwrap();
    assert!(snapshot["tasks"][0]["skip_slot"].is_string());
    plan.set_timing(id, "undo", None).unwrap();
    assert!(plan.snapshot().unwrap()["tasks"][0]["skip_slot"].is_null());
    let future = (Local::now() + chrono::Duration::hours(2))
        .format("%Y-%m-%dT%H:%M")
        .to_string();
    plan.set_timing(id, "pause", Some(&future)).unwrap();
    assert!(plan.snapshot().unwrap()["tasks"][0]["pause_until"].is_string());
    plan.set_timing(id, "resume", None).unwrap();
    assert!(plan.snapshot().unwrap()["tasks"][0]["pause_until"].is_null());

    // Editing cancels queued runs and toggling off works.
    let mut edited = draft.clone();
    edited["name"] = json!("影视 新版");
    plan.save_task("1", &edited, Some(id)).unwrap();
    plan.set_enabled(id, false).unwrap();
    assert_eq!(
        plan.snapshot().unwrap()["tasks"][0]["enabled"],
        json!(false)
    );

    // Export / import disables imported plans.
    let export = plan.export_plans().unwrap();
    assert_eq!(export["format"], "fn-app-scheduler-rust");
    let count = plan.import_plans(&export, "1").unwrap();
    assert_eq!(count, 1);
    let snapshot = plan.snapshot().unwrap();
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["tasks"][1]["enabled"], json!(false));
    assert!(plan
        .import_plans(&json!({"format": "other", "version": 1, "plans": []}), "1")
        .is_err());

    // Bark saves a masked key and requires it when the server changes.
    let saved = json!({
        "enabled": true, "server_url": "https://api.day.app", "device_key": "secret-key-123",
        "group": "NAS", "icon": "", "level": "active", "sound": ""
    });
    plan.save_bark(&saved).unwrap();
    let view = plan.bark_view().unwrap();
    assert_eq!(view["key_set"], json!(true));
    assert!(view.get("device_key").is_none());
    let mut server_changed = saved.clone();
    server_changed["server_url"] = json!("https://bark.example.com");
    server_changed["device_key"] = json!("");
    assert!(plan.save_bark(&server_changed).is_err());
    server_changed["device_key"] = json!("new-key");
    plan.save_bark(&server_changed).unwrap();
}

#[test]
fn migrates_upstream_database_and_removes_legacy_secrets() {
    let db = temp_db("migrate");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, kind TEXT NOT NULL,
                target TEXT NOT NULL, action TEXT NOT NULL, time TEXT NOT NULL,
                days INTEGER NOT NULL, enabled INTEGER NOT NULL, owner TEXT NOT NULL, last_run TEXT
            );
            CREATE TABLE runs (
                id INTEGER PRIMARY KEY, task_id INTEGER NOT NULL, name TEXT NOT NULL,
                kind TEXT NOT NULL, target TEXT NOT NULL, action TEXT NOT NULL,
                slot TEXT, queued TEXT NOT NULL, owner TEXT NOT NULL, state TEXT NOT NULL,
                message TEXT NOT NULL DEFAULT '', UNIQUE(task_id, slot)
            );
            CREATE TABLE seen (task_id INTEGER NOT NULL, slot TEXT NOT NULL, PRIMARY KEY(task_id, slot));
            CREATE TABLE task_timing (task_id INTEGER PRIMARY KEY, pause_until TEXT, skip_slot TEXT);
            CREATE TABLE scheduler_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE notification_preferences (id INTEGER PRIMARY KEY, channel TEXT NOT NULL, url TEXT NOT NULL, secret TEXT NOT NULL);
            CREATE TABLE notification_destinations (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, enabled INTEGER NOT NULL, url TEXT NOT NULL UNIQUE, secret TEXT NOT NULL);
            CREATE TABLE ikuai_connection (id INTEGER PRIMARY KEY, url TEXT NOT NULL, token TEXT NOT NULL, tls_insecure INTEGER NOT NULL DEFAULT 0);
            INSERT INTO notification_preferences VALUES (1,'webhook','https://example.invalid/hook','legacy-secret');
            INSERT INTO ikuai_connection VALUES (1,'https://router','router-token',0);
            INSERT INTO scheduler_state VALUES ('docker_connection','{\"token\":\"legacy-oauth\"}');
            INSERT INTO tasks (id,name,kind,target,action,time,days,enabled,owner,last_run)
                VALUES (1,'旧版影视','app','trim.media','start','08:00',127,1,'1','2026-12-27T12:00:00+08:00');
            INSERT INTO tasks (id,name,kind,target,action,time,days,enabled,owner,last_run)
                VALUES (2,'旧版路由器','ikuai','rule-1','start','09:00',127,1,'1',NULL);
            ALTER TABLE tasks ADD COLUMN workflow TEXT;
            UPDATE tasks SET workflow='{\"triggers\":[{\"id\":\"weekly\",\"type\":\"weekly\",\"days\":[0,1,2,3,4,5,6],\"times\":[\"09:00\"]}],\"steps\":[{\"kind\":\"ikuai\",\"target\":\"rule-1\",\"action\":\"start\",\"enabled\":true,\"trigger_ids\":[]}]}' WHERE id=2;
            INSERT INTO scheduler_state VALUES ('boot','old-boot');",
        )
        .unwrap();
    }
    let plan = Plan::open(&db).unwrap();
    let snapshot = plan.snapshot().unwrap();
    let tasks = snapshot["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks[0]["blocked"].as_bool().unwrap() == false);
    assert!(tasks[0]["next_run"].is_string());
    assert_eq!(tasks[0]["last_run"], "2026-12-27T12:00:00+08:00");
    assert!(tasks[1]["blocked"].as_bool().unwrap());
    assert!(tasks[1]["block_reason"].as_str().unwrap().contains("爱快"));
    assert!(tasks[1]["next_run"].is_null());
    let conn = rusqlite::Connection::open(&db).unwrap();
    let leftover: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('ikuai_connection','notification_preferences','notification_destinations')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftover, 0);
    let oauth: i64 = conn
        .query_row(
            "SELECT count(*) FROM scheduler_state WHERE key='docker_connection'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(oauth, 0);
    let bark_key: String = conn
        .query_row(
            "SELECT device_key FROM bark_settings WHERE id=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(bark_key, "");
}

#[test]
fn validates_fnos_authorization_addresses() {
    // Ordinary LAN addresses are accepted with any port, including the random
    // HTTPS port of the NAS admin UI.
    for (raw, host, port, url) in [
        ("https://192.168.6.4:36354", "192.168.6.4", 36354, "https://192.168.6.4:36354"),
        ("  https://192.168.6.4:36354  ", "192.168.6.4", 36354, "https://192.168.6.4:36354"),
        ("https://192.168.1.10", "192.168.1.10", 443, "https://192.168.1.10:443"),
        ("https://192.168.1.10:5667/", "192.168.1.10", 5667, "https://192.168.1.10:5667"),
        ("https://[fd00::1]:5667", "fd00::1", 5667, "https://[fd00::1]:5667"),
        ("https://192.168.6.4:36354\n", "192.168.6.4", 36354, "https://192.168.6.4:36354"),
    ] {
        let parsed = fnos::local_address(raw).unwrap_or_else(|error| panic!("{raw:?} rejected: {error}"));
        assert_eq!(parsed.host, host, "{raw:?}");
        assert_eq!(parsed.port, port, "{raw:?}");
        assert_eq!(parsed.url, url, "{raw:?}");
    }

    for invalid in [
        "",
        "   ",
        "192.168.1.10:5667",
        "https://",
    ] {
        assert!(fnos::local_address(invalid).is_err(), "accepted {invalid:?}");
    }
    let cases = [
        ("http://192.168.1.10:5667", "HTTPS"),
        ("https://127.0.0.1:5667", "回环"),
        ("https://[::1]:5667", "回环"),
        ("https://0.0.0.0:5667", "0.0.0.0"),
        ("https://169.254.169.254:5667", "链路本地"),
        ("https://[fe80::1]:5667", "链路本地"),
        ("https://224.0.0.1:5667", "组播"),
        ("https://example.com:5667", "IP"),
        ("https://user:pass@192.168.1.10:5667", "地址和端口"),
        ("https://192.168.1.10:5667/path", "地址和端口"),
        ("https://192.168.1.10:5667/?next=1", "地址和端口"),
        ("https://192.168.1.10:5667/#frag", "地址和端口"),
        ("https://192.168.1.10:0", "端口"),
    ];
    for (raw, hint) in cases {
        let error = fnos::local_address(raw).unwrap_err();
        assert!(error.contains(hint), "{raw:?} -> {error}");
    }
}

#[test]
fn unwraps_fnos_cli_envelopes_and_container_rows() {
    assert_eq!(
        fnos::extract_list(&json!([{"name": "a"}])).unwrap().len(),
        1
    );
    assert_eq!(
        fnos::extract_list(&json!({"list": [{"appName": "trim.media"}]}))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fnos::extract_list(&json!({"result": "succ", "data": [1, 2]}))
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        fnos::extract_list(&json!({"data": {"containers": [1]}}))
            .unwrap()
            .len(),
        1
    );
    assert!(fnos::extract_list(&json!({"result": "succ"})).is_none());
    assert!(fnos::extract_list(&json!({"result": "succ", "data": []})).is_some());

    assert_eq!(
        fnos::extract_object(&json!({"appName": "trim.media", "status": "running"}))
            .unwrap()["status"],
        "running"
    );
    assert_eq!(
        fnos::extract_object(&json!({"data": {"appName": "qbittorrent"}})).unwrap()["appName"],
        "qbittorrent"
    );
    assert_eq!(
        fnos::extract_object(&json!({"data": [{"Id": "abcdef012345"}]})).unwrap()["Id"],
        "abcdef012345"
    );

    let rows = fnos::container_rows(&json!({
        "items": [
            {"name": "moviebox", "id": "abcdef0123456789", "state": "running", "image": "linuxserver/emby:latest"},
            {"Name": "/qbittorrent", "Id": "ABCDEF012345", "State": {"Status": "Running"}, "Image": "qbittorrent"},
            {"name": "bad name", "id": "abcdef0123456789", "state": "running"},
            {"name": "no-id", "id": "xyz", "state": "running"}
        ]
    }))
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "moviebox");
    assert_eq!(rows[0].container_id, "abcdef0123456789");
    assert_eq!(rows[0].image, "linuxserver/emby:latest");
    assert_eq!(rows[0].state, "running");
    assert!(fnos::container_rows(&json!([{"name": "???"}])).is_err());
    assert!(fnos::container_rows(&json!({"result": "succ"})).is_err());

    let dict_rows = fnos::container_rows(&json!({
        "data": [{"Names": ["/web"], "Id": "0123456789ab", "state": {"status": "Exited"}, "Image": "nginx"}]
    }))
    .unwrap();
    assert_eq!(dict_rows.len(), 1);
    assert_eq!(dict_rows[0].id, "web");
    assert_eq!(dict_rows[0].state, "exited");
}

#[test]
fn reads_container_state_from_inspect_payloads() {
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Status": "running", "Running": true}})),
        "running"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"state": {"status": "Exited", "running": false}})),
        "exited"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Paused": true, "Status": "paused"}})),
        "paused"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Restarting": true}})),
        "restarting"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Dead": true, "Status": "dead"}})),
        "dead"
    );
    // A stale status string must not mask the authoritative Running flag.
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Status": "created", "Running": true}})),
        "running"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Status": "running", "Running": false}})),
        ""
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Status": "exited"}})),
        "exited"
    );
    assert_eq!(
        fnos::inspected_state(&json!({"State": {"Status": "weird", "Running": true}})),
        "running"
    );
    assert_eq!(fnos::inspected_state(&json!({"State": {"Status": "weird"}})), "");
    assert_eq!(fnos::inspected_state(&json!({"State": "running"})), "running");
    assert_eq!(fnos::inspected_state(&json!({})), "");
}

#[test]
fn stores_and_clears_fnos_authorization_settings() {
    let db = temp_db("fnos-store");
    let plan = Plan::open(&db).unwrap();
    let snapshot = plan.snapshot().unwrap();
    assert_eq!(snapshot["fnos"]["configured"], false);
    assert_eq!(snapshot["fnos"]["docker"], false);
    let connection = fnos::FnosConnection {
        url: "https://192.168.1.10:5667".to_string(),
        tls_insecure: true,
        app_center: true,
        docker: true,
    };
    plan.save_fnos_connection(Some(&connection)).unwrap();
    let saved = plan.fnos_connection().unwrap().unwrap();
    assert_eq!(saved, connection);
    let snapshot = plan.snapshot().unwrap();
    assert_eq!(snapshot["fnos"]["configured"], true);
    assert_eq!(snapshot["fnos"]["url"], "https://192.168.1.10:5667");
    assert_eq!(snapshot["fnos"]["tls_insecure"], true);
    assert_eq!(snapshot["fnos"]["app_center"], true);
    assert_eq!(snapshot["fnos"]["docker"], true);
    // Re-opening the database keeps the authorization target.
    drop(plan);
    let plan = Plan::open(&db).unwrap();
    assert_eq!(plan.fnos_connection().unwrap().unwrap().url, "https://192.168.1.10:5667");
    plan.save_fnos_connection(None).unwrap();
    assert!(plan.fnos_connection().unwrap().is_none());
    assert_eq!(plan.snapshot().unwrap()["fnos"]["configured"], false);
}
