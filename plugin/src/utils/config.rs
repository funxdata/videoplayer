//! 插件运行配置。
//!
//! 所有路径都基于 cyctron 的工作目录解析；不做任何目录创建以外的副作用。
//! 可用环境变量覆盖：
//!
//! | 变量 | 作用 | 默认 |
//! | --- | --- | --- |
//! | `VIDEOPLAY_WEB_ROOT` / `CYCTRON_WEB_ROOT` | cyctron 静态根目录 | `<cwd>/web` |
//! | `VIDEOPLAY_FFMPEG` | ffmpeg 可执行文件 | 自动探测 |
//! | `VIDEOPLAY_FFPROBE` | ffprobe 可执行文件 | 自动探测 |
//! | `VIDEOPLAY_RTMP_BIND` | RTMP 监听地址 | `127.0.0.1` |
//! | `VIDEOPLAY_RTMP_PORT` | RTMP 监听端口 | `1935` |
//! | `VIDEOPLAY_MAX_JOBS` | 同时运行的切片任务数 | `min(2, CPU 核数)` |
//! | `VIDEOPLAY_FFMPEG_THREADS` | 转码时 ffmpeg 编码线程数 | `min(2, CPU 核数)` |

use crate::utils::ffmpeg;
use std::env;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    /// cyctron 的静态根目录，HLS 产物写在这里，再由 cyctron 以 URL 托管。
    pub web_root: PathBuf,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    /// RTMP 监听地址；默认只监听本机。
    pub bind: String,
    /// RTMP 默认端口。
    pub port: u16,
    /// 同时运行的本地切片任务上限；低端机建议设为 1。
    pub max_jobs: usize,
    /// 转码时传给 ffmpeg 的编码线程数；流拷贝不受影响。
    pub ffmpeg_threads: usize,
}

impl Config {
    pub fn detect() -> Self {
        let web_root = env_path("VIDEOPLAY_WEB_ROOT")
            .or_else(|| env_path("CYCTRON_WEB_ROOT"))
            .unwrap_or_else(default_web_root);

        let ffmpeg = resolve_tool("VIDEOPLAY_FFMPEG", "ffmpeg");
        let ffprobe = resolve_tool("VIDEOPLAY_FFPROBE", "ffprobe");

        let bind = env::var("VIDEOPLAY_RTMP_BIND")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "127.0.0.1".to_string());

        let port = env::var("VIDEOPLAY_RTMP_PORT")
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|p| *p != 0)
            .unwrap_or(1935);

        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let default_parallel = cores.clamp(1, 2);
        let max_jobs = env_usize("VIDEOPLAY_MAX_JOBS")
            .unwrap_or(default_parallel)
            .clamp(1, 16);
        let ffmpeg_threads = env_usize("VIDEOPLAY_FFMPEG_THREADS")
            .unwrap_or(default_parallel)
            .clamp(1, 16);

        Self {
            web_root,
            ffmpeg,
            ffprobe,
            bind,
            port,
            max_jobs,
            ffmpeg_threads,
        }
    }

    /// 本地文件切片的输出目录：`<web_root>/media/<key>/`。
    pub fn media_dir(&self, key: &str) -> PathBuf {
        self.web_root.join("media").join(key)
    }

    /// 直播/推流的输出目录：`<web_root>/live/<app>/<stream>/`。
    pub fn live_dir(&self, app: &str, stream: &str) -> PathBuf {
        self.web_root.join("live").join(app).join(stream)
    }

    pub fn media_url(key: &str) -> String {
        format!("/media/{key}/index.m3u8")
    }

    pub fn live_url(app: &str, stream: &str) -> String {
        format!("/live/{app}/{stream}/index.m3u8")
    }

    /// 对外展示的 RTMP 推流地址；绑定 `0.0.0.0` 时给出回环地址。
    pub fn rtmp_publish_url(&self, app: &str, stream: &str, port: u16) -> String {
        let host = match self.bind.as_str() {
            "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
            other => other,
        };
        format!("rtmp://{host}:{port}/{app}/{stream}")
    }

    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg.is_some()
    }
}

/// 解析工具路径：环境变量优先，其次按目录/ PATH 探测。
///
/// 环境变量一旦设置，就必须是真实可执行文件（或能在搜索目录里找到的名字），
/// 不做“找不到就悄悄回退到系统 PATH”的处理，避免掩盖配置错误（issue 012）。
fn resolve_tool(env_name: &str, tool: &str) -> Option<PathBuf> {
    if let Some(path) = env_path(env_name) {
        if path.is_file() {
            ffmpeg::ensure_executable(&path);
            return Some(path);
        }
        if path.components().count() == 1 {
            if let Some(found) = ffmpeg::find_tool(path.to_string_lossy().as_ref()) {
                return Some(found);
            }
        }
        return None;
    }
    ffmpeg::find_tool(tool)
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn env_usize(name: &str) -> Option<usize> {
    env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
}

fn default_web_root() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if cwd.join("web").is_dir() {
        cwd.join("web")
    } else if cwd.file_name().is_some_and(|name| name == "web") {
        cwd
    } else {
        cwd.join("web")
    }
}

/// 文件名/流名白名单：只允许字母、数字、下划线和短横线。
pub fn is_safe_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        assert!(is_safe_name("demo"));
        assert!(is_safe_name("cam-01_A"));
        assert!(!is_safe_name(""));
        assert!(!is_safe_name("../demo"));
        assert!(!is_safe_name("a/b"));
        assert!(!is_safe_name(&"x".repeat(65)));
    }

    #[test]
    fn urls() {
        let cfg = Config {
            web_root: PathBuf::from("web"),
            ffmpeg: None,
            ffprobe: None,
            bind: "0.0.0.0".into(),
            port: 1935,
            max_jobs: 2,
            ffmpeg_threads: 2,
        };
        assert_eq!(Config::media_url("abc"), "/media/abc/index.m3u8");
        assert_eq!(Config::live_url("live", "cam"), "/live/live/cam/index.m3u8");
        assert_eq!(
            cfg.rtmp_publish_url("live", "cam", 1935),
            "rtmp://127.0.0.1:1935/live/cam"
        );
        assert_eq!(cfg.media_dir("abc"), PathBuf::from("web/media/abc"));
        assert_eq!(
            cfg.live_dir("live", "cam"),
            PathBuf::from("web/live/live/cam")
        );
    }
}
