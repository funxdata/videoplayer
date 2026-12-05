# videoplayer 文档

> 日常使用请先看 [usage.md](./usage.md)。

本地视频播放器的需求与设计文档。项目由两个可独立发布的包组成，均使用 `dytes` 管理：

| 目录 | dytes 类型 | 角色 |
|---|---|---|
| `web/` | `web` | 页面与播放器 UI（Deno + Video.js），由 cyctron 作为静态资源托管 |
| `plugin/` | `sys` | `videoplay_plugin`，Rust cdylib，经 cyctron libary 机制提供播放控制、切片与推流接收能力 |
| `ffmpeg_sidecar/` | `sys` | 随包提供四平台（windows / linux / arm / macos）ffmpeg/ffprobe；`arm` 为 Linux ARM64；由 `videoplay_plugin` 的 `dependencies-sys` 自动安装 |

> **不使用 nginx / SRS**。媒体内核是随包携带的 ffmpeg，由插件以子进程管理；HLS 产物写入 `web/`，由 cyctron 静态托管。

## 文档索引

| 文档 | 内容 |
|---|---|
| [usage.md](./usage.md) | **使用说明**：构建、部署、页面操作、HTTP API、配置、发布与排查 |
| [requirements.md](./requirements.md) | 核心需求：背景、目标、功能/非功能需求、验收标准、范围外 |
| [architecture.md](./architecture.md) | 总体架构、调用链、进程/线程模型、部署与打包 |
| [plugin-api.md](./plugin-api.md) | `videoplay_plugin` 的普通 2 参数 C ABI 与 HTTP 接口契约 |
| [streaming.md](./streaming.md) | 播放链路、RTMP/RTSP 输入，以及对 xiu / nginx-rtmp-module 的借鉴 |
| [roadmap.md](./roadmap.md) | 里程碑、当前实现状态与后续工作 |
| [stress-test.md](./stress-test.md) | 并发切片/快速切源/推流压力测试与低端机调优 |
| [../ffmpeg_sidecar/](../ffmpeg_sidecar/) | ffmpeg/ffprobe sys 包：固定版本、平台产物与许可证 |

## 一句话架构

```
浏览器页面(web/) --HTTP--> cyctron :44944 --libffi/C ABI--> videoplay_plugin
        ^                        |                              |
        |                        |                              └─ spawn ffmpeg
        +---- 静态资源 /assets ---+---- /media /live (HLS) <---- write web/
```

播放器不直接访问后端服务：页面先向 cyctron 的 `/videoplay_plugin` 发起请求，插件返回可播放描述（URL、MIME、类型）或任务 id；本地文件与推流由插件异步处理，HLS 分片再由 cyctron 静态提供。

## 快速验证

```bash
# 0. 打包前端（修改 web/src 后需要重跑）
cd web && deno task pack && cd ..

# 1. 构建插件
cargo build --release --manifest-path plugin/Cargo.toml

# 2. 放入 cyctron 的 libary 目录（Windows 示例；正式发布由 dytes 安装完成）
cp plugin/target/release/videoplay_plugin.dll <cyctron>/libary/

# 3. ffmpeg：正常路径是 dytes 自动安装 sidecar
#    dytes install sys videoplay_plugin   → libary/ffmpeg(.exe)、libary/ffprobe(.exe)
#    手工调试也可以放到 libary/、bin/ 或 libary/bin/，或用环境变量：
#    VIDEOPLAY_FFMPEG=D:/tools/ffmpeg.exe

# 4. 启动 cyctron（在 cyctron 启动目录，通常为 .dytes/）
./cyctron.exe start -port 44944

# 5. 调插件
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: health" -d '{}'

# 6. 本地文件切片（返回 task id）
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: prepare" -d '{"path":"D:/video/a.mp4"}'

# 7. 轮询任务
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: task" -d '{"id":"t1"}'

# 8. 打开页面（cyctron 静态服务指向 web/）
#    http://127.0.0.1:44944/?src=D:/video/a.mp4
```

### 项目内 `.dytes` 运行 + `deno task view`

项目根 `.dytes/` 是本地运行时目录（已 gitignore）：

```text
.dytes/
├── cyctron.exe
├── libary/videoplay_plugin.dll
├── libary/ffmpeg.exe
├── libary/ffprobe.exe
├── media-src/sample.mp4
└── web/{index.html,assets}
```

```bash
# 构建 + 打包
cargo build --release --manifest-path plugin/Cargo.toml
cd web && deno task pack && cd ..

# 放入运行时
cp plugin/target/release/videoplay_plugin.dll .dytes/libary/
cp -r web/index.html web/assets .dytes/web/

# 启动 cyctron（从 .dytes 启动）
cd .dytes && ./cyctron.exe start -port 44944

# 另开终端：启动前端开发服务器（127.0.0.1:8864）
cd web && deno task view
```

`deno task view` 运行 `web/dev_server.ts`，把 `/videoplay_plugin`、`/media/*`、`/live/*`
反向代理到 `http://127.0.0.1:44944`，因此页面与插件/HLS 同源，不会触发 cyctron
对非 loopback Origin 的 403。打开：

```text
http://127.0.0.1:8864/?src=D:/codes/github/funxdata/sys/videoplayer/.dytes/media-src/sample.mp4
```

> `deno task view:toolkit` 保留原生 toolkit 静态服务器（固定监听局域网 IP、无代理）。

### RTMP 推流

```bash
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: media_start" \
  -d '{"stream":"demo","mode":"push"}'
```

响应中的 `rtmp_url`（例如 `rtmp://127.0.0.1:1935/live/demo`）填到 OBS 的推流地址；`hls_ready=true` 后页面播放 `/live/live/demo/index.m3u8`。

> 插件句柄会被 cyctron 缓存：覆盖 DLL 后必须重启 cyctron 才会重新加载。
>
> **cyctron 版本要求**：插件使用普通 2 参数 FFI（`post_play` 等，不带 `_v2`），
> 要求 cyctron ≥ 1.0.22（1.0.21 可运行但输出缓冲仅 64 KiB；1.0.19 / 1.0.20
> 只调用 `_v2` 符号，不兼容）。
>
> cyctron 1.0.20+ 默认只监听 loopback 并校验 Host/Origin；局域网访问需
> `start -host 0.0.0.0` 并建议同时配置 `-token`。页面可用 `?token=`、
> `dev_server.ts` 可用 `CYCTRON_TOKEN` 携带令牌。
