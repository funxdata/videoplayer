### videoplayer

本地视频播放器：`web`（Video.js）→ cyctron → `videoplay_plugin`（Rust cdylib）。

不使用 nginx / SRS。插件管理随包的 ffmpeg 子进程完成本地切片、RTMP 推流接收和 RTSP/RTMP 拉流，HLS 产物写入 cyctron 静态根目录后由 cyctron 托管。

##### 能力

* 单个视频切片为 HLS，按分片加载，避免整文件加载卡顿。
* 低配机器支持 720p 转码模式，低核机器默认串行切片，ffmpeg 以低优先级运行。
* 本地文件异步切片，任务进度可查询、可取消。
* 多视频切换复用同一个播放器实例，减少屏闪。
* RTMP 推流接收（`ffmpeg -listen 1`）→ HLS。
* RTSP/RTMP 拉流 → HLS。
* 切片按「路径 + 大小 + mtime + 切片模式」缓存。

##### 目录

| 目录 | 说明 |
|---|---|
| `web/` | Video.js 页面与前端调用 |
| `plugin/` | `videoplay_plugin` Rust cdylib |
| `docs/` | 需求、架构、接口与流媒体说明 |

##### 快速开始

```bash
cd web && deno task pack && cd ..   # 修改前端后重新生成 assets/videoplayer_app_<version>.js
cargo build --release --manifest-path plugin/Cargo.toml
# 发布后由 dytes 安装：插件进 libary/，ffmpeg_sidecar 自动提供 libary/ffmpeg
# dytes install sys videoplay_plugin
# 启动 cyctron 后打开 http://127.0.0.1:44944/?src=D:/video/a.mp4
```

> 插件使用 cyctron 1.0.21+ 的普通两参数 ABI，要求 **cyctron ≥ 1.0.22**
> （1.0.21 输出缓冲仅 64 KiB；1.0.19 / 1.0.20 的 `_v2` ABI 不兼容）。
> 局域网访问需 `start -host 0.0.0.0`，建议同时配置 `-token`。

使用说明：[docs/usage.md](./docs/usage.md)；文档索引：[docs/README.md](./docs/README.md)。
