# ffmpeg sidecar

把平台对应的 `ffmpeg` / `ffprobe` 放到这里（Windows 为 `ffmpeg.exe`、`ffprobe.exe`），
发布后插件会从 cyctron 运行目录的 `bin/` 或 `libary/bin/` 查找。

可执行文件不随仓库提交（见根目录 `.gitignore`）；也可以用环境变量覆盖：

```bash
VIDEOPLAY_FFMPEG=D:/tools/ffmpeg.exe
VIDEOPLAY_FFPROBE=D:/tools/ffprobe.exe
```

查找顺序见 `docs/plugin-api.md` 的「运行配置」一节。
