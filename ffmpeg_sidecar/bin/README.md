# 构建产物目录

这里的 `ffmpeg` / `ffprobe` / `LICENSE-ffmpeg.txt` 由
`scripts/fetch_ffmpeg_sidecar.py` 从固定版本的 release 下载并校验后生成，
不提交到仓库（见根目录 `.gitignore`）。

发布流程会在各平台 runner 上执行：

```bash
python scripts/fetch_ffmpeg_sidecar.py --platform windows
python scripts/fetch_ffmpeg_sidecar.py --platform linux
python scripts/fetch_ffmpeg_sidecar.py --platform macos
```
