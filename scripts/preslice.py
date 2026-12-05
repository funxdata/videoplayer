#!/usr/bin/env python3
"""把视频预先切片成 HLS（可选同时输出 MP4），供 cyctron 静态托管。

适用于 kiosk / 低配设备：离线完成转码，运行时不再触发插件切片任务。

用法：
    # 单个文件，720p HLS，输出到运行目录的 web/pre
    python scripts/preslice.py --src /data/a.mp4 --out .dytes/env/web/pre

    # 整个目录，720p HLS + 720p MP4（MP4 供 WebKit 原生播放）
    python scripts/preslice.py --src /data/videos --out .dytes/env/web/pre --mp4

    # 只流拷贝，不转码
    python scripts/preslice.py --src a.mp4 --out web/pre --height 0

产物布局：
    <out>/<slug>/index.m3u8
    <out>/<slug>/seg-00000.ts ...
    <out>/<slug>.mp4          （--mp4）
    <out>/manifest.json

前端可直接播放 `<out 对应的 URL>/<slug>/index.m3u8`；
也可以把该站内路径传给 `play`（插件会按直通 URL 返回）。
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
from fractions import Fraction
from pathlib import Path

VIDEO_EXTS = {".mp4", ".mov", ".mkv", ".avi", ".webm", ".ts", ".m4v", ".flv"}


def log(message: str) -> None:
    print(message, flush=True)


def find_tool(name: str, env_name: str, explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit)
        if path.is_file():
            return path
        raise SystemExit(f"{name} 不存在: {path}")

    if os.environ.get(env_name):
        path = Path(os.environ[env_name])
        if path.is_file():
            return path
        raise SystemExit(f"环境变量 {env_name} 指向的文件不存在: {path}")

    candidates = [
        Path("ffmpeg_sidecar") / "bin" / name,
        Path(".dytes") / "env" / "libary" / name,
        Path(".dytes") / "libary" / name,
        Path("libary") / name,
    ]
    for path in candidates:
        if path.is_file():
            return path.resolve()

    found = shutil.which(name)
    if found:
        return Path(found)
    raise SystemExit(f"找不到 {name}；请用 --{name} 或 {env_name} 指定")


def probe_video(ffprobe: Path, src: Path) -> dict:
    result = subprocess.run(
        [
            str(ffprobe),
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
            str(src),
        ],
        capture_output=True,
        text=True,
        timeout=60,
    )
    if result.returncode != 0:
        raise SystemExit(f"ffprobe 失败: {src}\n{result.stderr.strip()}")
    data = json.loads(result.stdout or "{}")
    stream = (data.get("streams") or [{}])[0]
    fmt = data.get("format") or {}
    try:
        fps = float(Fraction(str(stream.get("r_frame_rate") or "0/1")))
    except (ValueError, ZeroDivisionError):
        fps = 0.0
    return {
        "width": int(stream.get("width") or 0),
        "height": int(stream.get("height") or 0),
        "fps": fps,
        "duration": float(fmt.get("duration") or 0),
    }


def slug_for(src: Path) -> str:
    safe = "".join(c if c.isalnum() or c in "._-" else "_" for c in src.stem)
    safe = safe.strip("._-") or "video"
    digest = hashlib.sha256(str(src.resolve()).encode("utf-8")).hexdigest()[:8]
    return f"{safe}-{digest}"


def run_ffmpeg(cmd: list[str]) -> None:
    log("  " + " ".join(cmd))
    result = subprocess.run(cmd, timeout=60 * 60 * 6)
    if result.returncode != 0:
        raise SystemExit(f"ffmpeg 失败，退出码 {result.returncode}")


def build_ffmpeg_base(ffmpeg: Path, src: Path) -> list[str]:
    return [
        str(ffmpeg),
        "-y",
        "-hide_banner",
        "-loglevel",
        "warning",
        "-i",
        str(src),
        "-map",
        "0:v:0?",
        "-map",
        "0:a:0?",
        "-sn",
        "-dn",
    ]


def transcode_args(
    info: dict,
    height: int,
    crf: int,
    maxrate: str | None,
    encoder: str,
    keyframe_seconds: float | None = None,
) -> list[str]:
    args: list[str] = []
    if height > 0 and info["height"] > height:
        args += ["-vf", f"scale=-2:{height}"]
    args += [
        "-c:v",
        encoder,
        "-preset",
        "veryfast",
        "-crf",
        str(crf),
        "-pix_fmt",
        "yuv420p",
    ]
    if maxrate:
        args += ["-maxrate", maxrate, "-bufsize", maxrate]
    if keyframe_seconds and info.get("fps", 0) > 0:
        # 对齐关键帧，让 HLS 分片接近 hls_time，避免 3～10 秒的抖动。
        args += [
            "-force_key_frames",
            f"expr:gte(t,n_forced*{keyframe_seconds:g})",
            "-sc_threshold",
            "0",
        ]
    args += ["-c:a", "aac", "-b:a", "128k", "-ac", "2"]
    return args


def slice_hls(
    ffmpeg: Path,
    src: Path,
    out_dir: Path,
    info: dict,
    args: argparse.Namespace,
) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    cmd = build_ffmpeg_base(ffmpeg, src)
    if args.height > 0:
        cmd += transcode_args(
            info,
            args.height,
            args.crf,
            args.maxrate,
            args.encoder,
            keyframe_seconds=args.hls_time,
        )
    else:
        cmd += ["-c", "copy"]
    cmd += [
        "-f",
        "hls",
        "-hls_time",
        str(args.hls_time),
        "-hls_playlist_type",
        "vod",
        "-hls_flags",
        "independent_segments",
        "-hls_segment_filename",
        str(out_dir / "seg-%05d.ts"),
        str(out_dir / "index.m3u8"),
    ]
    run_ffmpeg(cmd)


def make_mp4(
    ffmpeg: Path,
    src: Path,
    out_file: Path,
    info: dict,
    args: argparse.Namespace,
) -> None:
    cmd = build_ffmpeg_base(ffmpeg, src)
    if args.height > 0:
        cmd += transcode_args(info, args.height, args.crf, args.maxrate, args.encoder)
    else:
        cmd += ["-c", "copy"]
    cmd += ["-movflags", "+faststart", str(out_file)]
    run_ffmpeg(cmd)


def iter_sources(src: Path) -> list[Path]:
    if src.is_file():
        return [src]
    if src.is_dir():
        return sorted(
            p for p in src.iterdir() if p.is_file() and p.suffix.lower() in VIDEO_EXTS
        )
    raise SystemExit(f"输入不存在: {src}")


def main() -> int:
    parser = argparse.ArgumentParser(description="预切片视频为 HLS（可选 MP4）")
    parser.add_argument("--src", required=True, help="输入文件或目录")
    parser.add_argument("--out", required=True, help="输出目录（cyctron web root 下）")
    parser.add_argument("--height", type=int, default=720, help="转码高度，0 表示流拷贝")
    parser.add_argument("--crf", type=int, default=23, help="libx264 CRF")
    parser.add_argument("--maxrate", default=None, help="码率上限，如 3M")
    parser.add_argument("--hls-time", type=float, default=4.0, help="HLS 分片秒数")
    parser.add_argument("--encoder", default="libx264", help="视频编码器")
    parser.add_argument("--mp4", action="store_true", help="同时输出 MP4（WebKit 原生播放）")
    parser.add_argument("--ffmpeg", default=None)
    parser.add_argument("--ffprobe", default=None)
    parser.add_argument("--force", action="store_true", help="覆盖已有产物")
    args = parser.parse_args()

    ffmpeg = find_tool("ffmpeg", "VIDEOPLAY_FFMPEG", args.ffmpeg)
    ffprobe = find_tool("ffprobe", "VIDEOPLAY_FFPROBE", args.ffprobe)
    out_root = Path(args.out).resolve()
    out_root.mkdir(parents=True, exist_ok=True)

    manifest_path = out_root / "manifest.json"
    manifest: dict = {"items": []}
    if manifest_path.is_file():
        try:
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            manifest = {"items": []}
    items = [i for i in manifest.get("items", []) if isinstance(i, dict)]

    sources = iter_sources(Path(args.src))
    if not sources:
        raise SystemExit("没有找到视频文件")

    for src in sources:
        src = src.resolve()
        info = probe_video(ffprobe, src)
        slug = slug_for(src)
        playlist = out_root / slug / "index.m3u8"
        if playlist.is_file() and not args.force:
            log(f"跳过（已存在）: {src} -> {playlist}")
        else:
            log(f"预切片: {src}")
            log(f"  源: {info['width']}x{info['height']}, {info['duration']:.1f}s")
            slice_hls(ffmpeg, src, out_root / slug, info, args)

        mp4_file = out_root / f"{slug}.mp4"
        if args.mp4 and (args.force or not mp4_file.is_file()):
            log(f"  生成 MP4: {mp4_file.name}")
            make_mp4(ffmpeg, src, mp4_file, info, args)

        entry = {
            "name": src.stem,
            "slug": slug,
            "source": str(src),
            "width": info["width"],
            "height": info["height"],
            "duration": info["duration"],
            "hls": f"{slug}/index.m3u8",
            "mp4": f"{slug}.mp4" if mp4_file.is_file() else None,
        }
        items = [i for i in items if i.get("slug") != slug]
        items.append(entry)
        log(f"  完成: /{slug}/index.m3u8")

    manifest = {"items": sorted(items, key=lambda i: i.get("slug", ""))}
    manifest_path.write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    log(f"清单: {manifest_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
