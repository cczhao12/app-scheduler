#!/usr/bin/env python3
"""Verify the x86 fnOS FPK produced by scripts/build-fpk.sh.

Checks the outer archive, manifest checksum, inner app payload, ELF architecture,
static linking, icons, permissions, and that no upstream personal identifiers
or UI modules slipped into the package. Stdlib only, safe against traversal.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import posixpath
import struct
import sys
import tarfile
from pathlib import Path, PurePosixPath

EXPECTED_APP = "fn-app-scheduler"
REQUIRED_OUTER = {
    "manifest", "app.tgz", "cmd/main", "config/privilege", "config/resource",
    "wizard/uninstall", "ICON.PNG", "ICON_256.PNG",
}
REQUIRED_INNER = {
    "bin/scheduler-server", "vendor/fnos-cli/linux-x64", "ui/config",
    "ui/images/icon_64.png", "ui/images/icon_256.png", "config/privilege", "config/resource",
}
FNOS_CLI_NAME = "vendor/fnos-cli/linux-x64"
FNOS_CLI_VERSION = "0.7.0"
FNOS_CLI_SIZE = 7664856
FNOS_CLI_SHA256 = "6d4d110cf3aedc0e5d5c6df305de1c0e9b4342547a8f2294fce4e63e135aea38"
FNOS_NOTICES = ("vendor/fnos-cli/LICENSE", "vendor/fnos-cli/THIRD_PARTY_NOTICES.txt")
ALLOWED_ELF = {"bin/scheduler-server", FNOS_CLI_NAME}
FORBIDDEN_NAMES = {".env", ".git", ".DS_Store", "id_rsa", "credentials.json", "secrets.json"}
FORBIDDEN_SUFFIXES = (".pem", ".key", ".p12", ".pfx")


def fail(errors: list[str], message: str) -> None:
    errors.append(message)


def safe_name(name: str) -> bool:
    if not name or name.startswith("/") or "\\" in name or "\x00" in name:
        return False
    path = PurePosixPath(name)
    return ".." not in path.parts


def bad_member(name: str) -> bool:
    parts = [part.lower() for part in PurePosixPath(name).parts]
    base = parts[-1] if parts else ""
    return base in FORBIDDEN_NAMES or base.endswith(FORBIDDEN_SUFFIXES) or ".git" in parts


def parse_manifest(text: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        fields[key.strip()] = value.strip()
    return fields


def png_size(data: bytes) -> tuple[int, int] | None:
    if len(data) < 24 or data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", data[16:24])


def elf_info(data: bytes) -> dict[str, object]:
    if len(data) < 64 or data[:4] != b"\x7fELF":
        return {"is_elf": False}
    elf_class = data[4]
    little = data[5] == 1
    endian = "<" if little else ">"
    if elf_class != 2:
        return {"is_elf": True, "class": elf_class, "error": "not 64-bit"}
    machine = struct.unpack_from(endian + "H", data, 18)[0]
    e_phoff = struct.unpack_from(endian + "Q", data, 32)[0]
    e_phentsize = struct.unpack_from(endian + "H", data, 54)[0]
    e_phnum = struct.unpack_from(endian + "H", data, 56)[0]
    has_interp = False
    for index in range(e_phnum):
        offset = e_phoff + index * e_phentsize
        if offset + 4 > len(data):
            break
        p_type = struct.unpack_from(endian + "I", data, offset)[0]
        if p_type == 3:  # PT_INTERP
            has_interp = True
            break
    return {
        "is_elf": True, "class": elf_class, "little_endian": little,
        "machine": machine, "machine_name": {62: "x86_64", 183: "aarch64"}.get(machine, str(machine)),
        "static_no_interp": not has_interp,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("fpk", type=Path)
    parser.add_argument("--version", default=None)
    parser.add_argument("--audit", type=Path, default=None)
    args = parser.parse_args()

    errors: list[str] = []
    warnings: list[str] = []
    audit: dict[str, object] = {"file": str(args.fpk)}
    data = args.fpk.read_bytes() if args.fpk.is_file() else b""
    if not data:
        print(f"ERROR: FPK not found or empty: {args.fpk}", file=sys.stderr)
        return 1
    audit["size_bytes"] = len(data)
    audit["sha256"] = hashlib.sha256(data).hexdigest()
    audit["md5"] = hashlib.md5(data).hexdigest()

    outer_members: dict[str, tarfile.TarInfo] = {}
    app_bytes = b""
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
            for member in archive.getmembers():
                if not safe_name(member.name):
                    fail(errors, f"outer archive has unsafe path: {member.name!r}")
                    continue
                if bad_member(member.name):
                    fail(errors, f"outer archive contains forbidden file: {member.name}")
                if member.name in outer_members:
                    fail(errors, f"outer archive contains duplicate member: {member.name}")
                outer_members[member.name] = member
                if member.isfile() and member.name == "app.tgz":
                    app_bytes = archive.extractfile(member).read()
            missing = sorted(REQUIRED_OUTER - set(outer_members))
            if missing:
                fail(errors, f"outer archive is missing: {', '.join(missing)}")
            for name in ("cmd/main", "cmd/install_init", "cmd/install_callback", "cmd/upgrade_init",
                         "cmd/upgrade_callback", "cmd/uninstall_init", "cmd/uninstall_callback",
                         "cmd/config_init", "cmd/config_callback"):
                member = outer_members.get(name)
                if member is None or not member.isfile():
                    fail(errors, f"missing lifecycle script: {name}")
                elif not (member.mode & 0o111):
                    fail(errors, f"lifecycle script is not executable: {name}")
            manifest_text = archive.extractfile("manifest").read().decode("utf-8") if "manifest" in outer_members else ""
            cmd_main = archive.extractfile("cmd/main").read().decode("utf-8") if "cmd/main" in outer_members else ""
            ui_config_text = ""
            icon_small = archive.extractfile("ICON.PNG").read() if "ICON.PNG" in outer_members else b""
            icon_large = archive.extractfile("ICON_256.PNG").read() if "ICON_256.PNG" in outer_members else b""
    except (tarfile.TarError, OSError, EOFError) as error:
        print(f"ERROR: cannot open outer FPK archive: {error}", file=sys.stderr)
        return 1

    fields = parse_manifest(manifest_text)
    audit["manifest"] = {key: fields.get(key) for key in (
        "appname", "version", "display_name", "platform", "maintainer", "maintainer_url",
        "desktop_uidir", "desktop_applaunchname", "os_min_version", "ctl_stop",
    )}
    if fields.get("appname") != EXPECTED_APP:
        fail(errors, f"manifest appname must be {EXPECTED_APP}")
    if fields.get("platform") != "x86":
        fail(errors, f"manifest platform must be x86, got {fields.get('platform')!r}")
    if args.version and fields.get("version") != args.version:
        fail(errors, f"manifest version {fields.get('version')!r} != expected {args.version!r}")
    if fields.get("desktop_uidir") != "ui":
        fail(errors, "manifest desktop_uidir must be ui")
    if fields.get("desktop_applaunchname") != "fn-app-scheduler.Application":
        fail(errors, "unexpected desktop_applaunchname")
    for field in ("maintainer", "maintainer_url", "desc", "changelog"):
        if not fields.get(field):
            warnings.append(f"manifest field is empty: {field}")
    if "autool" in manifest_text.lower():
        fail(errors, "manifest contains upstream personal identifier")

    if not app_bytes:
        fail(errors, "app.tgz is empty")
    else:
        checksum = fields.get("checksum", "")
        actual_md5 = hashlib.md5(app_bytes).hexdigest()
        audit["app_tgz_md5"] = actual_md5
        if checksum != actual_md5:
            fail(errors, f"manifest checksum mismatch: {checksum!r} != {actual_md5}")

    inner_members: dict[str, tarfile.TarInfo] = {}
    binary = b""
    fnos_cli = b""
    if app_bytes:
        try:
            with tarfile.open(fileobj=io.BytesIO(app_bytes), mode="r:gz") as inner:
                for member in inner.getmembers():
                    if not safe_name(member.name):
                        fail(errors, f"inner archive has unsafe path: {member.name!r}")
                        continue
                    if bad_member(member.name):
                        fail(errors, f"inner archive contains forbidden file: {member.name}")
                    if member.name in inner_members:
                        fail(errors, f"inner archive contains duplicate member: {member.name}")
                    inner_members[member.name] = member
                    if member.isfile() and member.name == "bin/scheduler-server":
                        binary = inner.extractfile(member).read()
                    if member.isfile() and member.name == FNOS_CLI_NAME:
                        fnos_cli = inner.extractfile(member).read()
                    if member.isfile() and member.name == "ui/config":
                        ui_config_text = inner.extractfile(member).read().decode("utf-8")
                missing = sorted(REQUIRED_INNER - set(inner_members))
                if missing:
                    fail(errors, f"inner archive is missing: {', '.join(missing)}")
                for name in ("bin/scheduler-server", FNOS_CLI_NAME, "ui/images/icon_64.png",
                             "ui/images/icon_256.png", "ui/config"):
                    member = inner_members.get(name)
                    if member is None:
                        continue
                    expected_mode = 0o755 if name in ALLOWED_ELF else 0o644
                    if (member.mode & 0o777) != expected_mode:
                        fail(errors, f"{name} mode is {oct(member.mode & 0o777)}, expected {oct(expected_mode)}")
                if "bin/scheduler-server" in inner_members:
                    member = inner_members["bin/scheduler-server"]
                    if member.size > 40 * 1024 * 1024:
                        fail(errors, f"binary is unexpectedly large: {member.size} bytes")
                    if member.size < 500_000:
                        fail(errors, f"binary is unexpectedly small: {member.size} bytes")
                for name in FNOS_NOTICES:
                    if name not in inner_members:
                        fail(errors, f"inner archive is missing the fnos-cli notice: {name}")
                # Only the scheduler and the pinned fnos-cli runtime may be ELF binaries.
                for name, member in inner_members.items():
                    if member.isfile() and name not in ALLOWED_ELF:
                        head = inner.extractfile(member).read(4)
                        if head == b"\x7fELF":
                            fail(errors, f"unexpected extra ELF binary: {name}")
        except (tarfile.TarError, OSError, EOFError) as error:
            fail(errors, f"cannot open inner app.tgz: {error}")

    if fnos_cli:
        fnos_info = elf_info(fnos_cli)
        audit["fnos_cli"] = dict(
            fnos_info, version=FNOS_CLI_VERSION, size_bytes=len(fnos_cli),
            sha256=hashlib.sha256(fnos_cli).hexdigest(),
        )
        if len(fnos_cli) != FNOS_CLI_SIZE or audit["fnos_cli"]["sha256"] != FNOS_CLI_SHA256:
            fail(errors, "fnos-cli runtime does not match the pinned size/SHA-256")
        if not fnos_info.get("is_elf") or fnos_info.get("machine") != 62:
            fail(errors, "fnos-cli runtime must be an x86_64 ELF binary")

    if binary:
        info = elf_info(binary)
        audit["binary"] = dict(info, size_bytes=len(binary))
        if not info.get("is_elf"):
            fail(errors, "scheduler-server is not an ELF binary")
        elif info.get("machine") != 62:
            fail(errors, f"scheduler-server must be x86_64 (machine 62), got {info.get('machine')}")
        elif not info.get("static_no_interp"):
            fail(errors, "scheduler-server must be statically linked (no PT_INTERP) for fnOS portability")
        if b"autool" in binary.lower() or b"github.com/autool" in binary.lower():
            fail(errors, "scheduler-server contains upstream personal identifiers")
        for label, needle in (("--socket", b"--socket"), ("--db", b"--db"), ("Bark API route", b"/bark/test")):
            if needle not in binary:
                fail(errors, f"scheduler-server is missing expected marker: {label}")
        if b"notification_destinations" not in binary:
            warnings.append("binary does not mention legacy notification table cleanup")

    for name, icon in (("ICON.PNG", icon_small), ("ICON_256.PNG", icon_large)):
        size = png_size(icon)
        if size is None:
            fail(errors, f"{name} is not a PNG")
        elif name == "ICON.PNG" and size != (64, 64):
            fail(errors, f"ICON.PNG must be 64x64, got {size}")
        elif name == "ICON_256.PNG" and size != (256, 256):
            fail(errors, f"ICON_256.PNG must be 256x256, got {size}")
        if len(icon) > 1024 * 1024:
            fail(errors, f"{name} exceeds 1 MiB")

    try:
        ui_config = json.loads(ui_config_text) if ui_config_text else {}
        entry = ui_config.get(".url", {}).get("fn-app-scheduler.Application", {})
        if entry.get("type") != "iframe" or entry.get("gatewayPrefix") != "/app/fn-app-scheduler":
            fail(errors, "ui/config gateway entry is invalid")
        if entry.get("gatewaySocket") != "app.sock" or entry.get("url") != "/app/fn-app-scheduler/":
            fail(errors, "ui/config gateway socket or url is invalid")
        if entry.get("allUsers") is not False:
            fail(errors, "ui/config must restrict the entry to administrators (allUsers=false)")
    except (ValueError, AttributeError) as error:
        fail(errors, f"ui/config is not valid JSON: {error}")

    if cmd_main:
        if "bin/scheduler-server" not in cmd_main:
            fail(errors, "cmd/main does not launch bin/scheduler-server")
        if "python" in cmd_main.lower():
            fail(errors, "cmd/main must not depend on Python")
        if "app.sock" not in cmd_main or "plan.sqlite3" not in cmd_main:
            fail(errors, "cmd/main must manage app.sock and plan.sqlite3")
        if "fnos-cli" not in cmd_main:
            fail(errors, "cmd/main must prepare the fnos-cli authorization session directory")
        elif "rm -rf" in cmd_main:
            fail(errors, "cmd/main must keep the fnos-cli authorization session directory")

    audit["outer_members"] = sorted(outer_members)
    audit["inner_members"] = sorted(inner_members)
    audit["errors"] = errors
    audit["warnings"] = warnings
    audit["ok"] = not errors
    if args.audit:
        args.audit.parent.mkdir(parents=True, exist_ok=True)
        args.audit.write_text(json.dumps(audit, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({
        "ok": not errors, "file": str(args.fpk), "size_bytes": audit["size_bytes"],
        "sha256": audit["sha256"], "version": fields.get("version"), "platform": fields.get("platform"),
        "binary": audit.get("binary"), "errors": errors, "warnings": warnings,
    }, ensure_ascii=False, indent=2))
    return 0 if not errors else 1


if __name__ == "__main__":
    raise SystemExit(main())
