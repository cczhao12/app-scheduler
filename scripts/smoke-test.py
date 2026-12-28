#!/usr/bin/env python3
"""Repeatable end-to-end smoke test for the Rust scheduler (standard library only).

It launches a local server with fake appcenter-cli, docker and Bark endpoints,
then verifies task CRUD, timing controls, manual and scheduled execution, Bark
failure delivery, preview conflict detection, backup import/export and upstream
database migration. No network or fnOS host is required.

Usage:
    python3 scripts/smoke-test.py [path/to/scheduler-server]
"""

from __future__ import annotations

import datetime as dt
import json
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BINARIES = [
    ROOT / "target/x86_64-unknown-linux-musl/release/scheduler-server",
    ROOT / "target/x86_64-unknown-linux-musl/debug/scheduler-server",
]


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def write(path: Path, text: str, executable: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    if executable:
        path.chmod(0o755)


def make_fixtures(base: Path) -> dict[str, Path]:
    apps = base / "apps"
    state = base / "state"
    state.mkdir(parents=True)
    for app_id, manifest in {
        "trim.media": 'appname=trim.media\ndisplay_name=${trim.media.name}\nctl_stop=true\n',
        "qbittorrent": "appname=qbittorrent\ndisplay_name=qBittorrent\nctl_stop=true\n",
        "brokenapp": "appname=brokenapp\ndisplay_name=故障演示\nctl_stop=true\n",
        "fn-app-scheduler": "appname=fn-app-scheduler\ndisplay_name=定时启停\nctl_stop=false\n",
    }.items():
        write(apps / app_id / "manifest", manifest)
    write(apps / "trim.media/i18n/zh-CN", "[trim.media]\nname=飞牛影视\n")
    (state / "trim.media").write_text("running\n")
    (state / "qbittorrent").write_text("stopped\n")
    (state / "brokenapp").write_text("stopped\n")
    (state / "container-moviebox").write_text("running\n")
    appcenter = base / "fake-appcenter"
    write(appcenter, """#!/bin/bash
STATE="__STATE__"; cmd="$1"; app="$2"
case "$cmd" in
  status) [ -f "$STATE/$app" ] && cat "$STATE/$app" || echo noinstall ;;
  start) if [ "$app" = brokenapp ]; then echo "[Error] dependency missing for $app"; exit 1; fi; echo running > "$STATE/$app"; echo "started $app" ;;
  stop) echo stopped > "$STATE/$app"; echo "stopped $app" ;;
  *) exit 1 ;;
esac
""".replace("__STATE__", str(state)), True)
    docker = base / "fake-docker"
    write(docker, """#!/bin/bash
STATE="__STATE__"
if [ "$1" = ps ]; then echo '{"Names":"moviebox","Image":"linuxserver/emby:latest","State":"running"}'; exit 0; fi
if [ "$1" = inspect ]; then
  if [ "$3" = "{{.Config.Image}}" ]; then echo "linuxserver/emby:latest"; exit 0; fi
  cat "$STATE/container-moviebox"; exit 0
fi
if [ "$1" = start ]; then echo running > "$STATE/container-moviebox"; echo moviebox; exit 0; fi
if [ "$1" = stop ]; then echo exited > "$STATE/container-moviebox"; echo moviebox; exit 0; fi
if [ "$1" = pull ]; then echo "Pulled $2"; exit 0; fi
exit 1
""".replace("__STATE__", str(state)), True)
    return {"apps": apps, "state": state, "appcenter": appcenter, "docker": docker}


class BarkRecorder:
    def __init__(self) -> None:
        self.records: list[dict] = []
        self.lock = threading.Lock()
        recorder = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802
                length = int(self.headers.get("Content-Length", "0"))
                try:
                    data = json.loads(self.rfile.read(length))
                except ValueError:
                    data = {}
                with recorder.lock:
                    recorder.records.append({"path": self.path, "body": data})
                if data.get("device_key") == "bad-key":
                    payload = {"code": 400, "message": "device token does not exist"}
                else:
                    payload = {"code": 200, "message": "success", "timestamp": 0}
                raw = json.dumps(payload).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, *_args) -> None:
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


class Server:
    def __init__(self, binary: Path, fixtures: dict[str, Path], db: Path, port: int) -> None:
        env = dict(os.environ)
        env.update({
            "SCHEDULER_APPS_DIR": str(fixtures["apps"]),
            "SCHEDULER_APPCENTER_BIN": str(fixtures["appcenter"]),
            "SCHEDULER_DOCKER_BIN": str(fixtures["docker"]),
        })
        self.log = open(db.with_suffix(".log"), "w", encoding="utf-8")
        self.process = subprocess.Popen(
            [str(binary), "--listen", f"127.0.0.1:{port}", "--db", str(db)],
            env=env, stdout=self.log, stderr=subprocess.STDOUT, cwd=str(ROOT),
        )
        self.base = f"http://127.0.0.1:{port}"
        deadline = time.time() + 8
        while time.time() < deadline:
            try:
                if self.get("/api/health")["ok"]:
                    return
            except Exception:
                time.sleep(0.15)
        raise RuntimeError(f"server did not start; see {db.with_suffix('.log')}")

    def close(self) -> None:
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGTERM)
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
        self.log.close()

    def get(self, path: str):
        with urllib.request.urlopen(self.base + path, timeout=10) as response:
            return json.loads(response.read())

    def post(self, path: str, payload: dict):
        request = urllib.request.Request(
            self.base + path, data=json.dumps(payload).encode(), method="POST",
            headers={"Content-Type": "application/json", "X-Scheduler-Request": "1"},
        )
        with urllib.request.urlopen(request, timeout=15) as response:
            return json.loads(response.read())

    def post_status(self, path: str, payload: dict) -> tuple[int, dict]:
        try:
            request = urllib.request.Request(
                self.base + path, data=json.dumps(payload).encode(), method="POST",
                headers={"Content-Type": "application/json", "X-Scheduler-Request": "1"},
            )
            with urllib.request.urlopen(request, timeout=15) as response:
                return response.status, json.loads(response.read())
        except urllib.error.HTTPError as error:
            return error.code, json.loads(error.read())

    def state(self) -> dict:
        return self.get("/api/state")

    def task(self, name: str) -> dict:
        return next(task for task in self.state()["tasks"] if task["name"] == name)

    def wait_run(self, task_id: int, timeout: float = 15) -> dict:
        deadline = time.time() + timeout
        while time.time() < deadline:
            runs = [run for run in self.state()["runs"] if run["task_id"] == task_id]
            if runs and runs[0]["state"] not in ("queued", "running"):
                return runs[0]
            time.sleep(0.25)
        raise AssertionError(f"run for task {task_id} did not finish")


def daily_plan(name: str, target: str, kind: str = "app", action: str = "start", times: str = "12:00") -> dict:
    return {
        "name": name, "enabled": True,
        "triggers": [{"id": "t1", "type": "weekly", "days": [0, 1, 2, 3, 4, 5, 6], "times": [times]}],
        "steps": [{"kind": kind, "target": target, "action": action, "enabled": True, "trigger_ids": ["t1"]}],
        "resume_on_boot": False,
    }


def main() -> int:
    binary = Path(sys.argv[1]) if len(sys.argv) > 1 else next((path for path in DEFAULT_BINARIES if path.is_file()), None)
    if binary is None or not binary.is_file():
        print("scheduler-server binary not found; build it first or pass its path", file=sys.stderr)
        return 2
    binary = binary.resolve()
    checks: list[str] = []

    def ok(label: str) -> None:
        checks.append(label)
        print(f"  PASS  {label}")

    work = Path(tempfile.mkdtemp(prefix="fas-smoke-"))
    fixtures = make_fixtures(work)
    bark = BarkRecorder()
    server: Server | None = None
    migrated: Server | None = None
    try:
        port = free_port()
        server = Server(binary, fixtures, work / "plan.sqlite3", port)
        ok("server starts in local mode and reports healthy")

        # 1. Validation and CRUD
        status, body = server.post_status("/api/tasks", daily_plan("坏目标", "fn-app-scheduler"))
        assert status == 400 and "调度器" in body["error"], body
        ikuai = daily_plan("旧模块", "rule-1", kind="app")
        ikuai["steps"][0]["kind"] = "ikuai"
        status, body = server.post_status("/api/tasks", ikuai)
        assert status == 400 and "爱快" in body["error"], body
        ok("plan validation rejects protected apps and the removed router module")

        media_id = server.post("/api/tasks", daily_plan("午间影视", "trim.media"))["id"]
        fail_id = server.post("/api/tasks", daily_plan("故障演示", "brokenapp"))["id"]
        docker_id = server.post("/api/tasks", daily_plan("Docker 启动", "moviebox", kind="container"))["id"]
        assert server.task("午间影视")["next_run"].endswith("12:00:00+08:00") or "T12:00:00" in server.task("午间影视")["next_run"]
        targets = server.get("/api/targets/app")
        assert targets["ok"] and [item["label"] for item in targets["items"]] == ["qBittorrent", "故障演示", "飞牛影视"], targets
        assert server.get("/api/targets/container")["items"][0]["id"] == "moviebox"
        ok("creates plans and discovers fake fnOS apps and Docker containers")

        # 2. Bark settings and test
        bark_settings = {"enabled": True, "server_url": bark.url, "device_key": "smoke-key-001",
                         "group": "NAS", "icon": "https://example.com/icon.png", "level": "timeSensitive", "sound": "bell"}
        view = server.post("/api/bark", bark_settings)
        assert view["enabled"] is True and view["key_set"] is True and "device_key" not in view
        status, body = server.post_status("/api/bark", dict(bark_settings, server_url="https://bark.example.com", device_key=""))
        assert status == 400 and "重新填写" in body["error"], body
        view = server.post("/api/bark/test", {})
        assert view["last"]["ok"] is True and bark.records[-1]["body"]["device_key"] == "smoke-key-001"
        assert bark.records[-1]["body"]["title"] == "定时启停测试通知"
        ok("Bark settings stay masked, reject silent server changes, and deliver a test push")

        # 2b. fnOS authorization endpoints (no real fnos-cli or NAS required)
        fnos = server.get("/api/fnos")
        assert fnos["configured"] is False and fnos["url"] == "" and fnos["docker"] is False, fnos
        assert server.state()["fnos"]["configured"] is False
        status, body = server.post_status("/api/fnos/begin", {"url": "http://127.0.0.1:5667", "tls_insecure": False})
        assert status == 400 and "HTTPS" in body["error"], body
        status, body = server.post_status("/api/fnos/begin", {"url": "https://127.0.0.1:5667", "tls_insecure": False})
        assert status == 400 and "回环" in body["error"], body
        status, body = server.post_status("/api/fnos/begin", {"url": "https://example.com:5667", "tls_insecure": False})
        assert status == 400 and "IP" in body["error"], body
        status, body = server.post_status("/api/fnos/check", {})
        assert status == 400 and "请先完成飞牛授权" in body["error"], body
        status, body = server.post_status("/api/fnos/confirm", {"code": "abc"})
        assert status == 400 and "重新生成" in body["error"], body
        status, body = server.post_status("/api/fnos/disconnect", {})
        assert status == 200 and body["configured"] is False, body
        assert server.get("/api/targets/container")["ok"] is True
        ok("fnOS authorization endpoints reject non-local targets and unauthenticated confirmation")

        # 3. Manual success and failure runs
        runs_before = len(bark.records)
        server.post(f"/api/tasks/{media_id}/run", {"trigger_id": None})
        run = server.wait_run(media_id)
        assert run["state"] == "success" and [step["state"] for step in run["results"]] == ["success"], run
        assert "已在运行" in run["results"][0]["message"]
        assert len(bark.records) == runs_before, "success must not trigger Bark"
        server.post(f"/api/tasks/{fail_id}/run", {"trigger_id": None})
        run = server.wait_run(fail_id)
        assert run["state"] == "failure" and "dependency missing" in run["results"][0]["message"], run
        push = bark.records[-1]["body"]
        assert push["title"] == "定时启停任务失败" and "任务：故障演示" in push["body"] and "brokenapp" in push["body"], push
        view = server.get("/api/bark")
        assert view["last"]["ok"] is True and len(bark.records) == runs_before + 1
        ok("manual runs record per-step output; only the failed run sends one Bark push")

        # 4. Docker pull run
        pull = daily_plan("Docker 拉取", "moviebox", kind="container", action="pull")
        pull_id = server.post("/api/tasks", pull)["id"]
        server.post(f"/api/tasks/{pull_id}/run", {"trigger_id": None})
        run = server.wait_run(pull_id)
        assert run["state"] == "success" and "Pulled linuxserver/emby:latest" in run["results"][0]["message"], run
        ok("Docker container pull executes through the docker CLI and captures output")

        # 5. Timing controls
        server.post(f"/api/tasks/{media_id}/timing", {"action": "skip"})
        task = server.task("午间影视")
        assert task["skip_slot"] == "2026-12-28 12:00" or task["skip_slot"], task
        assert task["next_run"] != task["skip_slot"]
        server.post(f"/api/tasks/{media_id}/timing", {"action": "undo"})
        assert server.task("午间影视")["skip_slot"] is None
        until = (dt.datetime.now() + dt.timedelta(hours=2)).strftime("%Y-%m-%dT%H:%M")
        server.post(f"/api/tasks/{media_id}/timing", {"action": "pause", "until": until})
        assert server.task("午间影视")["pause_until"] is not None
        server.post(f"/api/tasks/{media_id}/timing", {"action": "resume"})
        assert server.task("午间影视")["pause_until"] is None
        status, body = server.post_status(f"/api/tasks/{media_id}/timing", {"action": "pause", "until": "2020-01-01T00:00"})
        assert status == 400, body
        ok("skip, undo, pause and resume update task timing with past dates rejected")

        # 6. Preview conflicts
        conflict = daily_plan("午间影视-冲突", "trim.media", action="stop", times="12:00")
        conflict_id = server.post("/api/tasks", conflict)["id"]
        preview = server.get("/api/preview")
        noon = [event for event in preview["events"] if "T12:00:00" in event["at"]]
        flagged = [event for event in noon if event["conflicts"]]
        assert len(flagged) == 2 and all(event["conflicts"] == ["trim.media"] for event in flagged), flagged
        assert any(event["name"] == "午间影视" for event in flagged) and any(event["name"] == "午间影视-冲突" for event in flagged)
        server.post(f"/api/tasks/{conflict_id}/delete", {})
        ok("preview groups the next 24 hours and flags opposing actions on the same target")

        # 7. Backup export / import
        export = server.get("/api/plans/export")
        assert export["format"] == "fn-app-scheduler-rust" and len(export["plans"]) == 4, export["plans"]
        imported = server.post("/api/plans/import", export)
        assert imported["count"] == 4, imported
        assert all(not task["enabled"] for task in server.state()["tasks"][-4:])
        ok("backup export/import round-trips plans and imports them disabled")

        # 8. Scheduled tick (wait for the next local minute)
        now = dt.datetime.now()
        target = (now + dt.timedelta(minutes=1)).replace(second=0, microsecond=0)
        scheduled = {
            "name": "定时触发", "enabled": True,
            "triggers": [{"id": "t1", "type": "once", "date": target.strftime("%Y-%m-%d"), "times": [target.strftime("%H:%M")]}],
            "steps": [{"kind": "app", "target": "qbittorrent", "action": "start", "enabled": True, "trigger_ids": ["t1"]}],
        }
        scheduled_id = server.post("/api/tasks", scheduled)["id"]
        print(f"  ....  waiting for the {target.strftime('%H:%M')} scheduler tick (up to 80s)")
        run = server.wait_run(scheduled_id, timeout=85)
        assert run["state"] == "success" and run["slot"] and run["results"][0]["state"] == "success", run
        assert (fixtures["state"] / "qbittorrent").read_text().strip() == "running"
        ok("the minute ticker enqueues a due plan and the worker starts the target")

        # 9. Upstream database migration through the real binary
        migrated_db = work / "upstream.sqlite3"
        conn = sqlite3.connect(migrated_db)
        conn.executescript("""
            CREATE TABLE tasks (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, kind TEXT NOT NULL,
              target TEXT NOT NULL, action TEXT NOT NULL, time TEXT NOT NULL, days INTEGER NOT NULL,
              enabled INTEGER NOT NULL, owner TEXT NOT NULL, last_run TEXT, workflow TEXT);
            CREATE TABLE runs (id INTEGER PRIMARY KEY, task_id INTEGER NOT NULL, name TEXT NOT NULL,
              kind TEXT NOT NULL, target TEXT NOT NULL, action TEXT NOT NULL, slot TEXT, queued TEXT NOT NULL,
              owner TEXT NOT NULL, state TEXT NOT NULL, message TEXT NOT NULL DEFAULT '',
              results TEXT, started_at TEXT, finished_at TEXT, elapsed_ms INTEGER, UNIQUE(task_id, slot));
            CREATE TABLE seen (task_id INTEGER NOT NULL, slot TEXT NOT NULL, PRIMARY KEY(task_id, slot));
            CREATE TABLE task_timing (task_id INTEGER PRIMARY KEY, pause_until TEXT, skip_slot TEXT);
            CREATE TABLE scheduler_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE notification_preferences (id INTEGER PRIMARY KEY, channel TEXT NOT NULL, url TEXT NOT NULL, secret TEXT NOT NULL);
            CREATE TABLE ikuai_connection (id INTEGER PRIMARY KEY, url TEXT NOT NULL, token TEXT NOT NULL, tls_insecure INTEGER NOT NULL DEFAULT 0);
            INSERT INTO notification_preferences VALUES (1,'webhook','https://example.invalid/hook','secret');
            INSERT INTO ikuai_connection VALUES (1,'https://192.168.1.1','router-token',0);
            INSERT INTO scheduler_state VALUES ('docker_connection','{"token":"legacy-oauth"}');
            INSERT INTO tasks (name,kind,target,action,time,days,enabled,owner,last_run,workflow)
              VALUES ('上游旧任务','app','trim.media','start','08:00',127,1,'1000','2026-12-27T12:00:00+08:00',NULL);
            INSERT INTO tasks (name,kind,target,action,time,days,enabled,owner,last_run,workflow)
              VALUES ('上游路由器任务','ikuai','ik-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-1','start','09:00',127,1,'1000',NULL,
              '{"triggers":[{"id":"weekly","type":"weekly","days":[0,1,2,3,4,5,6],"times":["09:00"]}],"steps":[{"kind":"ikuai","target":"ik-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-1","action":"start","enabled":true,"trigger_ids":[]}]}');
        """)
        conn.commit()
        conn.close()
        migrated = Server(binary, fixtures, migrated_db, free_port())
        tasks = migrated.state()["tasks"]
        assert len(tasks) == 2 and tasks[0]["blocked"] is False and tasks[1]["blocked"] is True
        assert tasks[0]["next_run"] is not None and tasks[0]["last_run"] == "2026-12-27T12:00:00+08:00"
        assert "爱快" in tasks[1]["block_reason"]
        conn = sqlite3.connect(migrated_db)
        assert conn.execute("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('ikuai_connection','notification_preferences','notification_destinations')").fetchone()[0] == 0
        assert conn.execute("SELECT count(*) FROM scheduler_state WHERE key='docker_connection'").fetchone()[0] == 0
        conn.close()
        migrated.close()
        migrated = None
        ok("upstream database migrates with plans and history; removed modules and secrets are purged")

        print(f"\nSmoke test passed: {len(checks)} checks")
        return 0
    except Exception as error:  # noqa: BLE001
        import traceback
        traceback.print_exc()
        print(f"\nSmoke test failed after {len(checks)} checks: {error}", file=sys.stderr)
        return 1
    finally:
        if migrated is not None:
            migrated.close()
        if server is not None:
            server.close()
        bark.close()
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
