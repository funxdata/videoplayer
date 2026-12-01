# issues

使用 `videoplayer` 过程中发现的问题记录。每条 issue 一个文件，包含现象、复现、影响与建议。

| 编号 | 标题 | 级别 | 状态 |
| --- | --- | --- | --- |
| 002 | dytes 安装 videoplayer web 包失败（0.1.2 索引已恢复，安装器仍失败） | P1 | 部分处理（待 dytes 修复） |
| 003 | cyctron 1.0.19+ 只调用 `_v2` 符号，普通 2 参数插件返回 404 | P1 | open（目标库 funxdata/cyctron） |
| 004 | cyctron 任务调度与 videoplay jobs 的融合可行性 | P2 | open / 待决策（目标库 funxdata/cyctron） |

> 2026-12-02 静态扫描的 001、004–019 已修复并删除：覆盖切片缓存/并发、
> 任务生命周期、直播端口与重连、ffmpeg 探测、前端契约、发布流程与压力测试脚本。
> 002 的“导出路径少 `assets/`”属于 dytes 安装器行为，仍需在 dytes 侧修复；
> 0.1.2 已进入线上索引，但 dytes 0.2.27 安装仍失败。
> 003/004 是当前未关闭的跨库项：cyctron 需要支持普通符号回退；任务调度融合方案待决策。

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
| dytes | 0.2.27（本地） |
| cyctron | dytes core 1.0.18 |
| videoplayer | web 0.1.2；sys videoplay_plugin 0.1.3；ffmpeg_sidecar 6.1.1 |
| 宿主项目 | `yumen65_screen_web`（web-tkit + cyctron 插件代理） |
