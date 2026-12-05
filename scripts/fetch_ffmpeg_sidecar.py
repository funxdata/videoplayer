#!/usr/bin/env python3
"""下载并校验 ffmpeg_sidecar 所需的 ffmpeg / ffprobe 产物。

产物来源与 SHA-256 固定在 ffmpeg_sidecar/versions.json。
每个平台只下载自己的文件；macOS 会下载 arm64 与 x86_64 两份并用 lipo 合并。

用法：
    python scripts/fetch_ffmpeg_sidecar.py --platform windows
    python scripts/fetch_ffmpeg_sidecar.py --platform linux
    python scripts/fetch_ffmpeg_sidecar.py --platform arm
    python scripts/fetch_ffmpeg_sidecar.py --platform macos
    python scripts/fetch_ffmpeg_sidecar.py --platform all --dry-run
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

# Windows 控制台默认 cp1252，中文日志会抛 UnicodeEncodeError。
for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8", errors="replace")
    except (AttributeError, ValueError):
        pass

ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "ffmpeg_sidecar" / "versions.json"
DEFAULT_DEST = ROOT / "ffmpeg_sidecar" / "bin"
PLATFORMS = ("windows", "linux", "arm", "macos")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def url_for(base_url: str, asset: str) -> str:
    return f"{base_url.rstrip('/')}/{asset}"


class ChecksumError(RuntimeError):
    """远端产物摘要与固定值不一致，重试没有意义。"""


def download(url: str, dest: Path, expected_sha256: str, retries: int = 6) -> None:
    last_error: Exception | None = None
    for attempt in range(1, retries + 1):
        try:
            request = urllib.request.Request(
                url, headers={"User-Agent": "videoplayer-ffmpeg-sidecar"}
            )
            with urllib.request.urlopen(request, timeout=120) as response:
                with dest.open("wb") as file:
                    shutil.copyfileobj(response, file)
            actual = sha256_file(dest)
            if actual.lower() != expected_sha256.lower():
                raise ChecksumError(
                    f"SHA-256 不匹配: {dest.name} 期望 {expected_sha256} 实际 {actual}"
                )
            return
        except ChecksumError:
            dest.unlink(missing_ok=True)
            raise
        except Exception as error:  # noqa: BLE001 - 网络错误统一重试
            last_error = error
            dest.unlink(missing_ok=True)
            if attempt == retries:
                break
            wait = 2**attempt
            print(f"  下载失败（{error}），{wait}s 后重试 {attempt}/{retries - 1}")
            time.sleep(wait)
    raise SystemExit(f"下载失败: {url} ({last_error})")


def gunzip(source: Path, dest: Path) -> None:
    with gzip.open(source, "rb") as reader, dest.open("wb") as writer:
        shutil.copyfileobj(reader, writer)


def make_executable(path: Path) -> None:
    if os.name == "nt":
        return
    path.chmod(path.stat().st_mode | 0o755)


def verify_binary(path: Path, expected: str) -> None:
    result = subprocess.run(
        [str(path), "-version"],
        capture_output=True,
        text=True,
        timeout=60,
    )
    output = f"{result.stdout}\n{result.stderr}".lower()
    if result.returncode != 0 or expected not in output:
        raise SystemExit(
            f"可执行文件自检失败: {path} (退出码 {result.returncode})\n{output[:800]}"
        )


def fetch_platform(
    name: str,
    spec: dict,
    base_url: str,
    dest: Path,
    dry_run: bool,
    verify: bool = True,
) -> list[Path]:
    outputs: list[Path] = []
    print(f"平台 {name} -> {dest}")
    if dry_run:
        for item in spec.get("files", []):
            print(f"  [dry-run] {url_for(base_url, item['asset'])} -> {item['output']}")
        for item in spec.get("universal", []):
            for arch in ("arm64", "x86_64"):
                entry = item[arch]
                print(
                    f"  [dry-run] {url_for(base_url, entry['asset'])} -> "
                    f"{item['output']} ({arch})"
                )
            print(f"  [dry-run] lipo -create {item['output']}-arm64 {item['output']}-x86_64")
        print(f"  [dry-run] {url_for(base_url, spec['license']['asset'])} -> LICENSE-ffmpeg.txt")
        return outputs

    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ffmpeg-sidecar-") as tmp:
        tmp_dir = Path(tmp)

        for item in spec.get("files", []):
            archive = tmp_dir / item["asset"]
            download(url_for(base_url, item["asset"]), archive, item["sha256"])
            output = dest / item["output"]
            gunzip(archive, output)
            make_executable(output)
            outputs.append(output)

        universal = spec.get("universal", [])
        if universal:
            lipo = shutil.which("lipo")
            if not lipo:
                raise SystemExit("当前平台没有 lipo，无法生成 macOS universal2 产物")
            for item in universal:
                parts = []
                for arch in ("arm64", "x86_64"):
                    entry = item[arch]
                    archive = tmp_dir / entry["asset"]
                    download(url_for(base_url, entry["asset"]), archive, entry["sha256"])
                    part = tmp_dir / f"{item['output']}-{arch}"
                    gunzip(archive, part)
                    make_executable(part)
                    parts.append(part)
                output = dest / item["output"]
                subprocess.run(
                    [lipo, "-create", *map(str, parts), "-output", str(output)],
                    check=True,
                )
                make_executable(output)
                outputs.append(output)

        license_asset = spec["license"]
        download(
            url_for(base_url, license_asset["asset"]),
            dest / "LICENSE-ffmpeg.txt",
            license_asset["sha256"],
        )

    for output in outputs:
        if verify:
            expected = "ffprobe" if output.name.startswith("ffprobe") else "ffmpeg"
            verify_binary(output, expected)
        print(f"  就绪: {output.name} ({output.stat().st_size / 1024 / 1024:.1f} MiB)")
    print("  就绪: LICENSE-ffmpeg.txt")
    return outputs


def current_platform() -> str:
    if sys.platform.startswith("win"):
        return "windows"
    if sys.platform == "darwin":
        return "macos"
    if sys.platform.startswith("linux"):
        # dytes 的平台键没有架构维度：Linux ARM64 单独使用 `arm`（对应 .alib）。
        machine = platform.machine().lower()
        if machine in ("aarch64", "arm64", "armv7l", "armv8l"):
            return "arm"
        return "linux"
    raise SystemExit(f"不支持的平台: {sys.platform}")


def main() -> int:
    parser = argparse.ArgumentParser(description="下载 ffmpeg_sidecar 二进制")
    parser.add_argument(
        "--platform",
        choices=(*PLATFORMS, "all"),
        default=None,
        help="目标平台，默认当前平台",
    )
    parser.add_argument("--dest", default=str(DEFAULT_DEST), help="输出目录")
    parser.add_argument("--dry-run", action="store_true", help="只打印下载计划")
    parser.add_argument(
        "--skip-run-check",
        action="store_true",
        help="下载后不执行 <binary> -version（交叉平台或测试环境使用）",
    )
    args = parser.parse_args()

    manifest = json.loads(MANIFEST.read_text(encoding="utf-8"))
    base_url = manifest["base_url"]
    targets = list(PLATFORMS) if args.platform == "all" else [args.platform or current_platform()]

    print(
        f"ffmpeg {manifest['ffmpeg_version']} · release {manifest['release']} · "
        f"目标: {', '.join(targets)}"
    )
    dest = Path(args.dest)
    for name in targets:
        spec = manifest["platforms"][name]
        if name == "macos" and spec.get("universal") and os.name != "nt" and not shutil.which("lipo"):
            raise SystemExit("生成 macOS universal2 需要 lipo（请在 macOS runner 上执行）")
        fetch_platform(name, spec, base_url, dest, args.dry_run, not args.skip_run_check)

    if not args.dry_run:
        print(f"完成：{dest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
