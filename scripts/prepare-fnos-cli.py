#!/usr/bin/env python3
"""Stage the pinned fnos-cli binary and its license notices for the FPK.

The scheduler talks to the NAS-local fnOS app center and Docker API through the
official fnos-cli, which performs the OAuth device authorization flow and keeps
the access/refresh tokens refreshed. Only the pinned x86_64 Linux build is
staged, and both the compressed archive and the extracted binary are verified
against fixed SHA-256 digests before anything is written into the package.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import time
from pathlib import Path
from urllib.request import Request, urlopen

VERSION = "0.7.0"
REPOSITORY = "fnnas-labs/fnos-cli-skill"
NOTICES_REF = "6fc25dea4213bc5ef6424511b2fc2621411e5bc3"
ARCHIVE_NAME = f"fnos-cli-{VERSION}-linux-x64.gz"
ARCHIVE_SIZE = 3137899
ARCHIVE_SHA256 = "cc5cc62e49a4218ae4a13a07c988fdfa19aedafc3203af310cbaace8982b1902"
BINARY_SIZE = 7664856
BINARY_SHA256 = "6d4d110cf3aedc0e5d5c6df305de1c0e9b4342547a8f2294fce4e63e135aea38"
SOURCES = (
    f"https://github.com/{REPOSITORY}/releases/download/v{VERSION}/{ARCHIVE_NAME}",
    f"https://registry.npmmirror.com/-/binary/fnos-cli/v{VERSION}/{ARCHIVE_NAME}",
)
NOTICES = (
    ("LICENSE", "5e19aabf43e19a283afe448ebce49453d81693e65b23b87d860f58e109728dfa"),
    ("THIRD_PARTY_NOTICES.txt", "be2a9a242d3391a8e7b1410886e56816e45dcb73bd9a9fbe738e64b726f26bf0"),
)


def download(url: str, max_size: int) -> bytes:
    last_error: Exception | None = None
    for attempt in range(3):
        try:
            request = Request(url, headers={"User-Agent": "fn-app-scheduler-build"})
            with urlopen(request, timeout=30) as response:
                data = response.read(max_size + 1)
            if not 0 < len(data) <= max_size:
                raise ValueError(f"unexpected download size from {url}")
            return data
        except (OSError, ValueError) as error:
            last_error = error
            if attempt < 2:
                time.sleep(1)
    assert last_error is not None
    raise last_error


def download_first(urls: tuple[str, ...], max_size: int) -> bytes:
    errors: list[str] = []
    for url in urls:
        try:
            return download(url, max_size)
        except (OSError, ValueError) as error:
            errors.append(f"{url}: {error}")
    raise ValueError("all download sources failed: " + "; ".join(errors))


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def main() -> int:
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("--app-directory", type=Path,
                         default=Path(__file__).resolve().parents[1] / "fn-app-scheduler" / "app")
    options.add_argument("--cache", type=Path, help="Directory with previously downloaded fnos-cli files")
    args = options.parse_args()
    destination = args.app_directory / "vendor" / "fnos-cli"
    destination.mkdir(parents=True, exist_ok=True)

    cached = args.cache / ARCHIVE_NAME if args.cache else None
    archive = cached.read_bytes() if cached and cached.is_file() else download_first(SOURCES, 4_000_000)
    if len(archive) != ARCHIVE_SIZE or sha256(archive) != ARCHIVE_SHA256:
        raise ValueError("unexpected fnos-cli archive checksum")
    binary = gzip.decompress(archive)
    if len(binary) != BINARY_SIZE or sha256(binary) != BINARY_SHA256:
        raise ValueError("unexpected fnos-cli binary checksum")
    target = destination / "linux-x64"
    target.write_bytes(binary)
    target.chmod(0o755)

    for name, expected in NOTICES:
        cached_notice = args.cache / f"fnos-cli-{name}" if args.cache else None
        if cached_notice and cached_notice.is_file():
            data = cached_notice.read_bytes()
        else:
            data = download_first(
                (f"https://raw.githubusercontent.com/{REPOSITORY}/{NOTICES_REF}/{name}",), 2_000_000)
        if sha256(data) != expected:
            raise ValueError(f"unexpected fnos-cli notice checksum: {name}")
        (destination / name).write_bytes(data)

    print(f"fnos-cli {VERSION} staged at {target}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
