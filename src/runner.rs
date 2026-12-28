use crate::exec::{clean_output_limit, execute_step, notify_failure};
use crate::schedule::iso;
use crate::store::{Plan, RunWork};
use chrono::Local;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        text.to_string()
    } else {
        text.chars().skip(count - limit).collect()
    }
}

async fn execute_run(plan: Arc<Plan>, run: RunWork) {
    let started = Instant::now();
    let mut results = run.results;
    let mut all_ok = true;
    let mut last_message = String::new();
    // fnOS authorization is read once per run; it is re-checked on the next run.
    let fnos = plan.fnos_connection().ok().flatten();

    for index in 0..results.len() {
        if !all_ok {
            results[index].state = "skipped".to_string();
            results[index].message = "前序子任务失败，已跳过".to_string();
            continue;
        }
        results[index].state = "running".to_string();
        results[index].started_at = Some(iso(Local::now()));
        results[index].message.clear();
        if let Err(error) = plan.update_run_results(run.id, &results) {
            eprintln!("run {}: cannot persist running step: {error}", run.id);
        }
        let step_started = Instant::now();
        let (kind, action, target) = (
            results[index].kind.clone(),
            results[index].action.clone(),
            results[index].target.clone(),
        );
        let outcome = execute_step(&kind, &action, &target, fnos.as_ref()).await;
        let elapsed = step_started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let finished = iso(Local::now());
        match outcome {
            Ok(output) => {
                let cleaned = clean_output_limit(&output, 12000);
                last_message = tail_chars(&cleaned, 1000);
                results[index].state = "success".to_string();
                results[index].message = cleaned;
            }
            Err(error) => {
                all_ok = false;
                let cleaned = clean_output_limit(&error, 12000);
                last_message = tail_chars(&cleaned, 1000);
                if last_message.is_empty() {
                    last_message = "执行失败".to_string();
                }
                results[index].state = "failure".to_string();
                results[index].message = cleaned;
            }
        }
        results[index].finished_at = Some(finished);
        results[index].elapsed_ms = Some(elapsed);
        if let Err(error) = plan.update_run_results(run.id, &results) {
            eprintln!("run {}: cannot persist step result: {error}", run.id);
        }
    }

    let finished_at = iso(Local::now());
    let elapsed_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
    let message = if last_message.is_empty() {
        if all_ok {
            "执行完成".to_string()
        } else {
            "执行失败".to_string()
        }
    } else {
        last_message.clone()
    };
    if let Err(error) =
        plan.finish_run(run.id, all_ok, &results, &message, &finished_at, elapsed_ms)
    {
        eprintln!("run {}: cannot persist final state: {error}", run.id);
    }

    if !all_ok {
        if let Some(failed) = results.iter().find(|step| step.state == "failure") {
            let reason = if failed.message.is_empty() {
                message
            } else {
                failed.message.clone()
            };
            notify_failure(
                plan.clone(),
                run.name.clone(),
                failed.target.clone(),
                failed.action.clone(),
                reason,
            )
            .await;
        }
    }
}

pub async fn worker(plan: Arc<Plan>) {
    loop {
        match plan.claim_next_run() {
            Ok(Some(run)) => {
                execute_run(plan.clone(), run).await;
                continue;
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("worker queue error: {error}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        }
        tokio::select! {
            _ = plan.work.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

pub async fn ticker(plan: Arc<Plan>) {
    let mut last_slot: Option<String> = None;
    loop {
        let now = Local::now();
        let slot = now.format("%Y-%m-%d %H:%M").to_string();
        if last_slot.as_deref() != Some(slot.as_str()) {
            match plan.tick(now) {
                Ok(()) => last_slot = Some(slot),
                Err(error) => eprintln!("scheduler scan failed: {error}"),
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Lets fnOS and Docker finish booting, then restores daily windows once per
/// machine boot. The boot identifier keeps service restarts idempotent.
pub async fn boot_recovery(plan: Arc<Plan>) {
    tokio::time::sleep(Duration::from_secs(30)).await;
    let boot_id = match std::fs::read_to_string("/proc/sys/kernel/random/boot_id") {
        Ok(value) => value.trim().to_string(),
        Err(error) => {
            eprintln!("boot recovery skipped: {error}");
            return;
        }
    };
    match plan.recover_on_boot(&boot_id, Local::now()) {
        Ok(count) => {
            if count > 0 {
                println!("boot recovery queued {count} task(s)");
            }
        }
        Err(error) => eprintln!("boot recovery skipped: {error}"),
    }
}
