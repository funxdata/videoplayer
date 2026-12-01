# issues

使用 `videoplayer` 过程中发现的问题记录。每条 issue 一个文件，包含现象、复现、影响与建议。

| 编号 | 标题 | 级别 |
| --- | --- | --- |
| 001 | dytes 线上 cyctron 1.0.18 无法加载 videoplay_plugin（libary v2） | P0 |
| 002 | dytes 安装 videoplayer web 包失败，且 0.1.1 未进入线上索引 | P1 |
| 003 | sys 包不含 ffmpeg/ffprobe，安装后无法切片 | P1 |
| 004 | health 返回的 version 与包版本不一致 | P2 |
| 005 | 远程 / 站内 MP4 原样返回，前端容易误用直连大文件 | P2 |

测试环境（2026-12-01）：

| 项 | 值 |
| --- | --- |
| 系统 | Ubuntu 24.04 / x86_64，无 sudo |
| dytes | 0.2.27（本地）、0.2.31（发布 workflow） |
| cyctron | dytes 线上 1.0.18；本地另用源码 v1.0.19 自编译验证 |
| videoplayer | web 0.1.0（线上唯一版本）；sys videoplay_plugin 0.1.1 |
| 宿主项目 | `yumen65_screen_web`（web-tkit + cyctron 插件代理） |
