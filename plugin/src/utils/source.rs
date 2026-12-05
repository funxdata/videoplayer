//! 播放源分类与 MIME 推断。

use std::path::Path;

#[derive(Debug, PartialEq)]
pub enum Source {
    /// http(s)/rtmp/rtsp 等由播放器或媒体内核直接处理。
    Remote,
    /// 站内相对路径，规范化为以 `/` 开头的 URL。
    Site(String),
    /// 本地绝对文件路径。
    Local(String),
}

pub fn classify(src: &str) -> Source {
    let lower = src.to_ascii_lowercase();
    if ["http://", "https://", "rtmp://", "rtsp://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Source::Remote;
    }
    if lower.starts_with("file://") || is_windows_abs(src) {
        return Source::Local(normalize_local(src));
    }
    // Unix 绝对路径与站内 URL 都以 `/` 开头；只有磁盘上真实存在的文件才算本地文件。
    if cfg!(unix) && src.starts_with('/') && Path::new(src).is_file() {
        return Source::Local(src.to_string());
    }
    Source::Site(normalize_site(src))
}

/// 结合 cyctron web root 分类播放源。
///
/// `classify` 无法区分「站内 URL」和「不存在的本地绝对路径」（两者都以 `/` 开头）。
/// 这里用文件是否存在来区分：
/// - 磁盘上存在 → Local；
/// - web root 下存在 → Site；
/// - `/media/`、`/live/`、`/pre/` 等运行时前缀 → Site；
/// - 其余 Unix 绝对路径 → Local，由 `play` 返回 `file_not_found`。
pub fn classify_with_root(src: &str, web_root: &Path) -> Source {
    let lower = src.to_ascii_lowercase();
    if ["http://", "https://", "rtmp://", "rtsp://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Source::Remote;
    }
    if lower.starts_with("file://") || is_windows_abs(src) {
        return Source::Local(normalize_local(src));
    }
    if cfg!(unix) && src.starts_with('/') {
        if Path::new(src).is_file() {
            return Source::Local(src.to_string());
        }
        let rel = src.trim_start_matches('/');
        if !rel.is_empty() && web_root.join(rel).is_file() {
            return Source::Site(normalize_site(src));
        }
        const DYNAMIC_PREFIXES: &[&str] = &["/media/", "/live/", "/pre/"];
        if DYNAMIC_PREFIXES.iter().any(|prefix| src.starts_with(prefix)) {
            return Source::Site(normalize_site(src));
        }
        return Source::Local(src.to_string());
    }
    Source::Site(normalize_site(src))
}

fn is_windows_abs(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn normalize_local(src: &str) -> String {
    match src.strip_prefix("file://") {
        Some(rest) => {
            // file:///D:/a.mp4 → /D:/a.mp4 → D:/a.mp4；Linux 的 /tmp/a 保持不变。
            let rest = rest
                .strip_prefix('/')
                .filter(|r| is_windows_abs(r))
                .unwrap_or(rest);
            rest.to_string()
        }
        None => src.to_string(),
    }
}

fn normalize_site(src: &str) -> String {
    if src.starts_with('/') {
        src.to_string()
    } else {
        format!("/{src}")
    }
}

pub fn guess_mime(src: &str) -> (&'static str, &'static str) {
    let path = src.split(['?', '#']).next().unwrap_or(src);
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = file
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "m3u8" => ("application/x-mpegURL", "hls"),
        "mp4" | "m4v" => ("video/mp4", "mp4"),
        "webm" => ("video/webm", "webm"),
        "ogv" | "ogg" => ("video/ogg", "ogg"),
        "flv" => ("video/x-flv", "flv"),
        "ts" => ("video/mp2t", "ts"),
        _ => ("application/octet-stream", "unknown"),
    }
}

/// 站内路径不允许越界。
pub fn is_safe_site_path(url: &str) -> bool {
    !url.split(['/', '\\']).any(|segment| segment == "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_remote_urls() {
        assert_eq!(classify("https://a/b.m3u8"), Source::Remote);
        assert_eq!(classify("HTTP://a/b.mp4"), Source::Remote);
        assert_eq!(classify("rtmp://host/app/stream"), Source::Remote);
        assert_eq!(classify("rtsp://host/stream"), Source::Remote);
    }

    #[test]
    fn classify_site_paths() {
        assert_eq!(
            classify("assets/a.mp4"),
            Source::Site("/assets/a.mp4".into())
        );
        assert_eq!(
            classify("/assets/a.mp4"),
            Source::Site("/assets/a.mp4".into())
        );
        assert_eq!(
            classify("media/a.m3u8"),
            Source::Site("/media/a.m3u8".into())
        );
    }

    #[test]
    fn classify_local_paths() {
        assert_eq!(
            classify(r"D:\video\a.mp4"),
            Source::Local(r"D:\video\a.mp4".into())
        );
        assert_eq!(
            classify("file:///D:/video/a.mp4"),
            Source::Local("D:/video/a.mp4".into())
        );
        assert_eq!(
            classify("file:///tmp/a.mp4"),
            Source::Local("/tmp/a.mp4".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn classify_existing_unix_absolute_file() {
        let path = std::env::temp_dir().join(format!("videoplay-src-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let src = path.to_string_lossy().to_string();
        assert_eq!(classify(&src), Source::Local(src.clone()));
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn classify_with_root_distinguishes_local_and_site() {
        let root = std::env::temp_dir().join(format!(
            "videoplay-site-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("media/demo")).unwrap();
        std::fs::write(root.join("media/demo/index.m3u8"), b"#EXTM3U").unwrap();

        // web root 下存在的站内文件 → Site。
        assert_eq!(
            classify_with_root("/media/demo/index.m3u8", &root),
            Source::Site("/media/demo/index.m3u8".into())
        );
        // 不存在的本地绝对路径 → Local，交给 play 返回 file_not_found。
        assert_eq!(
            classify_with_root("/home/ubuntu/definitely-missing.mp4", &root),
            Source::Local("/home/ubuntu/definitely-missing.mp4".into())
        );
        // 运行时生成的站内前缀即使尚未落盘，仍按 Site 处理。
        assert_eq!(
            classify_with_root("/media/not-yet/index.m3u8", &root),
            Source::Site("/media/not-yet/index.m3u8".into())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mime_by_extension() {
        assert_eq!(guess_mime("a.m3u8"), ("application/x-mpegURL", "hls"));
        assert_eq!(guess_mime("a.MP4?x=1"), ("video/mp4", "mp4"));
        assert_eq!(guess_mime("/p/a.webm#t=1"), ("video/webm", "webm"));
        assert_eq!(guess_mime("a.bin"), ("application/octet-stream", "unknown"));
    }

    #[test]
    fn site_path_traversal() {
        assert!(is_safe_site_path("/assets/a.mp4"));
        assert!(!is_safe_site_path("/assets/../../etc/passwd"));
        assert!(!is_safe_site_path("..\\a.mp4"));
    }
}
