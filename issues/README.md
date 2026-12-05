# issues

使用 `videoplayer` 过程中发现的问题记录。每条 issue 一个文件，包含现象、复现、影响与建议。

| 编号 | 标题 | 级别 | 状态 |
| --- | --- | --- | --- |
| 002 | dytes 安装 videoplayer web 包失败（0.1.2 索引已恢复，安装器仍失败） | P1 | 部分处理（待 dytes 修复，见 dytes I-23；2026-12-05 Windows/0.2.33 复验仍失败） |
| 004 | cyctron 任务调度与 videoplay jobs 的融合可行性 | P2 | open / 待决策（目标库 funxdata/cyctron） |
| 005 | 低配电脑播放 1080p 卡顿 | P1 | 已修复（0.1.5） |
| 020 | 弱网下 HLS 播放卡顿：copy 切片码率过高、VHS 串行整片下载 | P2 | open（0.1.5 低配模式可缓解） |
| 021 | 0.1.1 在 kiosk 的发布与部署缺口：Linux 产物缺失、videojs 未随包、`/video-manifest` 仅 dev_server 提供 | P1 | open（线上 PR #1 仍 open、未合并；2026-12-05 核对） |
| 022 | 宿主集成缺少 videojs 静态资源的路径约定 | P2 | open（现场手工复制绕过） |
| 023 | 低配 kiosk 上 1080p 卡顿：WebKit 合成开关与 GStreamer 插件缺失 | P1 | 已修复（现场配置，2026-12-03） |
| 024 | 宿主自定义播放器时缺少可直接导入的网页插件模块 | P2 | 已处理（web 0.1.7：exports + 集成文档，2026-12-05） |

> 2026-12-05 同步线上 issue 状态：
> GitHub 仓库当前只有 PR #1（021，分支 `issue-021-kiosk-release-gaps`），
> 仍为 open、未合并、0 评论、1 commit；其内容已在本地 `4b89881` 同步。
> 本地 004、020、022 在线上没有独立 issue/PR，状态保持 open，以本地记录为准。
> 本次核对不改变这四条 issue 的正文，仅更新 021 的线上状态说明。

> 2026-12-03 低配 kiosk 实测（i5-4200M / 4 线程 / Ubuntu 26.04）：
> `WEBKIT_DISABLE_COMPOSITING_MODE=1` 使 1080p 实际呈现帧从 853 降到 414
> （dropped 0→11）；移除该开关并安装 `gstreamer1.0-plugins-bad` 后恢复 1.00×、0 丢帧。
> 详见 `023-lowend-kiosk-webkit-compositing.md`。

> 2026-12-03 同步线上 PR #1（`issue-021-kiosk-release-gaps`）：
> 新增 021（来自宿主 `yumen65_screen_web` issues/001，kiosk 发布与部署缺口）；
> 本地原有的 021 videojs 资源条目改号为 022，避免与线上编号冲突。

> 2026-12-02 静态扫描的 001、004–019 已修复并删除：覆盖切片缓存/并发、
> 任务生命周期、直播端口与重连、ffmpeg 探测、前端契约、发布流程与压力测试脚本。
> 002 的“导出路径少 `assets/`”属于 dytes 安装器行为，仍需在 dytes 侧修复；
> 0.1.2 已进入线上索引，但 dytes 0.2.27 安装仍失败。
> 003（cyctron 普通 ABI 回退）已由 cyctron 1.0.21/1.0.22 解决，对应文件已删除；
> 004 是当前未关闭的跨库项：任务调度融合方案待决策。
> 005 修复低配机器卡顿：低核默认串行、ffmpeg 降优先级、720p 低配模式与前端轮询退避（0.1.5）。

## 2026-12-02 本地复验（py 项目 yumen65_screen_web）

按插件 0.1.3、web 0.1.2、ffmpeg_sidecar 6.1.1 复验原 001–005，结论如下：

| 原编号 | 结论 | 校验证据 |
| --- | --- | --- |
| 001 cyctron 1.0.18 无法加载 v2 插件 | **关闭** | 插件 0.1.3 改为普通 2 参数 ABI（`abi: v1`）；cyctron 1.0.18 上 `/videoplay_plugin` health 返回 200，切片任务完成并输出 `/media/<key>/index.m3u8` |
| 002 web 包安装失败 / 0.1.1 缺失 | **部分关闭**（安装器转 dytes） | `dytes install web videoplayer --version 0.1.2` 已能下载到 0.1.2 资源（索引恢复）；但 dytes 0.2.27 仍把导出文件写到 `web/videoplayer/<文件名>`，校验按 `assets/...` 找不到，安装失败 |
| 003 缺少 ffmpeg sidecar | **关闭** | `dytes install sys videoplay_plugin --version 0.1.3` 自动安装 `ffmpeg_sidecar 6.1.1` 到 `libary/`；health：`ffmpeg:true`、`local_file_slicing:true`、`missing:[]` |
| 004 health 版本与包版本不一致 | **关闭** | health 返回 `version:"0.1.3"`，与 `plugin/dytes.json` 一致 |
| 005 远程/站内 MP4 直通 | **关闭** | `play` 新增 `sliced` / `requires_local_path`；远程 URL 返回 `requires_local_path:true`；本地绝对路径返回 `sliced:true` 并生成 HLS |

复验环境：Ubuntu 24.04 / x86_64；dytes 0.2.27；cyctron 1.0.18（dytes core）；
videoplay_plugin 0.1.3；ffmpeg_sidecar 6.1.1；宿主项目 `yumen65_screen_web`。

已关闭的 001/003(ffmpeg)/004(version)/005 对应文件已由 2026-12-02 的维护提交删除，
本文表格作为关闭记录保留。

当前环境（2026-12-02）：

| 项 | 值 |
| --- | --- |
| 系统 | Ubuntu 24.04 / x86_64，无 sudo |
| dytes | 0.2.32（本地） |
| cyctron | dytes core 1.0.22 |
| videoplayer | web 0.1.5；sys videoplay_plugin 0.1.5；ffmpeg_sidecar 6.1.1 |
| 宿主项目 | `yumen65_screen_web`（web-tkit + cyctron 插件代理） |

## 2026-12-02 弱网播放分析（020）

- 8 Mbps 下 copy 切片 30 秒只播放 11.5 秒（0.39 倍速），waiting 落在 6s/12s 分片边界；
- 分片严格串行下载：首片 8.4 MB/9.4s，第二片 10.61 MB/11.76s，均只承载 6s 内容；
- `-hls_time 2` 对照仍为 0.40 倍速，说明缩短分片只改善首播与卡顿粒度，不解决吞吐；
- `transcode: true` 生成约 2.5 Mbps 的 HLS 后，同带宽 0.99 倍速、0 次 waiting；
- CPU 20x + 2 核（网络不限速）下，copy 版降到 0.72 倍速、3 次 waiting、14 帧掉帧；
  同条件 transcode 版仍 1.00 倍速、0 waiting、0 掉帧；
- 详见 `020-weak-network-hls-stutter.md`。

## 2026-12-02 低配播放修复（005 / 0.1.5）

- 2 核及以下默认 `max_jobs=1`、`ffmpeg_threads=1`；4 核及以上保持 2；
- 本地切片/转码在 Windows 下以 `BELOW_NORMAL_PRIORITY_CLASS` 运行，避免与播放抢 CPU；
- `play` / `prepare` 新增 `max_height`，转码时按源高度缩放（只缩不放），缓存键纳入该参数；
- 新增 `VIDEOPLAY_TRANSCODE_MAX_HEIGHT` 环境变量；
- 前端检测 4 核/4GB 及以下设备，默认启用“低配模式（720p）”，支持 `?lowend=1/0`；
- 任务轮询从 500 ms 退避到 1.5 s，新增 `waiting` / `stalled` / `error` 状态提示；
- health 增加 `config.cpu_cores` 与 `config.transcode_max_height`；
- 验证：43 项 Rust 测试、`deno check`、720p 转码与 copy 缓存键隔离、Windows
  ffmpeg `BelowNormal` 优先级、`MAX_JOBS=1` 下 copy/720p 压测全部通过。
- 020 的“默认/自动转码、`maxrate`、可配置 `hls_time`、多码率”仍是后续项。

## 2026-12-02 0.1.5 独立校验（Linux / dytes 0.2.32）

宿主 `yumen65_screen_web`（Ubuntu 24.04、Chromium 155 headless）复核 0.1.5：

| 校验项 | 结果 |
| --- | --- |
| `dytes update` 安装插件 | 通过，`libary/videoplay_plugin.so` 0.1.5 |
| health | `version:"0.1.5"`、`missing:[]`、`cpu_cores:8`、`max_jobs:2`、`ffmpeg_threads:2`、`transcode_max_height:null` |
| 2 核限制（`taskset -c 0,1`） | `cpu_cores:2`、`max_jobs:1`、`ffmpeg_threads:1`，符合低核默认串行 |
| `max_height=720` 转码 | 1280×720，15 MB/98s ≈ 1.2 Mbps；缓存键 `7072e5f509d3e3b3`，与 copy（`312b719f…`）和 1080p 转码（`33ddcd6f…`）隔离 |
| `VIDEOPLAY_TRANSCODE_MAX_HEIGHT=720` | health 显示 720；`play` 不传 `max_height` 命中同一 720p 缓存 |
| 只缩不放 | 720p 源 + `max_height=1080` 输出仍为 1280×720 |
| 非法 `max_height` | 100 / 5000 / `"720"` / -1 均返回 `invalid_max_height` |
| 720p 弱网播放 | 8 Mbps：30s 播放 29.9s（1.00 倍速）、0 waiting、0 掉帧 |
| 720p 低配播放 | CPU 20x + 2 核：20s 播放 20.11s（1.00 倍速）、0 waiting、0 掉帧 |
| web 包 0.1.5 安装 | **失败**：dytes 0.2.32（Linux）仍把导出文件写到 `web/videoplayer/<文件名>`，校验按 `assets/...` 找不到（issue 002 的导出路径问题在 Linux 同样存在） |
| 宿主接入 | 已接入：默认（8 核/8GB）走 copy 1080p；`?lowend=1` 或模拟 2 核/4GB 自动转码 1280×720，模式标签显示「插件 HLS · 720p」 |

结论：005 的插件侧修复在 Linux 上同样成立，720p 切片在弱网（8 Mbps）与极低 CPU
（20x + 2 核）下均无卡顿；web 包安装仍被 dytes 安装器阻塞，低配模式需宿主自行接入。

## 2026-12-05 宿主 yumen98 集成复验（002 / 024）

- dytes **0.2.33**（当前最新）在 Windows 上安装 web 0.1.6 仍失败：
  `assets/css/base.css` 下载后落到 `web/videoplayer/base.css`，校验按
  `assets/css/base.css` 查找，报 `os error 3`；0.2.26 的 `index.html` 大小不匹配
  不再出现，但「basename 落盘 / exports 完整路径校验」的核心问题仍在。
- core/sys 安装正常：cyctron 1.0.23、videoplay_plugin 0.1.7、ffmpeg_sidecar 6.1.2；
  health 为 `version:"0.1.7"`、`missing:[]`、`local_file_slicing:true`。
- 宿主 `yumen98_screen_web` 以 `.dytes/env` 作为运行目录（cyctron、libary、
  web/HLS 输出都在其中），`dev_server.ts` 以该目录为 cwd 启动 cyctron；
  1080p copy 切片、自动连播与列表循环实测通过。
- 新增 024：web 包只发布 demo 页面，宿主自定义 UI 需要复制
  `web/src/videoplay/play.ts`；建议在 `exports` 或 `docs/usage.md` 中明确该集成方式。
