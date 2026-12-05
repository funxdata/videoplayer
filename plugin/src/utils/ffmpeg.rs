//! ffmpeg / ffprobe 探测与命令构造。
//!
//! 插件不链接 libav*，而是把 ffmpeg 当作随包携带的 sidecar 可执行文件：
//! 本地文件切片、RTMP 推流接收、RTSP/RTMP 拉流都通过子进程完成，避免阻塞
//! cyctron 的 mongoose 主线程。

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// 让后台切片/转码进程低于浏览器/播放器的调度优先级。
#[cfg(windows)]
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

fn exe_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    }
}

/// 按优先级列出查找目录。
///
/// `libary/` 是 dytes 安装 sys 包时的平铺目标（例如 `libary/ffmpeg`），
/// 因此必须排在 `libary/bin/` 之前；两者都保留以兼容手工部署。
fn search_dirs(cwd: Option<&Path>, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for base in [cwd, exe_dir].into_iter().flatten() {
        dirs.push(base.to_path_buf());
        dirs.push(base.join("bin"));
        dirs.push(base.join("tools"));
        dirs.push(base.join("libary"));
        dirs.push(base.join("libary").join("bin"));
    }
    dirs
}

/// dytes 下载的可执行文件默认没有执行位；找到后补一次 0755。
#[cfg(unix)]
pub fn ensure_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    let mode = metadata.permissions().mode();
    if mode & 0o111 == 0 {
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o755));
    }
}

#[cfg(not(unix))]
pub fn ensure_executable(_path: &Path) {}

/// 在若干候选目录和 PATH 中查找可执行文件。
pub fn find_tool(tool: &str) -> Option<PathBuf> {
    let name = exe_name(tool);
    let cwd = env::current_dir().ok();
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));

    for dir in search_dirs(cwd.as_deref(), exe_dir.as_deref()) {
        let candidate = dir.join(&name);
        if candidate.is_file() {
            ensure_executable(&candidate);
            return Some(candidate);
        }
    }

    // PATH 兜底：真正能执行才算找到。
    let mut probe = Command::new(&name);
    probe
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        probe.creation_flags(CREATE_NO_WINDOW);
    }
    let ok = probe.status().map(|s| s.success()).unwrap_or(false);
    ok.then(|| PathBuf::from(name))
}

/// 构造 ffmpeg 基础命令。
///
/// `low_priority` 影响调度优先级：Windows 使用 `BELOW_NORMAL_PRIORITY_CLASS`，
/// Unix 使用 `nice -n 10`。本地切片/转码在低端机上与浏览器解码争抢 CPU 时，
/// 降低优先级可明显减少播放掉帧。
fn base_command(ffmpeg: &Path, low_priority: bool) -> Command {
    #[cfg(unix)]
    let mut cmd = if low_priority {
        let mut cmd = Command::new("nice");
        cmd.arg("-n").arg("10").arg(ffmpeg);
        cmd
    } else {
        Command::new(ffmpeg)
    };
    #[cfg(not(unix))]
    let mut cmd = Command::new(ffmpeg);
    cmd.stdin(Stdio::null())
        .arg("-hide_banner")
        .arg("-nostdin")
        .arg("-y")
        .arg("-loglevel")
        .arg("warning")
        .arg("-progress")
        .arg("pipe:1")
        .arg("-nostats");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let flags = if low_priority {
            CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
        } else {
            CREATE_NO_WINDOW
        };
        cmd.creation_flags(flags);
    }
    cmd
}

/// 本地文件 → HLS（VOD）。
///
/// `threads` 只作用于转码编码器；`-c copy` 不重新编码，不受影响。
/// `scale_height` 只在转码时生效，用于把高分辨率源缩到低配机器能流畅
/// 解码的高度（例如 1080p → 720p）。
pub fn slice_command(
    ffmpeg: &Path,
    threads: usize,
    input: &Path,
    out_dir: &Path,
    transcode: bool,
    scale_height: Option<u32>,
) -> Command {
    let mut cmd = base_command(ffmpeg, true);
    cmd.arg("-i").arg(input);
    cmd.args(["-map", "0:v:0?", "-map", "0:a:0?", "-sn", "-dn"]);

    if transcode {
        if let Some(height) = scale_height {
            cmd.args(["-vf", &format!("scale=-2:{height}")]);
        }
        cmd.args([
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p",
        ]);
        let threads = threads.to_string();
        cmd.args(["-threads", threads.as_str()]);
        cmd.args(["-c:a", "aac", "-b:a", "128k", "-ac", "2"]);
    } else {
        cmd.args(["-c", "copy"]);
    }

    cmd.args([
        "-f",
        "hls",
        "-hls_time",
        "6",
        "-hls_playlist_type",
        "vod",
        "-hls_flags",
        "independent_segments",
        "-hls_segment_filename",
    ])
    .arg(out_dir.join("seg-%05d.ts"))
    .arg(out_dir.join("index.m3u8"));
    cmd
}

/// RTMP 推流接收：ffmpeg 以 `-listen 1` 充当单连接 RTMP server，直接写 HLS。
///
/// 直播 HLS 参数参考 nginx-rtmp-module 的 HLS 模块：短分片、滑动窗口、
/// 删除旧分片、不写 ENDLIST；xiu 的 hls crate 采用同样的播放列表模型。
pub fn rtmp_listen_command(
    ffmpeg: &Path,
    bind: &str,
    port: u16,
    app: &str,
    stream: &str,
    out_dir: &Path,
) -> Command {
    let host = if bind.contains(':') && !bind.starts_with('[') {
        format!("[{bind}]")
    } else {
        bind.to_string()
    };
    let url = format!("rtmp://{host}:{port}/{app}/{stream}");

    let mut cmd = base_command(ffmpeg, false);
    cmd.args(["-listen", "1"]).arg("-i").arg(url);
    cmd.args([
        "-map", "0:v:0?", "-map", "0:a:0?", "-sn", "-dn", "-c", "copy",
    ]);
    live_hls_args(&mut cmd, out_dir);
    cmd
}

/// RTSP/RTMP/HTTP 拉流转 HLS。
///
/// 增加读超时与 HTTP 重连参数，网络抖动时让 ffmpeg 自己先尝试恢复；
/// 会话级重试由 `jobs::run_session` 负责（issue 017）。
pub fn pull_command(ffmpeg: &Path, src: &str, out_dir: &Path) -> Command {
    let mut cmd = base_command(ffmpeg, false);
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("rtsp://") {
        cmd.args(["-rtsp_transport", "tcp", "-rw_timeout", "15000000"]);
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        cmd.args([
            "-reconnect",
            "1",
            "-reconnect_streamed",
            "1",
            "-reconnect_delay_max",
            "5",
            "-rw_timeout",
            "15000000",
        ]);
    } else {
        cmd.args(["-rw_timeout", "15000000"]);
    }
    cmd.arg("-i").arg(src);
    cmd.args([
        "-map", "0:v:0?", "-map", "0:a:0?", "-sn", "-dn", "-c", "copy",
    ]);
    live_hls_args(&mut cmd, out_dir);
    cmd
}

fn live_hls_args(cmd: &mut Command, out_dir: &Path) {
    cmd.args([
        "-f",
        "hls",
        "-hls_time",
        "2",
        "-hls_list_size",
        "6",
        "-hls_flags",
        "delete_segments+omit_endlist+append_list+independent_segments",
        "-hls_segment_filename",
    ])
    .arg(out_dir.join("seg-%05d.ts"))
    .arg(out_dir.join("index.m3u8"));
}

/// 用 ffprobe 读取媒体时长（微秒），失败时返回 `None`。
pub fn probe_duration(ffprobe: &Path, input: &Path) -> Option<u64> {
    let mut cmd = Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-show_entries",
        "format=duration",
        "-of",
        "default=nw=1:nk=1",
    ])
    .arg(input)
    .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let seconds: f64 = text.trim().parse().ok()?;
    (seconds.is_finite() && seconds > 0.0).then_some((seconds * 1_000_000.0) as u64)
}

/// 用 ffprobe 读取首个视频流高度，失败时返回 `None`。
///
/// 转码前用它判断是否需要缩放，避免把低分辨率源放大。
pub fn probe_video_height(ffprobe: &Path, input: &Path) -> Option<u32> {
    let mut cmd = Command::new(ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=height",
        "-of",
        "default=nw=1:nk=1",
    ])
    .arg(input)
    .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().parse::<u32>().ok().filter(|h| *h > 0)
}

/// 解析 `-progress` 输出行，返回 0..=99 的百分比。
pub fn progress_percent(line: &str, duration_us: u64) -> Option<f64> {
    if duration_us == 0 {
        return None;
    }
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or_else(|| {
            line.strip_prefix("out_time=")
                .and_then(parse_clock)
                .map(|us| us)
        })?;
    let pct = (value as f64 / duration_us as f64) * 100.0;
    Some(pct.clamp(0.0, 99.0))
}

/// `HH:MM:SS.ffffff` → 微秒。
fn parse_clock(value: &str) -> Option<u64> {
    let value = value.trim();
    let (clock, frac) = value.split_once('.').unwrap_or((value, "0"));
    let mut parts = clock.split(':');
    let h: u64 = parts.next()?.parse().ok()?;
    let m: u64 = parts.next()?.parse().ok()?;
    let s: u64 = parts.next()?.parse().ok()?;
    let micros = frac
        .chars()
        .take(6)
        .collect::<String>()
        .parse::<u64>()
        .ok()
        .map(|v| v * 10u64.pow((6 - frac.len().min(6)) as u32))
        .unwrap_or(0);
    Some(((h * 60 + m) * 60 + s) * 1_000_000 + micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_of(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn search_dirs_include_dytes_libary() {
        let dirs = search_dirs(Some(Path::new("/app")), Some(Path::new("/app/libary")));
        assert!(dirs.contains(&PathBuf::from("/app/libary")));
        assert!(dirs.contains(&PathBuf::from("/app/libary/bin")));
        // libary 根目录用于 dytes sys 包的平铺安装，必须先于 libary/bin。
        let root = dirs
            .iter()
            .position(|p| p == Path::new("/app/libary"))
            .unwrap();
        let nested = dirs
            .iter()
            .position(|p| p == Path::new("/app/libary/bin"))
            .unwrap();
        assert!(root < nested);
    }

    #[test]
    fn slice_command_defaults_to_copy() {
        let cmd = slice_command(
            Path::new("ffmpeg"),
            2,
            Path::new(r"D:\video\a.mp4"),
            Path::new("web/media/abc"),
            false,
            None,
        );
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(args.windows(2).any(|w| w == ["-hls_time", "6"]));
        assert!(args.iter().any(|a| a.ends_with("index.m3u8")));
        assert!(args.iter().any(|a| a.contains("seg-%05d.ts")));
        assert!(!args.windows(2).any(|w| w[0] == "-vf"));
    }

    #[test]
    fn slice_command_can_transcode() {
        let cmd = slice_command(
            Path::new("ffmpeg"),
            2,
            Path::new("a.mp4"),
            Path::new("out"),
            true,
            None,
        );
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(args.windows(2).any(|w| w == ["-threads", "2"]));
        assert!(!args.windows(2).any(|w| w == ["-c", "copy"]));
    }

    #[test]
    fn slice_command_scales_only_when_transcoding() {
        let scaled = slice_command(
            Path::new("ffmpeg"),
            1,
            Path::new("a.mp4"),
            Path::new("out"),
            true,
            Some(720),
        );
        let args = args_of(&scaled);
        assert!(args.windows(2).any(|w| w == ["-vf", "scale=-2:720"]));

        // 流拷贝不应出现缩放滤镜，否则会隐含转码。
        let copied = slice_command(
            Path::new("ffmpeg"),
            1,
            Path::new("a.mp4"),
            Path::new("out"),
            false,
            Some(720),
        );
        let args = args_of(&copied);
        assert!(!args.iter().any(|a| a == "-vf"));
    }

    #[test]
    fn rtmp_listen_uses_server_mode_and_live_hls() {
        let cmd = rtmp_listen_command(
            Path::new("ffmpeg"),
            "127.0.0.1",
            1935,
            "live",
            "cam",
            Path::new("web/live/live/cam"),
        );
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["-listen", "1"]));
        assert!(args.iter().any(|a| a == "rtmp://127.0.0.1:1935/live/cam"));
        assert!(args.windows(2).any(|w| w == ["-hls_list_size", "6"]));
        assert!(args.iter().any(|a| a.contains("delete_segments")));
    }

    #[test]
    fn pull_adds_tcp_for_rtsp() {
        let cmd = pull_command(Path::new("ffmpeg"), "rtsp://cam/stream", Path::new("out"));
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["-rtsp_transport", "tcp"]));
        assert!(args.windows(2).any(|w| w == ["-rw_timeout", "15000000"]));
    }

    #[test]
    fn pull_adds_reconnect_for_http() {
        let cmd = pull_command(Path::new("ffmpeg"), "https://cdn/a.mp4", Path::new("out"));
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["-reconnect", "1"]));
        assert!(args.windows(2).any(|w| w == ["-reconnect_delay_max", "5"]));
        assert!(args.windows(2).any(|w| w == ["-rw_timeout", "15000000"]));
    }

    #[test]
    fn progress_lines() {
        assert_eq!(
            progress_percent("out_time_us=5000000", 10_000_000),
            Some(50.0)
        );
        assert_eq!(
            progress_percent("out_time_ms=5000000", 10_000_000),
            Some(50.0)
        );
        assert_eq!(
            progress_percent("out_time=00:00:05.000000", 10_000_000),
            Some(50.0)
        );
        assert_eq!(progress_percent("progress=continue", 10_000_000), None);
        assert_eq!(progress_percent("out_time_us=5000000", 0), None);
    }
}
