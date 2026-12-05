//! videoplay_plugin 的路由与业务响应。
//!
//! FFI 入口在 `crate::player::ffi`，组件在 `crate::utils`。
//! 插件职责：
//! - 解析播放源、下发播放描述；
//! - 本地文件异步切片为 HLS（ffmpeg 子进程，产物写入 cyctron 静态根）；
//! - RTMP 推流接收 / RTSP·RTMP 拉流，输出 HLS，由 cyctron 静态托管。
//!
//! 接口契约见 `docs/plugin-api.md`。

use crate::utils::config::Config;
use crate::utils::jobs::{self, JobError, MediaRequest};
use crate::utils::source::{Source, classify_with_root, guess_mime, is_safe_site_path};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::OnceLock;

const ABI: &str = "v1";
const NAME: &str = "videoplay_plugin";

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub(crate) fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(Config::detect)
}

// ---------------------------------------------------------------------------
// 响应信封
// ---------------------------------------------------------------------------

fn ok_envelope(method: &str, interface: &str, data: Value) -> Value {
    json!({
        "ok": true,
        "method": method,
        "interface": interface,
        "data": data,
    })
}

fn err_envelope(method: &str, interface: &str, code: &str, message: &str) -> Value {
    json!({
        "ok": false,
        "method": method,
        "interface": interface,
        "error": code,
        "message": message,
    })
}

fn job_error_envelope(method: &str, interface: &str, err: JobError) -> Value {
    err_envelope(method, interface, err.code, &err.message)
}

/// 解析 `max_height`：缺省/0 表示不限制，否则必须在 144..=4320 之间。
fn parse_max_height(input: &Value) -> Result<Option<u32>, &'static str> {
    match input.get("max_height") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(0) => Ok(None),
            Some(height) if (144..=4320).contains(&height) => Ok(Some(height as u32)),
            _ => Err("max_height 必须是 0 或 144..=4320 的整数"),
        },
    }
}

// ---------------------------------------------------------------------------
// 接口实现
// ---------------------------------------------------------------------------

fn health_payload(cfg: &Config, method: &str) -> Value {
    let ffmpeg = cfg.ffmpeg.as_ref().map(|p| p.to_string_lossy().to_string());
    let ffprobe = cfg
        .ffprobe
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());

    let mut missing = Vec::new();
    if ffmpeg.is_none() {
        missing.push("ffmpeg");
    }
    if ffprobe.is_none() {
        missing.push("ffprobe");
    }

    // ffmpeg_sidecar 提供 x86_64 与 Linux arm64（macOS 为 universal2）；
    // 命中包内 sidecar 但架构不匹配时给出可读警告（issue 018）。
    let mut warnings = Vec::new();
    let arch = std::env::consts::ARCH;
    let bundled = cfg
        .ffmpeg
        .as_ref()
        .is_some_and(|path| path.to_string_lossy().contains("libary"));
    let bundled_arch_supported = arch == "x86_64"
        || (cfg!(target_os = "linux") && arch == "aarch64")
        || (cfg!(target_os = "macos") && arch == "aarch64");
    if bundled && !bundled_arch_supported {
        warnings.push(format!(
            "当前 ffmpeg_sidecar 不提供 {} 架构的产物；请改用匹配架构的 ffmpeg",
            arch
        ));
    }

    ok_envelope(
        method,
        "health",
        json!({
            "name": NAME,
            "version": version(),
            "abi": ABI,
            "arch": std::env::consts::ARCH,
            "interfaces": [
                "health", "play", "prepare", "task", "stop", "info",
                "media_start", "media_status", "media_stop", "media_list"
            ],
            "capabilities": {
                "hls": true,
                "mp4": true,
                "remote_url": true,
                "local_file_slicing": cfg.has_ffmpeg(),
                "rtmp_ingest": cfg.has_ffmpeg(),
                "rtsp_pull": cfg.has_ffmpeg(),
                "http_flv": false,
                "webrtc": false,
                "ffmpeg": ffmpeg.is_some(),
            },
            "missing": missing,
            "warnings": warnings,
            "hint": if missing.is_empty() {
                Value::Null
            } else {
                json!("缺少 ffmpeg/ffprobe：执行 dytes install sys videoplay_plugin 会自动安装 ffmpeg_sidecar，或设置 VIDEOPLAY_FFMPEG / VIDEOPLAY_FFPROBE")
            },
            "config": {
                "web_root": cfg.web_root.to_string_lossy(),
                "ffmpeg": ffmpeg,
                "ffprobe": ffprobe,
                "rtmp_bind": cfg.bind,
                "rtmp_port": cfg.port,
                "max_jobs": cfg.max_jobs,
                "ffmpeg_threads": cfg.ffmpeg_threads,
                "cpu_cores": std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(0),
                "transcode_max_height": cfg.transcode_max_height,
            },
        }),
    )
}

fn info_payload(method: &str) -> Value {
    ok_envelope(
        method,
        "info",
        json!({
            "name": NAME,
            "version": version(),
            "abi": ABI,
            "endpoint": "/videoplay_plugin",
            "docs": ["docs/plugin-api.md", "docs/streaming.md"],
            "planned": ["http_flv", "webrtc"],
            "notes": "本地文件与 RTMP 推流都由插件管理 ffmpeg 子进程，HLS 产物写入 cyctron 静态根；不使用 nginx/SRS。",
        }),
    )
}

fn play_payload(cfg: &Config, method: &str, input: &Value) -> Value {
    let src = match input.get("src").and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => s.trim(),
        Some(_) => return err_envelope(method, "play", "missing_src", "src 不能为空"),
        None => return err_envelope(method, "play", "missing_src", "缺少 src 参数"),
    };

    let (guessed_mime, kind) = guess_mime(src);
    let mime = input
        .get("mime")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(guessed_mime);

    let mut data = match classify_with_root(src, &cfg.web_root) {
        Source::Remote => json!({
            "src": src,
            "url": src,
            "mime": mime,
            "kind": kind,
            "player": "videojs",
            "state": "ready",
            "sliced": false,
            "requires_local_path": true,
        }),
        Source::Site(url) => {
            if !is_safe_site_path(&url) {
                return err_envelope(method, "play", "invalid_src", "站内路径不允许包含 ..");
            }
            json!({
                "src": src,
                "url": url,
                "mime": mime,
                "kind": kind,
                "player": "videojs",
                "state": "ready",
                "sliced": false,
                "requires_local_path": true,
            })
        }
        Source::Local(path) => {
            let local = Path::new(&path);
            if !local.is_file() {
                return err_envelope(
                    method,
                    "play",
                    "file_not_found",
                    &format!("本地文件不存在: {path}"),
                );
            }

            let transcode = input
                .get("transcode")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let max_height = match parse_max_height(input) {
                Ok(value) => value.or(cfg.transcode_max_height),
                Err(message) => {
                    return err_envelope(method, "play", "invalid_max_height", message);
                }
            };

            match jobs::ensure_slice(cfg, local, false, transcode, max_height) {
                Ok(task) => {
                    let view = task.view();
                    if view["state"] == json!("done") {
                        json!({
                            "src": src,
                            "url": view["url"],
                            "mime": "application/x-mpegURL",
                            "kind": "hls",
                            "player": "videojs",
                            "state": "ready",
                            "sliced": true,
                            "requires_local_path": false,
                            "cache_key": view["cache_key"],
                            "message": view["message"],
                        })
                    } else {
                        json!({
                            "src": src,
                            "url": Value::Null,
                            "mime": "application/x-mpegURL",
                            "kind": "hls",
                            "player": "videojs",
                            "state": "preparing",
                            "sliced": false,
                            "requires_local_path": false,
                            "task": view["id"],
                            "progress": view["progress"],
                            "cache_key": view["cache_key"],
                            "message": view["message"],
                        })
                    }
                }
                Err(err) => return job_error_envelope(method, "play", err),
            }
        }
    };

    if let Some(poster) = input.get("poster").and_then(Value::as_str) {
        if !poster.trim().is_empty() {
            data["poster"] = json!(poster.trim());
        }
    }

    ok_envelope(method, "play", data)
}

fn prepare_payload(cfg: &Config, method: &str, input: &Value) -> Value {
    let src = input
        .get("path")
        .or_else(|| input.get("src"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let src = match src {
        Some(s) => s,
        None => return err_envelope(method, "prepare", "missing_path", "需要 path 或 src"),
    };

    let path = match classify_with_root(src, &cfg.web_root) {
        Source::Local(path) => path,
        _ => {
            return err_envelope(
                method,
                "prepare",
                "invalid_path",
                "prepare 只接受本地绝对文件路径",
            );
        }
    };

    let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
    let transcode = input
        .get("transcode")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let max_height = match parse_max_height(input) {
        Ok(value) => value.or(cfg.transcode_max_height),
        Err(message) => {
            return err_envelope(method, "prepare", "invalid_max_height", message);
        }
    };

    match jobs::ensure_slice(cfg, Path::new(&path), force, transcode, max_height) {
        Ok(task) => {
            let view = task.view();
            let done = view["state"] == json!("done");
            ok_envelope(
                method,
                "prepare",
                json!({
                    "task": if done { Value::Null } else { view["id"].clone() },
                    "state": view["state"],
                    "progress": view["progress"],
                    "message": view["message"],
                    "url": view["url"],
                    "url_when_ready": Config::media_url(view["cache_key"].as_str().unwrap_or_default()),
                    "cache_key": view["cache_key"],
                }),
            )
        }
        Err(err) => job_error_envelope(method, "prepare", err),
    }
}

fn task_payload(method: &str, input: &Value) -> Value {
    let id = input
        .get("id")
        .or_else(|| input.get("task"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let id = match id {
        Some(id) => id,
        None => return err_envelope(method, "task", "missing_id", "需要任务 id"),
    };

    match jobs::task_view(id) {
        Some(view) => ok_envelope(method, "task", view),
        None => err_envelope(
            method,
            "task",
            "task_not_found",
            &format!("任务不存在: {id}"),
        ),
    }
}

fn stop_payload(method: &str, input: &Value) -> Value {
    let id = input
        .get("id")
        .or_else(|| input.get("task"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let id = match id {
        Some(id) => id,
        None => return err_envelope(method, "stop", "missing_id", "需要任务 id"),
    };

    match jobs::stop_task(id) {
        Ok(view) => ok_envelope(method, "stop", view),
        Err(err) => job_error_envelope(method, "stop", err),
    }
}

fn media_start_payload(cfg: &Config, method: &str, input: &Value) -> Value {
    let stream = input
        .get("stream")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let stream = match stream {
        Some(stream) => stream.to_string(),
        None => return err_envelope(method, "media_start", "missing_stream", "需要 stream 名称"),
    };

    let app = input
        .get("app")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("live")
        .to_string();

    let port = input
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok());

    let mode = input
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("push")
        .to_string();

    let src = input
        .get("src")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let request = MediaRequest {
        app,
        stream,
        port,
        mode,
        src,
    };

    match jobs::start_media(cfg, request) {
        Ok(view) => ok_envelope(method, "media_start", view),
        Err(err) => job_error_envelope(method, "media_start", err),
    }
}

fn media_status_payload(method: &str, input: &Value) -> Value {
    let spec = input
        .get("id")
        .or_else(|| input.get("stream"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let spec = match spec {
        Some(spec) => spec,
        None => return err_envelope(method, "media_status", "missing_id", "需要 id 或 stream"),
    };

    match jobs::media_view(spec) {
        Some(view) => ok_envelope(method, "media_status", view),
        None => err_envelope(
            method,
            "media_status",
            "media_not_found",
            &format!("媒体会话不存在: {spec}"),
        ),
    }
}

fn media_stop_payload(method: &str, input: &Value) -> Value {
    let spec = input
        .get("id")
        .or_else(|| input.get("stream"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let spec = match spec {
        Some(spec) => spec,
        None => return err_envelope(method, "media_stop", "missing_id", "需要 id 或 stream"),
    };

    match jobs::stop_media(spec) {
        Ok(view) => ok_envelope(method, "media_stop", view),
        Err(err) => job_error_envelope(method, "media_stop", err),
    }
}

fn media_list_payload(method: &str) -> Value {
    ok_envelope(
        method,
        "media_list",
        json!({ "sessions": jobs::media_list() }),
    )
}

pub(crate) fn route(cfg: &Config, interface: &str, method: &str, input: &Value) -> Value {
    match interface {
        "health" => health_payload(cfg, method),
        "info" => info_payload(method),
        "play" => play_payload(cfg, method, input),
        "prepare" => prepare_payload(cfg, method, input),
        "task" => task_payload(method, input),
        "stop" => stop_payload(method, input),
        "media_start" => media_start_payload(cfg, method, input),
        "media_status" => media_status_payload(method, input),
        "media_stop" => media_stop_payload(method, input),
        "media_list" => media_list_payload(method),
        _ => err_envelope(method, interface, "unknown_interface", "未知接口"),
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_cfg(root: PathBuf) -> Config {
        Config {
            web_root: root,
            ffmpeg: None,
            ffprobe: None,
            bind: "127.0.0.1".into(),
            port: 1935,
            max_jobs: 2,
            ffmpeg_threads: 2,
            transcode_max_height: None,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "videoplay-lib-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn play_missing_local_file_returns_file_not_found() {
        let dir = temp_dir("missing");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(
            &cfg,
            "POST",
            &json!({"src": "/home/ubuntu/definitely-missing.mp4"}),
        );
        assert_eq!(resp["ok"], json!(false));
        assert_eq!(resp["error"], json!("file_not_found"));
    }

    #[test]
    fn play_remote_url() {
        let dir = temp_dir("remote");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(
            &cfg,
            "POST",
            &json!({"src": "https://cdn/a.m3u8", "poster": "p.jpg"}),
        );
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["url"], json!("https://cdn/a.m3u8"));
        assert_eq!(resp["data"]["kind"], json!("hls"));
        assert_eq!(resp["data"]["mime"], json!("application/x-mpegURL"));
        assert_eq!(resp["data"]["poster"], json!("p.jpg"));
        assert_eq!(resp["data"]["state"], json!("ready"));
        assert_eq!(resp["data"]["sliced"], json!(false));
        assert_eq!(resp["data"]["requires_local_path"], json!(true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_mime_override() {
        let dir = temp_dir("mime");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(
            &cfg,
            "POST",
            &json!({"src": "https://cdn/a", "mime": "video/mp4"}),
        );
        assert_eq!(resp["data"]["mime"], json!("video/mp4"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_missing_src() {
        let dir = temp_dir("missing");
        let cfg = test_cfg(dir.clone());
        assert_eq!(
            play_payload(&cfg, "POST", &json!({}))["error"],
            json!("missing_src")
        );
        assert_eq!(
            play_payload(&cfg, "POST", &json!({"src": "  "}))["error"],
            json!("missing_src")
        );
        assert_eq!(
            play_payload(&cfg, "POST", &Value::Null)["error"],
            json!("missing_src")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_rejects_invalid_max_height() {
        let dir = temp_dir("maxheight");
        let cfg = test_cfg(dir.clone());
        let input = dir.join("movie.mp4");
        fs::write(&input, b"fake video bytes").unwrap();

        for bad in [json!(100), json!(5000), json!("720"), json!(-1)] {
            let resp = play_payload(
                &cfg,
                "POST",
                &json!({"src": input.display().to_string(), "max_height": bad}),
            );
            assert_eq!(resp["error"], json!("invalid_max_height"), "bad={bad}");
        }

        // 0 与缺省等价：表示不限制。
        let resp = prepare_payload(
            &cfg,
            "POST",
            &json!({"path": input.display().to_string(), "max_height": 0}),
        );
        // 没有 ffmpeg 时仍会走 ffmpeg_not_found，说明参数校验已通过。
        assert_eq!(resp["error"], json!("ffmpeg_not_found"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_site_path() {
        let dir = temp_dir("site");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(&cfg, "POST", &json!({"src": "assets/demo.mp4"}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["url"], json!("/assets/demo.mp4"));
        assert_eq!(resp["data"]["kind"], json!("mp4"));
        assert_eq!(resp["data"]["sliced"], json!(false));
        assert_eq!(resp["data"]["requires_local_path"], json!(true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_rejects_site_traversal() {
        let dir = temp_dir("traversal");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(&cfg, "POST", &json!({"src": "assets/../../secret.mp4"}));
        assert_eq!(resp["ok"], json!(false));
        assert_eq!(resp["error"], json!("invalid_src"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_missing_local_file() {
        let dir = temp_dir("localfile");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(
            &cfg,
            "POST",
            &json!({"src": r"Z:\definitely\missing\a.mp4"}),
        );
        assert_eq!(resp["ok"], json!(false));
        assert_eq!(resp["error"], json!("file_not_found"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_hits_completed_slice_cache() {
        let dir = temp_dir("cache");
        let web = dir.join("web");
        let cfg = test_cfg(web.clone());

        let input = dir.join("movie.mp4");
        fs::write(&input, b"fake video bytes").unwrap();
        let key = jobs::cache_key_for(&input, false, None).unwrap();

        let media = web.join("media").join(&key);
        fs::create_dir_all(&media).unwrap();
        fs::write(
            media.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:6.0,\nseg-00000.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        fs::write(media.join("seg-00000.ts"), b"segment").unwrap();

        let resp = play_payload(&cfg, "POST", &json!({"src": input.display().to_string()}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["state"], json!("ready"));
        assert_eq!(resp["data"]["sliced"], json!(true));
        assert_eq!(resp["data"]["requires_local_path"], json!(false));
        assert_eq!(
            resp["data"]["url"],
            json!(format!("/media/{key}/index.m3u8"))
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prepare_hits_completed_slice_cache() {
        let dir = temp_dir("prepare-cache");
        let web = dir.join("web");
        let cfg = test_cfg(web.clone());

        let input = dir.join("movie.mp4");
        fs::write(&input, b"fake video bytes").unwrap();
        let key = jobs::cache_key_for(&input, false, None).unwrap();

        let media = web.join("media").join(&key);
        fs::create_dir_all(&media).unwrap();
        fs::write(
            media.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:6.0,\nseg-00000.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        fs::write(media.join("seg-00000.ts"), b"segment").unwrap();

        let resp = prepare_payload(&cfg, "POST", &json!({"path": input.display().to_string()}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["state"], json!("done"));
        assert_eq!(resp["data"]["task"], Value::Null);
        assert_eq!(
            resp["data"]["url"],
            json!(format!("/media/{key}/index.m3u8"))
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn play_local_without_ffmpeg_starts_nothing() {
        let dir = temp_dir("noffmpeg");
        let cfg = test_cfg(dir.join("web"));
        let input = dir.join("movie.mp4");
        fs::write(&input, b"fake video bytes").unwrap();

        let resp = play_payload(&cfg, "POST", &json!({"src": input.display().to_string()}));
        assert_eq!(resp["ok"], json!(false));
        assert_eq!(resp["error"], json!("ffmpeg_not_found"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn prepare_only_accepts_local_paths() {
        let dir = temp_dir("prepare");
        let cfg = test_cfg(dir.clone());

        let resp = prepare_payload(&cfg, "POST", &json!({"path": "https://cdn/a.mp4"}));
        assert_eq!(resp["error"], json!("invalid_path"));

        let resp = prepare_payload(&cfg, "POST", &json!({}));
        assert_eq!(resp["error"], json!("missing_path"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn task_requires_id() {
        let resp = task_payload("POST", &json!({}));
        assert_eq!(resp["error"], json!("missing_id"));
        let resp = task_payload("POST", &json!({"id": "nope"}));
        assert_eq!(resp["error"], json!("task_not_found"));
    }

    #[test]
    fn media_start_validation() {
        let dir = temp_dir("media");
        let cfg = test_cfg(dir.clone());

        let resp = media_start_payload(&cfg, "POST", &json!({}));
        assert_eq!(resp["error"], json!("missing_stream"));

        let resp = media_start_payload(&cfg, "POST", &json!({"stream": "../x"}));
        assert_eq!(resp["error"], json!("invalid_stream"));

        let resp = media_start_payload(&cfg, "POST", &json!({"stream": "cam"}));
        assert_eq!(resp["error"], json!("ffmpeg_not_found"));

        let resp = media_start_payload(&cfg, "POST", &json!({"stream": "cam", "mode": "pull"}));
        assert_eq!(resp["error"], json!("missing_src"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn media_list_is_empty_initially() {
        let resp = media_list_payload("POST");
        assert_eq!(resp["ok"], json!(true));
        assert!(resp["data"]["sessions"].is_array());
    }

    #[test]
    fn health_and_info() {
        let dir = temp_dir("health");
        let cfg = test_cfg(dir.clone());
        let health = health_payload(&cfg, "POST");
        assert_eq!(health["data"]["abi"], json!("v1"));
        assert_eq!(
            health["data"]["capabilities"]["local_file_slicing"],
            json!(false)
        );
        assert!(
            health["data"]["interfaces"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "media_start")
        );
        assert_eq!(health["data"]["missing"], json!(["ffmpeg", "ffprobe"]));
        assert_eq!(health["data"]["config"]["max_jobs"], json!(2));
        assert_eq!(health["data"]["config"]["ffmpeg_threads"], json!(2));
        assert!(
            health["data"]["config"]["cpu_cores"]
                .as_u64()
                .is_some_and(|cores| cores >= 1)
        );
        assert_eq!(
            health["data"]["config"]["transcode_max_height"],
            Value::Null
        );

        let info = info_payload("GET");
        assert_eq!(info["method"], json!("GET"));
        assert_eq!(info["data"]["endpoint"], json!("/videoplay_plugin"));
        let _ = fs::remove_dir_all(dir);
    }
}
