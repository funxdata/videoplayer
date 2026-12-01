# issues

使用 `videoplayer` 过程中发现的问题记录。每条 issue 一个文件，包含现象、复现、影响与建议。

| 编号 | 标题 | 级别 | 状态 |
| --- | --- | --- | --- |
| 002 | dytes 安装 videoplayer web 包失败，且 0.1.1 未进入线上索引 | P1 | 部分处理（待重发索引） |
| 003 | cyctron 1.0.19+ 只调用 `_v2` 符号，普通 2 参数插件返回 404 | P1 | open（目标库 funxdata/cyctron） |
| 004 | cyctron 任务调度与 videoplay jobs 的融合可行性 | P2 | open / 待决策（目标库 funxdata/cyctron） |

> 2026-12-02 静态扫描的 001、004–019 已修复并删除：覆盖切片缓存/并发、
> 任务生命周期、直播端口与重连、ffmpeg 探测、前端契约、发布流程与压力测试脚本。
> 002 的“导出路径少 `assets/`”属于 dytes 安装器行为，仍需在 dytes 侧修复并重发索引。
> 003/004 是当前未关闭的跨库项：cyctron 需要支持普通符号回退；任务调度融合方案待决策。

测试环境（2026-12-01）：

| 项 | 值 |
| --- | --- |
| 系统 | Ubuntu 24.04 / x86_64，无 sudo |
| dytes | 0.2.27（本地）、0.2.31（发布 workflow） |
| cyctron | dytes 线上 1.0.18；本地另用源码 v1.0.19 自编译验证 |
| videoplayer | web 0.1.0（线上唯一版本）；sys videoplay_plugin 0.1.3 |
| 宿主项目 | `yumen65_screen_web`（web-tkit + cyctron 插件代理） |
