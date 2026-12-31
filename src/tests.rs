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

#[test]
fn fnos_start_check_dependency_predicate_semantics() {
    let dep = |installed: bool, matches: bool, can_install: bool, info: Value| {
        json!({
            "appName": "nodejs_v24",
            "isInstalled": installed,
            "isMatch": matches,
            "canInstall": can_install,
            "installedAppInfo": info,
        })
    };
    // Empty dependencyApps -> allow.
    assert!(fnos::start_check_allows_direct_start(
        &json!({"isSystemVersionMatch": true, "dependencyApps": []})
    ));

    // QwenPaw real-world shape: nostart runtime with inner installedAppInfo.isMatch=false.
    let qwenpaw = json!({
        "isSystemVersionMatch": true,
        "dependencyApps": [
            {
                "appName": "nodejs_v24",
                "isInstalled": true,
                "isMatch": true,
                "canInstall": false,
                "installedAppInfo": {"status": "nostart", "isMatch": false, "version": "24.24.0-1"}
            },
            {
                "appName": "python312",
                "isInstalled": true,
                "isMatch": true,
                "canInstall": false,
                "installedAppInfo": {"status": "nostart", "isMatch": false, "version": "3.12"}
            }
        ]
    });
    assert!(fnos::start_check_allows_direct_start(&qwenpaw));

    // Already running runnable dependency is fine too.
    assert!(fnos::start_check_allows_direct_start(&json!({
        "dependencyApps": [dep(true, true, false, json!({"status": "running", "isMatch": false}))]
    })));

    // Inner isMatch=true must NOT rescue a false top-level isMatch.
    assert!(!fnos::start_check_allows_direct_start(&json!({
        "dependencyApps": [dep(true, false, false, json!({"status": "nostart", "isMatch": true}))]
    })));
    assert!(!fnos::start_check_allows_direct_start(&json!({
        "dependencyApps": [dep(false, true, false, json!({"status": "nostart"}))]
    })));
    assert!(!fnos::start_check_allows_direct_start(&json!({
        "dependencyApps": [dep(true, true, true, json!({"status": "nostart"}))]
    })));
    // Stopped runnable dependency is not started by ignoreDependencies:true -> defer to UI.
    assert!(!fnos::start_check_allows_direct_start(&json!({
        "dependencyApps": [dep(true, true, false, json!({"status": "stopped", "isMatch": true}))]
    })));
    // System version mismatch blocks even with empty dependencyApps.
    assert!(!fnos::start_check_allows_direct_start(&json!({
        "isSystemVersionMatch": false,
        "dependencyApps": []
    })));
    // Missing or malformed dependencyApps is treated conservatively.
    assert!(!fnos::start_check_allows_direct_start(&json!({})));
    assert!(!fnos::start_check_allows_direct_start(
        &json!({"dependencyApps": "none"})
    ));
    assert!(!fnos::start_check_allows_direct_start(&Value::Null));
}

#[cfg(unix)]
mod fnos_app_start_flow_tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
    use std::thread::JoinHandle;
    use std::time::Duration;

    const TARGET: &str = "com.test.app";
    const DEP_UI_REQUIRED: &str = "飞牛要求先在应用中心处理应用依赖，请在应用中心检查依赖并启动";
    const DIRECT_STARTED: &str = "依赖检查通过，已直接启动并确认运行中";
    const NORMAL_STARTED: &str = "飞牛应用中心已完成启动请求";

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    struct EnvGuard {
        old_dir: Option<String>,
        old_bin: Option<String>,
    }

    impl EnvGuard {
        fn set(dir: &Path, bin: &Path) -> Self {
            let old_dir = std::env::var("SCHEDULER_FNOS_DIR").ok();
            let old_bin = std::env::var("SCHEDULER_FNOS_CLI_BIN").ok();
            std::env::set_var("SCHEDULER_FNOS_DIR", dir);
            std::env::set_var("SCHEDULER_FNOS_CLI_BIN", bin);
            Self { old_dir, old_bin }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.old_dir {
                Some(value) => std::env::set_var("SCHEDULER_FNOS_DIR", value),
                None => std::env::remove_var("SCHEDULER_FNOS_DIR"),
            }
            match &self.old_bin {
                Some(value) => std::env::set_var("SCHEDULER_FNOS_CLI_BIN", value),
                None => std::env::remove_var("SCHEDULER_FNOS_CLI_BIN"),
            }
        }
    }

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone, Debug)]
    struct RecordedRequest {
        path: String,
        authorization: String,
        access_code: String,
        access_source: String,
        body: Value,
    }

    #[derive(Clone)]
    struct MockBehavior {
        check_queue: VecDeque<(u16, Value)>,
        start_status: u16,
        start_body: Value,
        require_bearer: Option<String>,
    }

    impl Default for MockBehavior {
        fn default() -> Self {
            Self {
                check_queue: VecDeque::new(),
                start_status: 200,
                start_body: json!({"code": 0, "data": {}}),
                require_bearer: None,
            }
        }
    }

    struct RecordedServer {
        base_url: String,
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
        behavior: Arc<Mutex<MockBehavior>>,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl RecordedServer {
        fn start(status_file: PathBuf) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base_url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
            let behavior = Arc::new(Mutex::new(MockBehavior::default()));
            let stop = Arc::new(AtomicBool::new(false));
            let requests_thread = Arc::clone(&requests);
            let behavior_thread = Arc::clone(&behavior);
            let stop_thread = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                            handle_connection(
                                &mut stream,
                                &requests_thread,
                                &behavior_thread,
                                &status_file,
                            );
                        }
                        Err(ref error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                base_url,
                requests,
                behavior,
                stop,
                handle: Some(handle),
            }
        }

        fn stop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }

        fn requests(&self) -> Vec<RecordedRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for RecordedServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn handle_connection(
        stream: &mut TcpStream,
        requests: &Arc<Mutex<Vec<RecordedRequest>>>,
        behavior: &Arc<Mutex<MockBehavior>>,
        status_file: &Path,
    ) {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    raw.extend_from_slice(&chunk[..n]);
                    if raw.len() > 64 * 1024 {
                        return;
                    }
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                }
            }
        };
        let headers_text = String::from_utf8_lossy(&raw[..header_end]).to_string();
        let mut lines = headers_text.lines();
        let request_line = lines.next().unwrap_or("");
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_string();
        let mut content_length = 0usize;
        let mut authorization = String::new();
        let mut access_code = String::new();
        let mut access_source = String::new();
        for line in lines {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = value.parse().unwrap_or(0),
                "authorization" => authorization = value.to_string(),
                "x-access-code" => access_code = value.to_string(),
                "x-access-source" => access_source = value.to_string(),
                _ => {}
            }
        }
        while raw.len() < header_end + content_length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
            }
        }
        let body_bytes = &raw[header_end..(header_end + content_length).min(raw.len())];
        let body_value = serde_json::from_slice::<Value>(body_bytes).unwrap_or(Value::Null);
        requests.lock().unwrap().push(RecordedRequest {
            path: path.clone(),
            authorization: authorization.clone(),
            access_code,
            access_source,
            body: body_value,
        });

        let (status, response_value) = {
            let mut beh = behavior.lock().unwrap();
            if let Some(expected) = beh.require_bearer.as_deref() {
                if authorization != format!("Bearer {expected}") {
                    (401u16, json!({"code": 401, "message": "unauthorized"}))
                } else if path.ends_with("/start/check") {
                    pop_check_response(&mut beh)
                } else if path.ends_with("/start/start") {
                    (beh.start_status, beh.start_body.clone())
                } else {
                    (404u16, json!({"code": 404}))
                }
            } else if path.ends_with("/start/check") {
                pop_check_response(&mut beh)
            } else if path.ends_with("/start/start") {
                (beh.start_status, beh.start_body.clone())
            } else {
                (404u16, json!({"code": 404}))
            }
        };

        if path.ends_with("/start/start")
            && (200..300).contains(&status)
            && response_value.get("code").and_then(Value::as_i64) == Some(0)
        {
            let _ = std::fs::write(status_file, "running\n");
        }

        let payload = serde_json::to_vec(&response_value).unwrap();
        let reason = match status {
            200 => "OK",
            401 => "Unauthorized",
            _ => "Status",
        };
        let header = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&payload);
        let _ = stream.flush();
    }

    fn pop_check_response(beh: &mut MockBehavior) -> (u16, Value) {
        if beh.check_queue.len() > 1 {
            beh.check_queue.pop_front().unwrap()
        } else {
            beh.check_queue
                .front()
                .cloned()
                .unwrap_or_else(|| (200, json!({"code": 0, "data": {"dependencyApps": []}})))
        }
    }

    fn sh_quote(value: &Path) -> String {
        format!("'{}'", value.to_string_lossy().replace('\'', "'\\''"))
    }

    struct Fixture {
        // Drop order matters: stop the HTTP server and restore env before removing files/releasing lock.
        server: RecordedServer,
        _root: TempDir,
        state_dir: PathBuf,
        address: fnos::LocalAddress,
        _env_guard: EnvGuard,
        _lock: MutexGuard<'static, ()>,
    }

    impl Fixture {
        fn new(initial_token: &str) -> Self {
            let lock = env_lock().lock().unwrap_or_else(|error| error.into_inner());
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::SeqCst);
            let root_path = std::env::temp_dir()
                .join(format!("fas-fnos-app-test-{}-{unique}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root_path);
            std::fs::create_dir_all(root_path.join("cfg/profiles")).unwrap();
            std::fs::create_dir_all(root_path.join("state")).unwrap();
            let root = TempDir(root_path.clone());

            let state_dir = root_path.join("state");
            let status_file = state_dir.join("status");
            std::fs::write(&status_file, "stopped\n").unwrap();
            std::fs::write(state_dir.join("cli_mode"), "guard\n").unwrap();
            std::fs::write(state_dir.join("calls.log"), "").unwrap();

            let session_file = root_path.join("cfg/profiles/scheduler.json");
            write_session(&session_file, initial_token, "safe-code-1");

            let script_path = root_path.join("fake-fnos-cli");
            let script = format!(
                "#!/bin/sh\n\
                 state_dir={state_dir}\n\
                 session_file={session_file}\n\
                 status_file=\"$state_dir/status\"\n\
                 calls_log=\"$state_dir/calls.log\"\n\
                 joined=\" $* \"\n\
                 case \"$joined\" in\n\
                   *\" app status \"*)\n\
                     status=$(cat \"$status_file\" 2>/dev/null || printf stopped)\n\
                     printf '{{\"appName\":\"{TARGET}\",\"status\":\"%s\"}}\\n' \"$status\"\n\
                     exit 0\n\
                     ;;\n\
                   *\" login --refresh \"*)\n\
                     printf 'refresh\\n' >> \"$calls_log\"\n\
                     printf '%s\\n' '{{\"accessToken\":\"token-refreshed\",\"accessCode\":\"safe-code-2\"}}' > \"$session_file\"\n\
                     printf '{{\"token_persisted\":true,\"refresh_token_persisted\":true}}\\n'\n\
                     exit 0\n\
                     ;;\n\
                   *\" app start \"*)\n\
                     mode=$(cat \"$state_dir/cli_mode\" 2>/dev/null || printf guard)\n\
                     case \"$mode\" in\n\
                       normal)\n\
                         printf 'cli_normal_start\\n' >> \"$calls_log\"\n\
                         printf 'running\\n' > \"$status_file\"\n\
                         printf 'Started app\\n'\n\
                         exit 0\n\
                         ;;\n\
                       other_error)\n\
                         printf 'cli_other_error\\n' >> \"$calls_log\"\n\
                         echo 'Error: app-center start failed with code 10500' >&2\n\
                         exit 1\n\
                         ;;\n\
                       *)\n\
                         printf 'cli_guard\\n' >> \"$calls_log\"\n\
                         echo 'Error: app-center start has dependency app changes that require App Center UI' >&2\n\
                         exit 1\n\
                         ;;\n\
                     esac\n\
                     ;;\n\
                 esac\n\
                 echo 'unexpected fake cli args' >&2\n\
                 exit 2\n",
                state_dir = sh_quote(&state_dir),
                session_file = sh_quote(&session_file),
            );
            std::fs::write(&script_path, script).unwrap();
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

            let server = RecordedServer::start(status_file);
            let address = fnos::LocalAddress {
                url: server.base_url.clone(),
                host: "127.0.0.1".to_string(),
                port: server
                    .base_url
                    .rsplit(':')
                    .next()
                    .and_then(|port| port.parse::<u16>().ok())
                    .unwrap(),
            };
            let env_guard = EnvGuard::set(&root_path.join("cfg"), &script_path);

            Self {
                server,
                _root: root,
                state_dir,
                address,
                _env_guard: env_guard,
                _lock: lock,
            }
        }

        fn set_cli_mode(&self, mode: &str) {
            std::fs::write(self.state_dir.join("cli_mode"), format!("{mode}\n")).unwrap();
        }

        fn cli_calls(&self) -> String {
            std::fs::read_to_string(self.state_dir.join("calls.log")).unwrap()
        }
    }

    fn write_session(path: &Path, token: &str, code: &str) {
        std::fs::write(
            path,
            json!({
                "accessToken": token,
                "accessCode": code,
            })
            .to_string(),
        )
        .unwrap();
    }

    fn qwenpaw_deps_data() -> Value {
        json!({
            "isSystemVersionMatch": true,
            "dependencyApps": [
                {
                    "appName": "nodejs_v24",
                    "isInstalled": true,
                    "isMatch": true,
                    "canInstall": false,
                    "installedAppInfo": {"status": "nostart", "isMatch": false, "version": "24.24.0-1"}
                },
                {
                    "appName": "python312",
                    "isInstalled": true,
                    "isMatch": true,
                    "canInstall": false,
                    "installedAppInfo": {"status": "nostart", "isMatch": false, "version": "3.12.9"}
                }
            ]
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fnos_app_start_guard_fallback_starts_and_confirms() {
        let fixture = Fixture::new("token-initial");
        fixture.server.behavior.lock().unwrap().check_queue =
            VecDeque::from([(200, json!({"code": 0, "data": qwenpaw_deps_data()}))]);

        let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
        assert_eq!(result.as_deref(), Ok(DIRECT_STARTED), "result: {result:?}");

        let requests = fixture.server.requests();
        assert_eq!(requests.len(), 2, "requests: {requests:?}");
        assert_eq!(requests[0].path, "/ogh/ac/h/app-center/v1/start/check");
        assert_eq!(requests[1].path, "/ogh/ac/h/app-center/v1/start/start");
        assert_eq!(
            requests[0].body,
            json!({"appName": TARGET, "language": "zh-CN"})
        );
        assert_eq!(
            requests[1].body,
            json!({"appName": TARGET, "ignoreDependencies": true, "language": "zh-CN"})
        );
        for req in &requests {
            assert_eq!(req.authorization, "Bearer token-initial");
            assert_eq!(req.access_code, "safe-code-1");
            assert_eq!(req.access_source, "app");
        }

        let calls = fixture.cli_calls();
        assert_eq!(calls.matches("cli_guard").count(), 1);
        assert!(!calls.contains("refresh"), "calls: {calls}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fnos_app_start_guard_fallback_defers_unmet_dependencies_to_ui() {
        let cases = [
            (
                "not installed",
                json!({"isSystemVersionMatch": true, "dependencyApps": [{"appName": "nodejs_v24", "isInstalled": false, "isMatch": true, "canInstall": false}]}),
            ),
            (
                "top-level isMatch false",
                json!({"isSystemVersionMatch": true, "dependencyApps": [{"appName": "nodejs_v24", "isInstalled": true, "isMatch": false, "canInstall": false, "installedAppInfo": {"status": "nostart", "isMatch": true}}]}),
            ),
            (
                "canInstall true",
                json!({"isSystemVersionMatch": true, "dependencyApps": [{"appName": "nodejs_v24", "isInstalled": true, "isMatch": true, "canInstall": true}]}),
            ),
            (
                "stopped runnable dependency",
                json!({"isSystemVersionMatch": true, "dependencyApps": [{"appName": "com.other.dep", "isInstalled": true, "isMatch": true, "canInstall": false, "installedAppInfo": {"status": "stopped"}}]}),
            ),
            (
                "system version mismatch",
                json!({"isSystemVersionMatch": false, "dependencyApps": []}),
            ),
        ];
        for (label, data) in cases {
            let fixture = Fixture::new("token-initial");
            fixture.server.behavior.lock().unwrap().check_queue =
                VecDeque::from([(200, json!({"code": 0, "data": data}))]);
            let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
            assert_eq!(
                result.as_ref().map_err(String::as_str),
                Err(DEP_UI_REQUIRED),
                "case: {label}"
            );
            let requests = fixture.server.requests();
            assert_eq!(requests.len(), 1, "case {label} requests: {requests:?}");
            assert_eq!(requests[0].path, "/ogh/ac/h/app-center/v1/start/check");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fnos_app_start_fallback_refreshes_on_401_and_retries_with_new_token() {
        let fixture = Fixture::new("token-initial");
        {
            let mut beh = fixture.server.behavior.lock().unwrap();
            beh.require_bearer = Some("token-refreshed".to_string());
            beh.check_queue =
                VecDeque::from([(200, json!({"code": 0, "data": qwenpaw_deps_data()}))]);
        }

        let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
        assert_eq!(result.as_deref(), Ok(DIRECT_STARTED), "result: {result:?}");

        let calls = fixture.cli_calls();
        assert_eq!(calls.matches("refresh\n").count(), 1, "calls: {calls}");

        let requests = fixture.server.requests();
        assert_eq!(requests.len(), 3, "requests: {requests:?}");
        assert_eq!(requests[0].authorization, "Bearer token-initial");
        assert_eq!(requests[1].authorization, "Bearer token-refreshed");
        assert_eq!(requests[1].access_code, "safe-code-2");
        assert_eq!(requests[2].path, "/ogh/ac/h/app-center/v1/start/start");
        assert_eq!(requests[2].authorization, "Bearer token-refreshed");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fnos_app_start_fallback_stops_after_second_401_without_starting() {
        let fixture = Fixture::new("token-initial");
        fixture.server.behavior.lock().unwrap().require_bearer = Some("never-matches".to_string());

        let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
        assert_eq!(result.as_ref().map_err(String::as_str), Err(fnos::APP_AUTH_REQUIRED));

        let calls = fixture.cli_calls();
        assert_eq!(calls.matches("refresh\n").count(), 1, "calls: {calls}");
        let requests = fixture.server.requests();
        assert_eq!(requests.len(), 2, "requests: {requests:?}");
        assert!(requests.iter().all(|r| r.path.ends_with("/start/check")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fnos_app_start_non_guard_paths_do_not_call_http() {
        // Normal CLI start success remains untouched.
        {
            let fixture = Fixture::new("token-initial");
            fixture.set_cli_mode("normal");
            let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
            assert_eq!(result.as_deref(), Ok(NORMAL_STARTED));
            assert!(fixture.server.requests().is_empty());
        }

        // Non-guard CLI failure (e.g. 10500) never falls into direct start.
        {
            let fixture = Fixture::new("token-initial");
            fixture.set_cli_mode("other_error");
            let result = fnos::execute_app_at(&fixture.address, false, "start", TARGET).await;
            assert_eq!(
                result.as_ref().map_err(String::as_str),
                Err("飞牛应用中心拒绝当前状态下的启停操作，请在应用中心检查应用状态")
            );
            assert!(fixture.server.requests().is_empty());
        }
    }
}
