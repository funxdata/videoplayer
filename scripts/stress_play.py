#!/usr/bin/env python3
"""videoplayer 压力测试：并发切片、快速切源、RTMP 推流。

只依赖 Python 标准库；默认通过 `deno task view` 的 8864 代理访问 cyctron。
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
DEFAULT_BASE = "http://127.0.0.1:8864"
DEFAULT_INPUT = REPO / "testvideo" / "2_video.mp4"
DEFAULT_FFMPEG = REPO / ".dytes" / "libary" / ("ffmpeg.exe" if os.name == "nt" else "ffmpeg")


def call(base: str, symbol: str, payload: dict, timeout: float = 30.0) -> dict:
    body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(
        f"{base}/videoplay_plugin",
        data=body,
        headers={"Content-Type": "application/json", "FFI-Symbol": symbol},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            data = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as err:
        detail = err.read().decode("utf-8", "replace")[:300]
        raise RuntimeError(f"{symbol} HTTP {err.code}: {detail}") from err
    if not data.get("ok"):
        raise RuntimeError(f"{symbol} 失败: {data.get('error')} {data.get('message')}")
    return data["data"]


def get(base: str, path: str, timeout: float = 30.0) -> tuple[int, str]:
    with urllib.request.urlopen(base + path, timeout=timeout) as resp:
        return resp.status, resp.read().decode("utf-8", "replace")


def make_clips(ffmpeg: Path, source: Path, count: int, seconds: int, out_dir: Path) -> list[Path]:
    clips: list[Path] = []
    for i in range(count):
        out = out_dir / f"stress_{i:02d}.mp4"
        cmd = [
            str(ffmpeg),
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-i",
            str(source),
            "-t",
            str(seconds),
            "-c",
            "copy",
            str(out),
        ]
        print(f"[clips] {out.name} ← {seconds}s of {source.name}")
        subprocess.run(cmd, check=True)
        clips.append(out)
    return clips


def prepare_concurrently(
    base: str,
    clips: list[Path],
    timeout: float,
    transcode: bool = False,
    max_height: int = 0,
) -> tuple[list[dict], float, int, int]:
    started = time.perf_counter()
    task_ids: list[str | None] = []

    def prepare(path: Path) -> str | None:
        payload: dict = {"path": str(path).replace("\\", "/")}
        if transcode:
            payload["transcode"] = True
            if max_height:
                payload["max_height"] = max_height
        data = call(base, "prepare", payload)
        # 命中缓存时 task 为 null，直接视为完成。
        return data.get("task")

    with concurrent.futures.ThreadPoolExecutor(max_workers=len(clips)) as pool:
        futures = [pool.submit(prepare, clip) for clip in clips]
        for fut in futures:
            task_ids.append(fut.result())

    pending = [task_id for task_id in task_ids if task_id is not None]
    cached = len(task_ids) - len(pending)

    deadline = time.time() + timeout
    max_running = 0
    finals: dict[str, dict] = {}
    while time.time() < deadline:
        running = 0
        for task_id in pending:
            if task_id in finals:
                continue
            task = call(base, "task", {"id": task_id})
            state = task.get("state")
            if state == "running":
                running += 1
            if state in ("done", "failed", "stopped"):
                finals[task_id] = task
        max_running = max(max_running, running)
        if len(finals) == len(pending):
            break
        time.sleep(0.25)

    elapsed = time.perf_counter() - started
    results = [
        finals.get(task_id, {"id": task_id, "state": "timeout"}) for task_id in pending
    ]
    for item in results:
        print(
            f"[prepare] {item.get('id')} state={item.get('state')} "
            f"progress={item.get('progress')} message={item.get('message')}"
        )
    return results, elapsed, max_running, cached


def rapid_play(
    base: str,
    clips: list[Path],
    rounds: int,
    transcode: bool = False,
    max_height: int = 0,
) -> list[float]:
    latencies: list[float] = []
    urls: list[str] = []
    for i in range(rounds):
        clip = clips[i % len(clips)]
        payload: dict = {"src": str(clip).replace("\\", "/")}
        if transcode:
            payload["transcode"] = True
            if max_height:
                payload["max_height"] = max_height
        started = time.perf_counter()
        data = call(base, "play", payload)
        latencies.append((time.perf_counter() - started) * 1000.0)
        if data.get("state") != "ready":
            raise RuntimeError(f"play 未命中缓存: {data}")
        urls.append(data["url"])
    for url in sorted(set(urls)):
        status, text = get(base, url)
        if status != 200 or "#EXTM3U" not in text or "#EXTINF" not in text:
            raise RuntimeError(f"播放列表不可用: {url} status={status}")
        segment = next(
            (
                line.strip()
                for line in text.splitlines()
                if line.strip() and not line.startswith("#")
            ),
            None,
        )
        if segment:
            segment_url = url.rsplit("/", 1)[0] + "/" + segment
            segment_status, _ = get(base, segment_url)
            if segment_status != 200:
                raise RuntimeError(f"分片不可用: {segment_url} status={segment_status}")
    return latencies


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    index = min(len(ordered) - 1, int(round((p / 100.0) * (len(ordered) - 1))))
    return ordered[index]


def rtmp_test(base: str, ffmpeg: Path, clip: Path, seconds: int, timeout: float) -> None:
    stream = "stresstest"
    try:
        call(base, "media_stop", {"stream": stream})
    except Exception:
        pass
    media = call(base, "media_start", {"stream": stream, "mode": "push"})
    rtmp_url = media["rtmp_url"]
    print(f"[rtmp] {rtmp_url}")
    time.sleep(1.0)

    push = subprocess.Popen(
        [
            str(ffmpeg),
            "-hide_banner",
            "-loglevel",
            "warning",
            "-re",
            "-i",
            str(clip),
            "-t",
            str(seconds),
            "-c",
            "copy",
            "-f",
            "flv",
            rtmp_url,
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )

    deadline = time.time() + timeout
    ready = False
    while time.time() < deadline:
        status = call(base, "media_status", {"stream": stream})
        if status.get("hls_ready"):
            ready = True
            break
        if status.get("state") == "failed":
            raise RuntimeError(f"推流失败: {status.get('message')}")
        time.sleep(0.5)

    if ready:
        status_code, text = get(base, media["hls_url"])
        print(f"[rtmp] hls_ready=True playlist={status_code} {text.splitlines()[:2]}")
    else:
        print("[rtmp] WARNING: hls_ready 超时")

    if push.poll() is None:
        push.terminate()
        try:
            push.wait(timeout=5)
        except subprocess.TimeoutExpired:
            push.kill()
    if push.stderr:
        tail = push.stderr.read().decode("utf-8", "replace").strip()
        if tail:
            print("[rtmp] ffmpeg:", tail[-500:])
        push.stderr.close()
    call(base, "media_stop", {"stream": stream})
    print("[rtmp] stopped")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default=DEFAULT_BASE, help="view/cyctron 基址")
    parser.add_argument("--input", type=Path, default=DEFAULT_INPUT, help="源视频")
    parser.add_argument("--ffmpeg", type=Path, default=DEFAULT_FFMPEG, help="ffmpeg 可执行文件")
    parser.add_argument("--clips", type=int, default=4, help="并发切片文件数")
    parser.add_argument("--seconds", type=int, default=12, help="每个测试片段时长")
    parser.add_argument("--play-rounds", type=int, default=30, help="快速切源请求次数")
    parser.add_argument("--timeout", type=float, default=180.0, help="切片/推流等待秒数")
    parser.add_argument("--transcode", action="store_true", help="切片时转码（模拟低配机器）")
    parser.add_argument(
        "--max-height",
        type=int,
        default=0,
        help="转码输出最大高度（如 720），0 表示不限制",
    )
    parser.add_argument("--skip-rtmp", action="store_true", help="跳过 RTMP 推流测试")
    parser.add_argument("--keep", action="store_true", help="保留临时测试片段")
    args = parser.parse_args()

    if not args.input.is_file():
        print(f"源视频不存在: {args.input}", file=sys.stderr)
        return 2
    if args.ffmpeg.is_file():
        ffmpeg = args.ffmpeg
    else:
        resolved = shutil.which("ffmpeg")
        if not resolved:
            print(
                "未找到 ffmpeg：请先 dytes install sys videoplay_plugin，"
                "或用 --ffmpeg 指定路径",
                file=sys.stderr,
            )
            return 2
        ffmpeg = Path(resolved)

    health = call(args.base, "health", {})
    config = health.get("config", {})
    print(
        "[health] max_jobs=%s ffmpeg_threads=%s cpu_cores=%s web_root=%s"
        % (
            config.get("max_jobs"),
            config.get("ffmpeg_threads"),
            config.get("cpu_cores"),
            config.get("web_root"),
        )
    )

    tmp = Path(tempfile.mkdtemp(prefix="videoplayer-stress-"))
    try:
        clips = make_clips(ffmpeg, args.input, max(1, args.clips), max(1, args.seconds), tmp)
        results, elapsed, max_running, cached = prepare_concurrently(
            args.base, clips, args.timeout, args.transcode, args.max_height
        )
        failed = [item for item in results if item.get("state") != "done"]
        print(
            f"[prepare] ok={len(results) - len(failed)}/{len(results)} "
            f"cached={cached} elapsed={elapsed:.2f}s max_running={max_running}"
        )
        if failed:
            print(f"[prepare] 失败: {failed}", file=sys.stderr)
            return 1

        latencies = rapid_play(
            args.base,
            clips,
            max(1, args.play_rounds),
            args.transcode,
            args.max_height,
        )
        print(
            "[play] rounds=%d p50=%.1fms p95=%.1fms max=%.1fms"
            % (
                len(latencies),
                statistics.median(latencies),
                percentile(latencies, 95),
                max(latencies),
            )
        )

        if not args.skip_rtmp:
            rtmp_test(args.base, ffmpeg, clips[0], min(args.seconds, 15), args.timeout)

        expected = config.get("max_jobs")
        if isinstance(expected, int) and expected > 0 and max_running > expected:
            print(
                f"[check] max_running={max_running} 超过 max_jobs={expected}",
                file=sys.stderr,
            )
            return 1
        print("[done] stress test passed")
        return 0
    finally:
        if args.keep:
            print(f"[keep] {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
