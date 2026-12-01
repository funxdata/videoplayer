# ffmpeg_sidecar

本包只包含 `ffmpeg` / `ffprobe` 可执行文件，供 `videoplay_plugin` 以子进程方式调用。

- 来源：<https://github.com/eugeneware/ffmpeg-static>，release `b6.1.1`（FFmpeg 6.1.1）。
- 产物按平台固定：
  - Windows / Linux：x86_64
  - macOS：arm64 + x86_64 经 `lipo` 合并为 universal2
- 每个下载产物都在 `ffmpeg_sidecar/versions.json` 中固定 SHA-256，
  由 `scripts/fetch_ffmpeg_sidecar.py` 校验后才进入发布目录。
- 许可证：GPL-3.0-or-later。二进制随包附带上游 LICENSE
  （安装后为 `libary/ffmpeg_sidecar-LICENSE.txt`）。
- 对应源码：<https://ffmpeg.org/download.html> 与
  <https://github.com/eugeneware/ffmpeg-static>。

## 支持矩阵

| 平台 | 架构 | 状态 |
| --- | --- | --- |
| Windows | x86_64 | 支持 |
| Linux | x86_64 | 支持 |
| macOS | universal2（arm64 + x86_64） | 支持 |
| Windows | arm64 | 暂不支持（会装到 x64 产物） |
| Linux | arm64 | 暂不支持（会装到 x64 产物） |

dytes 目前只有 `windows` / `linux` / `macos` 三个平台标签，没有架构维度；
ARM64 设备请自行提供匹配架构的 `ffmpeg`/`ffprobe`，或等待后续按架构拆包。
插件 `health` 会返回 `arch` 与 `warnings`，便于确认是否命中不支持的架构。

`dytes install sys videoplay_plugin` 会通过 `dependencies-sys` 自动安装本包；
文件落在应用运行目录的 `libary/` 下，插件会优先从该目录查找。
