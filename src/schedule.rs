use crate::model::{Step, TaskRecord, Trigger, Workflow};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub fn parse_local(value: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|parsed| parsed.with_timezone(&Local))
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
                .ok()
                .and_then(|naive| Local.from_local_datetime(&naive).earliest())
        })
}

pub fn iso(dt: DateTime<Local>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn slot_key(dt: DateTime<Local>) -> String {
    dt.format("%Y-%m-%d %H:%M").to_string()
}

fn date_matches(trigger: &Trigger, date: NaiveDate) -> bool {
    match trigger.kind.as_str() {
        "once" => trigger.date.as_deref() == Some(date.format("%Y-%m-%d").to_string().as_str()),
        "weekly" => trigger
            .days
            .as_ref()
            .is_some_and(|days| days.contains(&date.weekday().num_days_from_monday())),
        "monthly" => trigger
            .days
            .as_ref()
            .is_some_and(|days| days.contains(&date.day())),
        _ => false,
    }
}

/// Steps selected by a set of trigger/time keys. With `active == None`, every
/// enabled step is returned. An empty `trigger_ids` on a step binds it to every
/// schedule, matching the upstream data model.
pub fn selected_steps<'a>(
    steps: &'a [Step],
    active: Option<&HashSet<String>>,
    include_disabled: bool,
) -> Vec<&'a Step> {
    steps
        .iter()
        .filter(|step| include_disabled || step.enabled)
        .filter(|step| match active {
            None => true,
            Some(keys) => {
                step.trigger_ids.is_empty() || step.trigger_ids.iter().any(|key| keys.contains(key))
            }
        })
        .collect()
}

fn key_set(rule: &Trigger, index: usize) -> HashSet<String> {
    let mut keys = HashSet::new();
    keys.insert(rule.id.clone());
    if let Some(ids) = &rule.time_ids {
        if let Some(key) = ids.get(index) {
            keys.insert(key.clone());
        }
    }
    keys
}

/// Trigger keys fired at the exact minute of `now`.
pub fn matching_keys(triggers: &[Trigger], now: DateTime<Local>) -> HashSet<String> {
    let clock = now.format("%H:%M").to_string();
    let minute = now.timestamp().div_euclid(60);
    let mut matched = HashSet::new();
    for rule in triggers {
        match rule.kind.as_str() {
            "interval" => {
                if let Some(minutes) = rule.minutes {
                    if minutes > 0 && minute % minutes == 0 {
                        matched.insert(rule.id.clone());
                    }
                }
            }
            "weekly" | "monthly" | "once" => {
                if !date_matches(rule, now.date_naive()) {
                    continue;
                }
                if let Some(index) = rule.times.iter().position(|value| value == &clock) {
                    matched.insert(rule.id.clone());
                    if let Some(ids) = &rule.time_ids {
                        if let Some(key) = ids.get(index) {
                            matched.insert(key.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    matched
}

fn active_clocks(rule: &Trigger, steps: &[Step]) -> Vec<String> {
    if rule.kind == "interval" {
        return vec![];
    }
    let mut clocks = Vec::new();
    for (index, clock) in rule.times.iter().enumerate() {
        let keys = key_set(rule, index);
        if !selected_steps(steps, Some(&keys), false).is_empty() {
            clocks.push(clock.clone());
        }
    }
    clocks
}

fn local_candidate(date: NaiveDate, clock: &str) -> Option<DateTime<Local>> {
    let time = NaiveTime::parse_from_str(clock, "%H:%M").ok()?;
    match Local.from_local_datetime(&date.and_time(time)) {
        chrono::LocalResult::Single(value) => Some(value),
        chrono::LocalResult::Ambiguous(first, _) => Some(first),
        chrono::LocalResult::None => None,
    }
}

fn interval_active(rule: &Trigger, steps: &[Step]) -> bool {
    let keys: HashSet<String> = [rule.id.clone()].into_iter().collect();
    !selected_steps(steps, Some(&keys), false).is_empty()
}

/// All active slots of one trigger strictly after `after` and not after `end`.
fn trigger_slots(
    rule: &Trigger,
    steps: &[Step],
    after: DateTime<Local>,
    end: Option<DateTime<Local>>,
) -> Vec<DateTime<Local>> {
    let mut slots = Vec::new();
    if rule.kind == "interval" {
        if !interval_active(rule, steps) {
            return slots;
        }
        let Some(minutes) = rule.minutes.filter(|value| *value > 0) else {
            return slots;
        };
        let minute = after.timestamp().div_euclid(60);
        let first = (minute.div_euclid(minutes) + 1) * minutes;
        let Some(mut slot) = Local.timestamp_opt(first * 60, 0).single() else {
            return slots;
        };
        // Guard against exotic timezone changes producing a non-increasing slot.
        let mut guard = 0;
        while slot <= after && guard < 8 {
            let next = (slot.timestamp().div_euclid(60).div_euclid(minutes) + 1) * minutes;
            match Local.timestamp_opt(next * 60, 0).single() {
                Some(value) if value > slot => slot = value,
                _ => break,
            }
            guard += 1;
        }
        if slot > after && end.is_none_or(|limit| slot <= limit) {
            slots.push(slot);
        }
        return slots;
    }
    let clocks = active_clocks(rule, steps);
    if clocks.is_empty() {
        return slots;
    }
    let start_date = after.date_naive();
    let end_date = end.map(|value| value.date_naive());
    let dates: Vec<NaiveDate> = match rule.kind.as_str() {
        "once" => rule
            .date
            .as_deref()
            .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
            .into_iter()
            .filter(|date| *date >= start_date && end_date.is_none_or(|last| *date <= last))
            .collect(),
        "weekly" | "monthly" => {
            let horizon_days = match end_date {
                Some(last) => (last - start_date).num_days().max(0) + 1,
                None if rule.kind == "weekly" => 15,
                None => 64,
            };
            (0..horizon_days.min(3700))
                .filter_map(|offset| start_date.checked_add_signed(Duration::days(offset)))
                .filter(|date| date_matches(rule, *date))
                .collect()
        }
        _ => vec![],
    };
    for date in dates {
        for clock in &clocks {
            if let Some(slot) = local_candidate(date, clock) {
                if slot > after && end.is_none_or(|limit| slot <= limit) {
                    slots.push(slot);
                }
            }
        }
    }
    slots.sort_unstable();
    slots.dedup();
    slots
}

pub fn held(task: &TaskRecord, slot: DateTime<Local>) -> bool {
    if task.block_reason.is_some() {
        return true;
    }
    if let Some(pause) = task.pause_until.as_deref().and_then(parse_local) {
        if slot < pause {
            return true;
        }
    }
    task.skip_slot.as_deref() == Some(slot_key(slot).as_str())
}

/// Future slots of a task in the window `(after, end]` (or unbounded when `end`
/// is `None`), excluding pauses, the skipped slot, blocked tasks and seen slots.
fn task_slots(
    task: &TaskRecord,
    after: DateTime<Local>,
    end: Option<DateTime<Local>>,
    seen: &HashSet<(i64, String)>,
) -> Vec<DateTime<Local>> {
    if !task.enabled || task.block_reason.is_some() {
        return vec![];
    }
    let mut start = after;
    if let Some(pause) = task.pause_until.as_deref().and_then(parse_local) {
        if pause > start {
            start = pause - Duration::microseconds(1);
        }
    }
    if let Some(limit) = end {
        if start >= limit {
            return vec![];
        }
    }
    let mut slots = Vec::new();
    for rule in &task.workflow.triggers {
        for slot in trigger_slots(rule, &task.workflow.steps, start, end) {
            if slot <= after || held(task, slot) {
                continue;
            }
            if seen.contains(&(task.id, slot_key(slot))) {
                continue;
            }
            slots.push(slot);
        }
    }
    slots.sort_unstable();
    slots.dedup();
    slots
}

pub fn next_scheduled(
    task: &TaskRecord,
    now: DateTime<Local>,
    seen: &HashSet<(i64, String)>,
) -> Option<DateTime<Local>> {
    task_slots(task, now, None, seen).into_iter().next()
}

pub fn manual_keys(triggers: &[Trigger], key: &str) -> Result<HashSet<String>, String> {
    for rule in triggers {
        if rule.id == key {
            let mut keys: HashSet<String> = rule
                .time_ids
                .clone()
                .unwrap_or_default()
                .into_iter()
                .collect();
            keys.insert(rule.id.clone());
            return Ok(keys);
        }
        if let Some(ids) = &rule.time_ids {
            if ids.iter().any(|value| value == key) {
                return Ok([rule.id.clone(), key.to_string()].into_iter().collect());
            }
        }
    }
    Err("找不到此执行时间".to_string())
}

/// A daily window is exactly one enabled "start" step and one enabled "stop"
/// step for the same target, each bound to a different daily clock. It enables
/// the "restore current window after boot" option.
pub fn daily_window(workflow: &Workflow) -> Option<BTreeMap<String, Step>> {
    let steps = selected_steps(&workflow.steps, None, false);
    if steps.len() != 2 {
        return None;
    }
    let actions: BTreeSet<&str> = steps.iter().map(|step| step.action.as_str()).collect();
    if actions != ["start", "stop"].into_iter().collect() {
        return None;
    }
    if steps[0].kind != steps[1].kind || steps[0].target != steps[1].target {
        return None;
    }
    let all_days: Vec<u32> = (0..=6).collect();
    let mut window: BTreeMap<String, Step> = BTreeMap::new();
    for step in steps {
        let mut clocks: BTreeSet<String> = BTreeSet::new();
        for rule in &workflow.triggers {
            if rule.kind == "interval" {
                let keys: HashSet<String> = [rule.id.clone()].into_iter().collect();
                if !selected_steps(std::slice::from_ref(step), Some(&keys), false).is_empty() {
                    return None;
                }
                continue;
            }
            let whole = step.trigger_ids.is_empty() || step.trigger_ids.contains(&rule.id);
            for (index, clock) in rule.times.iter().enumerate() {
                let selected = whole
                    || rule
                        .time_ids
                        .as_ref()
                        .and_then(|ids| ids.get(index))
                        .is_some_and(|key| step.trigger_ids.contains(key));
                if !selected {
                    continue;
                }
                if rule.kind != "weekly" || rule.days.as_ref() != Some(&all_days) {
                    return None;
                }
                clocks.insert(clock.clone());
            }
        }
        if clocks.len() != 1 {
            return None;
        }
        let clock = clocks.into_iter().next()?;
        if window.contains_key(&clock) {
            return None;
        }
        window.insert(clock, step.clone());
    }
    (window.len() == 2).then_some(window)
}

/// After a boot, decide whether the current daily window implies one catch-up
/// action. Explicitly skipped minutes are respected.
pub fn recovery_step(task: &TaskRecord, now: DateTime<Local>) -> Option<Step> {
    if !task.enabled || task.block_reason.is_some() || !task.workflow.resume_on_boot {
        return None;
    }
    if held(task, now) {
        return None;
    }
    let window = daily_window(&task.workflow)?;
    let clock = now.format("%H:%M").to_string();
    if window.contains_key(&clock) {
        return None;
    }
    let (day, recent) = match window.keys().filter(|key| **key < clock).max() {
        Some(key) => (now.date_naive(), key.clone()),
        None => (
            now.date_naive() - Duration::days(1),
            window.keys().max()?.clone(),
        ),
    };
    let key = format!("{day} {recent}");
    if task.skip_slot.as_deref() == Some(key.as_str()) {
        return None;
    }
    window.get(&recent).cloned()
}

/// Preview rows for the next 24 hours, grouped by minute. Rows are capped at
/// 200; `next` is the cursor for loading more.
pub fn preview_events(
    tasks: &[TaskRecord],
    now: DateTime<Local>,
    seen: &HashSet<(i64, String)>,
    after: Option<DateTime<Local>>,
) -> Value {
    let end = now + Duration::hours(24);
    let start = after.map(|value| value.max(now)).unwrap_or(now);
    let mut raw: Vec<(DateTime<Local>, i64, usize, Vec<Step>)> = Vec::new();
    for task in tasks {
        for slot in task_slots(task, start, Some(end), seen) {
            let keys = matching_keys(&task.workflow.triggers, slot);
            let steps: Vec<Step> = selected_steps(&task.workflow.steps, Some(&keys), false)
                .into_iter()
                .cloned()
                .collect();
            if !steps.is_empty() {
                raw.push((slot, task.id, task.id as usize, steps));
            }
        }
    }
    raw.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));

    let mut grouped: BTreeMap<DateTime<Local>, Vec<(i64, Vec<Step>)>> = BTreeMap::new();
    for (slot, task_id, _, steps) in raw {
        grouped.entry(slot).or_default().push((task_id, steps));
    }

    // Detect opposing actions on the same target at the same minute across tasks.
    let mut conflicts: HashSet<(String, String)> = HashSet::new();
    let mut action_map: HashMap<(String, String), (HashSet<i64>, HashSet<i64>)> = HashMap::new();
    for group in grouped.values() {
        for (task_id, steps) in group {
            for step in steps {
                if matches!(step.action.as_str(), "start" | "stop") {
                    let entry = action_map
                        .entry((step.kind.clone(), step.target.clone()))
                        .or_default();
                    if step.action == "start" {
                        entry.0.insert(*task_id);
                    } else {
                        entry.1.insert(*task_id);
                    }
                }
            }
        }
    }
    for (target, (starts, stops)) in action_map {
        let mut union = starts.clone();
        union.extend(stops.iter().copied());
        if !starts.is_empty() && !stops.is_empty() && union.len() > 1 {
            conflicts.insert(target);
        }
    }

    let by_id: HashMap<i64, &TaskRecord> = tasks.iter().map(|task| (task.id, task)).collect();
    let mut events: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    for (slot, group) in grouped {
        if events.len() + group.len() > 200 {
            cursor = events
                .last()
                .and_then(|event| event.get("at"))
                .and_then(Value::as_str)
                .map(str::to_string);
            break;
        }
        for (task_id, steps) in group {
            let Some(task) = by_id.get(&task_id) else {
                continue;
            };
            let mut row_conflicts: BTreeSet<String> = BTreeSet::new();
            for step in &steps {
                if matches!(step.action.as_str(), "start" | "stop")
                    && conflicts.contains(&(step.kind.clone(), step.target.clone()))
                {
                    row_conflicts.insert(step.target.clone());
                }
            }
            events.push(json!({
                "at": iso(slot),
                "id": task_id,
                "name": task.name,
                "steps": steps,
                "conflicts": row_conflicts,
            }));
        }
    }
    json!({
        "start": iso(now),
        "end": iso(end),
        "events": events,
        "next": cursor,
    })
}
