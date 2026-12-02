# 压力测试与低端机调优

本文说明如何对 `videoplayer` 的切片、快速切源和 RTMP 推流做可重复的压力测试，以及低端处理器/机械盘环境下的参数建议。

## 1. 测试脚本

脚本：`scripts/stress_play.py`（仅依赖 Python 标准库）。

它通过 `deno task view` 的 8864 代理访问 cyctron，覆盖：

1. **并发切片**：把测试视频裁成 N 个独立片段，同时 `prepare`；
2. **队列上限**：轮询任务，统计同时 `running` 的任务数；
3. **快速切源**：连续调用 `play`，统计响应延迟并校验 HLS 播放列表；
4. **RTMP 推流**：启动 `media_start`，推入测试片段，等待 `hls_ready`。

### 1.1 前置条件

```bash
# .dytes 中有 cyctron、插件、ffmpeg
cd .dytes && ./cyctron.exe start -port 44944

# 另开终端（web/）
deno task view
```

测试视频默认使用 `testvideo/2_video.mp4`（1080p H.264/AAC）。

### 1.2 运行

```bash
python scripts/stress_play.py

# 更重的场景
python scripts/stress_play.py --clips 6 --seconds 20 --play-rounds 100

# 只测切片与快速切源
python scripts/stress_play.py --skip-rtmp

# 模拟低配机器：转码并限制 720p
python scripts/stress_play.py --skip-rtmp --transcode --max-height 720

# 保留临时片段，便于手动检查
python scripts/stress_play.py --keep
```

输出示例：

```text
[health] max_jobs=2 ffmpeg_threads=2 web_root=...\.dytes\web
[prepare] t1 state=done progress=100.0 ...
[prepare] ok=4/4 elapsed=6.31s max_running=2
[play] rounds=30 p50=12.4ms p95=28.9ms max=41.2ms
[rtmp] rtmp://127.0.0.1:1935/live/stresstest
[rtmp] hls_ready=True playlist=200 ...
[done] stress test passed
```

关注指标：

| 指标 | 预期 |
|---|---|
| `max_running` | ≤ `health.config.max_jobs` |
| `prepare ok` | 全部 `done` |
| `play p95` | 命中缓存时通常 < 50 ms |
| `rtmp hls_ready` | 推流后数秒内为 true |

## 2. 低端机参数

`Config` 在插件首次调用时读取环境变量，**修改后必须重启 cyctron**。

| 环境变量 | 作用 | 默认 |
|---|---|---|
| `VIDEOPLAY_MAX_JOBS` | 同时运行的切片任务数 | 2 核及以下 `1`，否则 `2` |
| `VIDEOPLAY_FFMPEG_THREADS` | 转码时 ffmpeg 编码线程数 | 2 核及以下 `1`，否则 `2` |
| `VIDEOPLAY_TRANSCODE_MAX_HEIGHT` | 转码输出最大高度，`0` 不限制 | `0` |
| `VIDEOPLAY_RTMP_PORT` | RTMP 端口 | `1935` |

低端机建议：

```bash
# bash / MSYS2
cd .dytes
VIDEOPLAY_MAX_JOBS=1 VIDEOPLAY_FFMPEG_THREADS=1 ./cyctron.exe start -port 44944
```

```bat
:: cmd.exe
cd .dytes
set VIDEOPLAY_MAX_JOBS=1
set VIDEOPLAY_FFMPEG_THREADS=1
cyctron.exe start -port 44944
```

| 机器 | 建议 |
|---|---|
| 2 核 / 4GB / 机械盘 | 默认已是串行；建议页面勾选“低配模式（720p）”或设置 `VIDEOPLAY_TRANSCODE_MAX_HEIGHT=720` |
| 4 核 / 8GB | 默认并行 2；1080p 高码率仍卡顿时勾选低配模式 |
| 8 核以上 | 可保持默认 2，按磁盘 IO 适当提高 |

其他建议：

- 只有编码不是 H.264/AAC 时才勾选“转码为 H.264/AAC”；流拷贝几乎不占 CPU；
- 低配机器播放 1080p 高码率仍掉帧时，勾选“低配模式（720p）”（或 URL 加
  `?lowend=1`）：插件会转码出 720p 副本，由浏览器播放低码率分片；
- 本地切片/转码进程在 Windows 上以低于浏览器的优先级运行，播放期间不会抢占 CPU；
- 把 `.dytes/web` 放在 SSD，避免切片写盘和播放读盘互相抢 IO；
- 直播 `-hls_time 2` 对低端机较友好；如果磁盘压力大，可后续做成配置项；
- 浏览器开启硬件加速，关闭无关标签页；
- 同时只保留一个 Video.js 实例，切源前会先 `pause()` 旧源。

## 3. 用浏览器观察卡顿

压力脚本测的是后端接口与任务队列；页面视觉卡顿建议配合 DevTools：

1. 打开 `http://127.0.0.1:8864/`；
2. Performance 面板录制；连续切换源或开启推流；
3. 观察 Main 线程长任务、Video Decode、Network 分片请求；
4. 对比 `VIDEOPLAY_MAX_JOBS=1` 与默认配置下的掉帧/长任务数量。

## 4. 失败排查

| 现象 | 处理 |
|---|---|
| `prepare` 返回 `ffmpeg_not_found` | 执行 `dytes install sys videoplay_plugin` 安装 `ffmpeg_sidecar`，或确认 `VIDEOPLAY_FFMPEG` / `libary/ffmpeg(.exe)` 可用 |
| `max_running` 超过 `max_jobs` | 确认插件 DLL 已更新并重启 cyctron（句柄缓存） |
| `play p95` 很高 | 检查是否首次切片、磁盘是否被其他任务占用 |
| `rtmp hls_ready` 超时 | 确认端口 1935 未被占用；看 `.dytes/web/live/.../ffmpeg.log` |
| 页面仍卡顿 | 用 `VIDEOPLAY_MAX_JOBS=1` 重启 cyctron；检查浏览器硬件加速 |
