# videoplay_plugin 接口契约

插件使用普通 2 参数 FFI（cyctron 1.0.21+ 官方 ABI）：
`post_play(json_in, json_out)`，`json_out` 是宿主提供的缓冲区（cyctron 1.0.22+ 为 1 MiB）。
实现入口在 `plugin/src/player/ffi.rs`，组件在 `plugin/src/utils/`；
构建产物：`videoplay_plugin.dll` / `libvideoplay_plugin.so` / `libvideoplay_plugin.dylib`。

> 媒体不经过插件 ABI 传输。插件只返回 JSON，把 HLS 播放列表和分片写入 cyctron 的静态根目录（`web/`），由 cyctron 以普通静态文件托管。

## 1. 端点与符号

```http
POST /videoplay_plugin
Content-Type: application/json
FFI-Symbol: <接口名>
```

cyctron 将 `FFI-Symbol: play` 映射为普通导出符号 `post_play`
（`<method>_<symbol>`，不带 `_v2`）。缺省 `FFI-Symbol` 为 `test`（本插件不提供 `test`）。

> cyctron 1.0.21 起 HTTP/WS/SSE 统一调用无 `_v2` 的普通两参数符号，与本插件一致。
> 1.0.19 / 1.0.20 曾硬编码 `_v2` 五参数 ABI，不兼容本插件；请使用 **cyctron ≥ 1.0.22**
> （输出缓冲 1 MiB；1.0.21 为 64 KiB）。

| 接口 | 导出符号（POST / GET） | 说明 |
|---|---|---|
| `health` | `post_health` / `get_health` | 自检、能力与环境 |
| `play` | `post_play` / `get_play` | 生成播放描述；本地文件自动开始切片 |
| `prepare` | `post_prepare` / `get_prepare` | 显式创建本地切片任务 |
| `task` | `post_task` / `get_task` | 查询切片任务 |
| `stop` | `post_stop` / `get_stop` | 停止切片任务 |
| `media_start` | `post_media_start` / `get_media_start` | 启动 RTMP 推流接收 / 拉流 |
| `media_status` | `post_media_status` / `get_media_status` | 查询媒体会话 |
| `media_stop` | `post_media_stop` / `get_media_stop` | 停止媒体会话 |
| `media_list` | `post_media_list` / `get_media_list` | 列出媒体会话 |
| `info` | `post_info` / `get_info` | 能力与协议说明 |

## 2. C ABI

```c
int post_<interface>(
    const char *json_in,   // NUL 结尾的 UTF-8 JSON，可为 NULL
    char *json_out         // 宿主缓冲区（cyctron 1.0.22+ 为 1 MiB），写入 NUL 结尾 JSON
);
```

- 成功返回 `0`，失败返回负数（由宿主映射为 404）；
- 输出超过 1 MiB 时返回 `-2`，并尽量写入固定错误 JSON。

| 返回值 | 含义 |
|---|---|
| `0` | 成功，已写入 NUL 结尾 JSON |
| `-1` | `json_out` 为空，未写入 |
| `-2` | 输出超过缓冲区，未写入（cyctron 统一返回 404） |
| 其他非 0 | 失败，cyctron 返回 HTTP 404 `Plugin Not Found` |

实现约定：

- 入参为空/非法 JSON 时按“无参数”处理，不 panic；
- 输出以 `\0` 结尾；
- 所有业务错误都放在 JSON 里，返回 `0`；
- 插件内部用 `catch_unwind` 兜底，避免 panic 穿越 FFI 边界。

## 3. 统一信封

成功：

```json
{
  "ok": true,
  "method": "POST",
  "interface": "play",
  "data": { }
}
```

失败：

```json
{
  "ok": false,
  "method": "POST",
  "interface": "play",
  "error": "missing_src",
  "message": "src 不能为空"
}
```

`play` 在本地文件尚未切片完成时仍返回 `ok: true`，通过 `data.state = "preparing"` 表达“已开始准备”，前端轮询 `task` 后再次调用 `play`。

## 4. `health`

请求（可空 body）：

```http
POST /videoplay_plugin
FFI-Symbol: health

{}
```

响应：

```json
{
  "ok": true,
  "method": "POST",
  "interface": "health",
  "data": {
    "name": "videoplay_plugin",
    "version": "0.1.7",
    "abi": "v1",
    "arch": "x86_64",
    "interfaces": [
      "health", "play", "prepare", "task", "stop", "info",
      "media_start", "media_status", "media_stop", "media_list"
    ],
    "capabilities": {
      "hls": true,
      "mp4": true,
      "remote_url": true,
      "local_file_slicing": true,
      "rtmp_ingest": true,
      "rtsp_pull": true,
      "http_flv": false,
      "webrtc": false,
      "ffmpeg": true
    },
    "missing": [],
    "warnings": [],
    "config": {
      "web_root": "D:/app/web",
      "ffmpeg": "D:/app/libary/ffmpeg.exe",
      "ffprobe": "D:/app/libary/ffprobe.exe",
      "rtmp_bind": "127.0.0.1",
      "rtmp_port": 1935,
      "max_jobs": 2,
      "ffmpeg_threads": 2,
      "cpu_cores": 8,
      "transcode_max_height": null
    }
  }
}
```

`capabilities` 中的 `local_file_slicing` / `rtmp_ingest` / `rtsp_pull` 取决于是否找到 ffmpeg。
`missing` 列出缺失的工具（如 `["ffmpeg","ffprobe"]`），`hint` 给出安装方式；
`arch` 为本机架构（Linux ARM64 为 `aarch64`）；`ffmpeg_sidecar` 已提供 x86_64
与 Linux arm64，`warnings` 只在确实命中不匹配架构时给出提示。

```json
{
  "missing": ["ffmpeg"],
  "hint": "缺少 ffmpeg/ffprobe：执行 dytes install sys videoplay_plugin 会自动安装 ffmpeg_sidecar，或设置 VIDEOPLAY_FFMPEG / VIDEOPLAY_FFPROBE"
}
```

## 5. `play`

请求：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `src` | string | 是 | 远程 URL、站内相对路径或本地绝对路径 |
| `mime` | string | 否 | 显式指定 MIME，覆盖推断结果 |
| `poster` | string | 否 | 封面图 URL，原样透传 |
| `transcode` | bool | 否 | 本地文件切片时强制转 H.264/AAC（默认流拷贝） |
| `max_height` | number | 否 | 转码时输出最大高度（144–4320，`0` 表示不限制）；仅 `transcode:true` 生效 |

远程 / 站内资源响应 `data`：

```json
{
  "src": "https://example.com/a.m3u8",
  "url": "https://example.com/a.m3u8",
  "mime": "application/x-mpegURL",
  "kind": "hls",
  "player": "videojs",
  "state": "ready",
  "sliced": false,
  "requires_local_path": true
}
```

`sliced` 表示返回的 `url` 是否为插件生成的 HLS 切片；`requires_local_path`
为 `true` 时说明当前是直通地址，前端若想按分片播放应改传服务器本地绝对路径。

本地文件已切片完成：

```json
{
  "src": "D:/video/a.mp4",
  "url": "/media/<cache_key>/index.m3u8",
  "mime": "application/x-mpegURL",
  "kind": "hls",
  "player": "videojs",
  "state": "ready",
  "sliced": true,
  "requires_local_path": false,
  "cache_key": "<cache_key>",
  "message": "命中切片缓存"
}
```

本地文件正在切片：

```json
{
  "src": "D:/video/a.mp4",
  "url": null,
  "mime": "application/x-mpegURL",
  "kind": "hls",
  "player": "videojs",
  "state": "preparing",
  "sliced": false,
  "requires_local_path": false,
  "task": "t1",
  "progress": 42.5,
  "cache_key": "<cache_key>",
  "message": "正在切片…"
}
```

### 5.1 源分类规则

| 输入 | 判定 | 处理 |
|---|---|---|
| `https://`、`http://`、`rtmp://`、`rtsp://` | 远程 | 原样返回；浏览器不能直接播放的协议由前端决定是否改用 `media_start` |
| `assets/a.mp4`、`/assets/a.mp4` | 站内相对路径 | 规范为以 `/` 开头的 URL；拒绝 `..` |
| `file:///D:/v/a.mp4`、`D:\v\a.mp4` | 本地绝对文件 | 校验存在 → 命中缓存或创建切片任务 |
| 空串/缺省 | 非法 | `missing_src` |

### 5.2 MIME 推断

| 扩展名 | MIME | kind |
|---|---|---|
| `.m3u8` | `application/x-mpegURL` | `hls` |
| `.mp4` / `.m4v` | `video/mp4` | `mp4` |
| `.webm` | `video/webm` | `webm` |
| `.ogv` / `.ogg` | `video/ogg` | `ogg` |
| `.flv` | `video/x-flv` | `flv` |
| `.ts` | `video/mp2t` | `ts` |
| 其他 | `application/octet-stream` | `unknown` |

### 5.3 源分类

- `http(s)://`、`rtmp://`、`rtsp://` → 远程直通；
- `file://` 与 Windows 盘符路径 → 本地文件；
- Unix 绝对路径：磁盘上存在 → 本地文件；`web_root` 下存在 → 站内路径；
  `/media/`、`/live/`、`/pre/` 前缀 → 站内路径；其余 → 本地文件，
  不存在时返回 `file_not_found`；
- 其他相对路径 → 站内路径。

### 5.4 错误码

| `error` | 触发条件 |
|---|---|
| `missing_src` | `src` 缺失或为空 |
| `invalid_src` | 站内路径包含 `..` |
| `file_not_found` | 本地绝对路径不存在 |
| `file_unreadable` | 无法读取文件元数据 |
| `invalid_max_height` | `max_height` 不是 0 或 144–4320 的整数 |
| `ffmpeg_not_found` | 需要切片/推流但未找到 ffmpeg |
| `internal_error` | 未预期 panic（不应出现） |

## 6. `prepare`

请求：

```json
{ "path": "D:/video/a.mp4", "force": false, "transcode": false, "max_height": 720 }
```

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `path` / `src` | string | 是 | 本地绝对路径 |
| `force` | bool | 否 | 忽略缓存重新切片 |
| `transcode` | bool | 否 | 转码为 H.264/AAC，默认 `-c copy` |
| `max_height` | number | 否 | 转码时输出最大高度（144–4320，`0` 表示不限制） |

响应：

```json
{
  "task": "t1",
  "state": "running",
  "progress": 12.5,
  "message": "正在切片…",
  "url": null,
  "url_when_ready": "/media/<cache_key>/index.m3u8",
  "cache_key": "<cache_key>"
}
```

> 命中缓存时 `state` 为 `done`、`task` 为 `null`、`url` 直接可用。

缓存键由「规范路径 + 文件大小 + mtime + 切片模式（copy/transcode + max_height）」
计算（FNV-1a 64），同一文件的流拷贝、原分辨率转码与 720p 转码互不覆盖。产物目录：

```
<web_root>/media/<cache_key>/
├── index.m3u8
├── seg-00000.ts
└── ffmpeg.log
```

### 6.1 低配机器播放

高码率 1080p 源在低配机器上容易掉帧。建议设置 `transcode:true` 并用
`max_height: 720`（或 `480`）生成低分辨率副本：

```json
{ "path": "D:/video/a.mp4", "transcode": true, "max_height": 720 }
```

- 只在源高度大于 `max_height` 时缩放，不会把低分辨率源放大；
- 切片任务以低于浏览器的进程优先级运行（Windows），减少与播放争抢 CPU；
- 2 核及以下的机器默认 `max_jobs=1`、`ffmpeg_threads=1`；
- 前端在检测到 4 核/4GB 及以下设备时会默认勾选“低配模式（720p）”。

## 7. `task` / `stop`

```json
{ "id": "t1" }
```

`task` 响应：

```json
{
  "id": "t1",
  "state": "running",
  "progress": 42.5,
  "message": "正在切片…",
  "url": null,
  "input": "D:/video/a.mp4",
  "cache_key": "<cache_key>",
  "updated_at": 1764550000000
}
```

`state`：`queued` / `running` / `done` / `failed` / `stopped` / `stopping`。
`stop` 会设置取消标志；后台线程在 200 ms 内杀掉 ffmpeg 并把状态置为 `stopped`。

## 8. `media_start`

### 8.1 接收 RTMP 推流（`mode = "push"`）

请求：

```json
{ "stream": "demo", "app": "live", "port": 1935, "mode": "push" }
```

响应：

```json
{
  "id": "s1",
  "app": "live",
  "stream": "demo",
  "mode": "push",
  "src": null,
  "bind": "127.0.0.1",
  "port": 1935,
  "rtmp_url": "rtmp://127.0.0.1:1935/live/demo",
  "hls_url": "/live/live/demo/index.m3u8",
  "state": "running",
  "message": "等待推流…",
  "hls_ready": false,
  "updated_at": 1764550000000
}
```

插件随后拉起：

```bash
ffmpeg -listen 1 -i rtmp://127.0.0.1:1935/live/demo \
  -c copy -f hls -hls_time 2 -hls_list_size 6 \
  -hls_flags delete_segments+omit_endlist+append_list+independent_segments \
  -hls_segment_filename web/live/live/demo/seg-%05d.ts \
  web/live/live/demo/index.m3u8
```

推流端（OBS 等）地址填 `rtmp_url`；cyctron 静态托管 `hls_url`，前端用 Video.js 播放。

### 8.2 拉流（`mode = "pull"`）

```json
{ "stream": "cam01", "app": "live", "mode": "pull", "src": "rtsp://192.168.1.10/stream" }
```

`src` 支持 `rtsp://`、`rtmp://`、`http(s)://`；RTSP 默认 `-rtsp_transport tcp`。

### 8.3 限制

- ffmpeg 的 `-listen 1` 是**单连接** RTMP server；同一端口只能接收一路推流。
- 绑定 `0.0.0.0` 时返回的 `rtmp_url` 使用 `127.0.0.1`；局域网推流请把主机名替换为实际网卡 IP。
- 多路推流需要为每路分配不同端口，或后续嵌入 xiu 的 `rtmp` crate 实现真正的多路 RTMP server。
- 输出只有 HLS；HTTP-FLV / WebRTC 未实现。

### 8.4 错误码

| `error` | 触发条件 |
|---|---|
| `missing_stream` | 未传 `stream` |
| `invalid_stream` / `invalid_app` | 名称含非法字符 |
| `invalid_port` | 端口为 0 或超出范围 |
| `invalid_mode` | 不是 `push` / `pull` |
| `missing_src` | `pull` 模式没有 `src` |
| `invalid_src` | `pull` 的 `src` 协议不支持 |
| `port_in_use` | 同一端口已有活跃会话 |
| `ffmpeg_not_found` | 未找到 ffmpeg |
| `io_error` | 创建输出目录失败 |

## 9. `media_status` / `media_stop` / `media_list`

`media_status` 与 `media_stop` 接受 `{"id":"s1"}` 或 `{"stream":"demo"}`；`stream` 查询优先返回活跃会话，否则返回最近更新的一个。

`media_list`：

```json
{
  "sessions": [
    { "id": "s1", "stream": "demo", "state": "running", "hls_ready": true, "...": "..." }
  ]
}
```

## 10. `info`

```json
{
  "ok": true,
  "method": "POST",
  "interface": "info",
  "data": {
    "name": "videoplay_plugin",
    "version": "0.1.7",
    "abi": "v1",
    "endpoint": "/videoplay_plugin",
    "docs": ["docs/plugin-api.md", "docs/streaming.md"],
    "planned": ["http_flv", "webrtc"],
    "notes": "本地文件与 RTMP 推流都由插件管理 ffmpeg 子进程，HLS 产物写入 cyctron 静态根；不使用 nginx/SRS。"
  }
}
```

## 11. 运行配置

| 环境变量 | 作用 | 默认 |
|---|---|---|
| `VIDEOPLAY_WEB_ROOT` / `CYCTRON_WEB_ROOT` | cyctron 静态根目录 | `<cwd>/web` |
| `VIDEOPLAY_FFMPEG` | ffmpeg 可执行文件 | 自动探测 |
| `VIDEOPLAY_FFPROBE` | ffprobe 可执行文件 | 自动探测 |
| `VIDEOPLAY_RTMP_BIND` | RTMP 监听地址 | `127.0.0.1` |
| `VIDEOPLAY_RTMP_PORT` | RTMP 默认端口 | `1935` |
| `VIDEOPLAY_MAX_JOBS` | 同时运行的切片任务数 | `min(2, CPU 核数)` |
| `VIDEOPLAY_FFMPEG_THREADS` | 转码时 ffmpeg 编码线程数 | `min(2, CPU 核数)` |

ffmpeg 探测顺序：

1. 环境变量；
2. `<cwd>/bin/`、`<cwd>/tools/`、`<cwd>/libary/`、`<cwd>/libary/bin/`；
3. cyctron 可执行文件所在目录及其 `bin/`、`tools/`、`libary/`、`libary/bin/`；
4. `PATH`。

`dytes install sys videoplay_plugin` 会把 `ffmpeg_sidecar` 装到 `<cwd>/libary/`，
因此第 2 步即可命中；Unix 下插件会在找到后补 `0755` 执行位。

## 12. 前端调用

`web/src/videoplay/play.ts`：

```ts
const res = await fetch(`${CYCTRON_BASE}/videoplay_plugin`, {
  method: "POST",
  headers: { "Content-Type": "application/json", "FFI-Symbol": "play" },
  body: JSON.stringify({ src }),
});
const body = await res.json();
if (!body.ok) throw new Error(body.message ?? body.error);

if (body.data.state === "preparing") {
  // 轮询 task，完成后再次调用 play
}
player.src({ src: body.data.url, type: body.data.mime });
```

## 13. 版本与兼容

- HTTP 契约版本在 `health.data.abi` 中固定为 `v1`（普通 2 参数接口）；
- 插件只导出普通符号（`post_play` 等），不提供 `_v2` 后缀；
- 要求 cyctron ≥ 1.0.22（普通两参数 ABI + 1 MiB 输出缓冲）；1.0.21 可运行但缓冲仅 64 KiB，
  1.0.19 / 1.0.20 只调用 `_v2` 符号，不兼容；
- 新增接口只增加 `FFI-Symbol` 与导出符号，不改变既有签名；
- 破坏性变更需同步更新本文档与 `web/` 调用方，并提升包版本。
