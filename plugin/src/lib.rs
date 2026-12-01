//! videoplay_plugin — cyctron libary v2 插件。
//!
//! cyctron 将 `POST /videoplay_plugin` + `FFI-Symbol: play` 映射到本库导出的
//! `post_play_v2`，并按下面的 C ABI 调用：
//!
//! ```c
//! int fn(const char *json_in, size_t json_in_len,
//!        char *json_out, size_t json_out_cap, size_t *json_out_len);
//! ```
//!
//! 返回值：0 成功；-1001 输出不足（写入所需长度）；其他负值由宿主映射为 404。
//!
//! 插件职责：
//! - 解析播放源、下发播放描述；
//! - 本地文件异步切片为 HLS（ffmpeg 子进程，产物写入 cyctron 静态根）；
//! - RTMP 推流接收 / RTSP·RTMP 拉流，输出 HLS，由 cyctron 静态托管。
//!
//! 接口契约见 `docs/plugin-api.md`。

mod config;
mod ffmpeg;
mod jobs;
mod source;

use crate::config::Config;
use crate::jobs::{JobError, MediaRequest};
use crate::source::{Source, classify, guess_mime, is_safe_site_path};
use serde_json::{Value, json};
use std::ffi::c_char;
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;

/// cyctron 约定的输出不足错误码。
const ENOSPC: i32 = -1001;
const ABI: &str = "v2";
const NAME: &str = "videoplay_plugin";

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn config() -> &'static Config {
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

// ---------------------------------------------------------------------------
// 接口实现
// ---------------------------------------------------------------------------

fn health_payload(cfg: &Config, method: &str) -> Value {
    let ffmpeg = cfg.ffmpeg.as_ref().map(|p| p.to_string_lossy().to_string());
    let ffprobe = cfg
        .ffprobe
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());

    ok_envelope(
        method,
        "health",
        json!({
            "name": NAME,
            "version": version(),
            "abi": ABI,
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
            "config": {
                "web_root": cfg.web_root.to_string_lossy(),
                "ffmpeg": ffmpeg,
                "ffprobe": ffprobe,
                "rtmp_bind": cfg.bind,
                "rtmp_port": cfg.port,
                "max_jobs": cfg.max_jobs,
                "ffmpeg_threads": cfg.ffmpeg_threads,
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

    let mut data = match classify(src) {
        Source::Remote => json!({
            "src": src,
            "url": src,
            "mime": mime,
            "kind": kind,
            "player": "videojs",
            "state": "ready",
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

            match jobs::ensure_slice(cfg, local, false, transcode) {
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

    let path = match classify(src) {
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

    match jobs::ensure_slice(cfg, Path::new(&path), force, transcode) {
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

fn route(cfg: &Config, interface: &str, method: &str, input: &Value) -> Value {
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
// C ABI 公共部分
// ---------------------------------------------------------------------------

fn parse_input(json_in: *const c_char, json_in_len: usize) -> Value {
    if json_in.is_null() || json_in_len == 0 {
        return Value::Null;
    }
    let bytes = unsafe { std::slice::from_raw_parts(json_in as *const u8, json_in_len) };
    let text = std::str::from_utf8(bytes).unwrap_or("").trim();
    if text.is_empty() {
        return Value::Null;
    }
    serde_json::from_str(text).unwrap_or(Value::Null)
}

fn write_out(json_out: *mut c_char, cap: usize, out_len: *mut usize, value: &Value) -> i32 {
    match serde_json::to_string(value) {
        Ok(s) => write_str(json_out, cap, out_len, &s),
        Err(_) => -1,
    }
}

fn write_str(json_out: *mut c_char, cap: usize, out_len: *mut usize, s: &str) -> i32 {
    if out_len.is_null() {
        return -1;
    }
    unsafe {
        *out_len = s.len();
    }
    if json_out.is_null() {
        return -1;
    }
    if s.len() + 1 > cap {
        return ENOSPC;
    }
    unsafe {
        ptr::copy_nonoverlapping(s.as_ptr(), json_out as *mut u8, s.len());
        *json_out.add(s.len()) = 0;
    }
    0
}

fn dispatch<F>(
    method: &str,
    interface: &str,
    json_in: *const c_char,
    json_in_len: usize,
    json_out: *mut c_char,
    json_out_cap: usize,
    json_out_len: *mut usize,
    handler: F,
) -> i32
where
    F: FnOnce(&Value) -> Value,
{
    let input = parse_input(json_in, json_in_len);
    let response = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&input)))
        .unwrap_or_else(|_| err_envelope(method, interface, "internal_error", "插件内部错误"));
    write_out(json_out, json_out_cap, json_out_len, &response)
}

macro_rules! export_interface {
    ($fn_name:ident, $method:literal, $interface:literal) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $fn_name(
            json_in: *const c_char,
            json_in_len: usize,
            json_out: *mut c_char,
            json_out_cap: usize,
            json_out_len: *mut usize,
        ) -> i32 {
            dispatch(
                $method,
                $interface,
                json_in,
                json_in_len,
                json_out,
                json_out_cap,
                json_out_len,
                |input| route(config(), $interface, $method, input),
            )
        }
    };
}

export_interface!(post_health_v2, "POST", "health");
export_interface!(get_health_v2, "GET", "health");
export_interface!(post_play_v2, "POST", "play");
export_interface!(get_play_v2, "GET", "play");
export_interface!(post_prepare_v2, "POST", "prepare");
export_interface!(get_prepare_v2, "GET", "prepare");
export_interface!(post_task_v2, "POST", "task");
export_interface!(get_task_v2, "GET", "task");
export_interface!(post_stop_v2, "POST", "stop");
export_interface!(get_stop_v2, "GET", "stop");
export_interface!(post_media_start_v2, "POST", "media_start");
export_interface!(get_media_start_v2, "GET", "media_start");
export_interface!(post_media_status_v2, "POST", "media_status");
export_interface!(get_media_status_v2, "GET", "media_status");
export_interface!(post_media_stop_v2, "POST", "media_stop");
export_interface!(get_media_stop_v2, "GET", "media_stop");
export_interface!(post_media_list_v2, "POST", "media_list");
export_interface!(get_media_list_v2, "GET", "media_list");
export_interface!(post_info_v2, "POST", "info");
export_interface!(get_info_v2, "GET", "info");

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
    fn play_site_path() {
        let dir = temp_dir("site");
        let cfg = test_cfg(dir.clone());
        let resp = play_payload(&cfg, "POST", &json!({"src": "assets/demo.mp4"}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["url"], json!("/assets/demo.mp4"));
        assert_eq!(resp["data"]["kind"], json!("mp4"));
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
        let key = jobs::cache_key_for(&input).unwrap();

        let media = web.join("media").join(&key);
        fs::create_dir_all(&media).unwrap();
        fs::write(
            media.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-ENDLIST\n",
        )
        .unwrap();

        let resp = play_payload(&cfg, "POST", &json!({"src": input.display().to_string()}));
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["data"]["state"], json!("ready"));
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
        let key = jobs::cache_key_for(&input).unwrap();

        let media = web.join("media").join(&key);
        fs::create_dir_all(&media).unwrap();
        fs::write(
            media.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-ENDLIST\n",
        )
        .unwrap();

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
        assert_eq!(health["data"]["abi"], json!("v2"));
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

        let info = info_payload("GET");
        assert_eq!(info["method"], json!("GET"));
        assert_eq!(info["data"]["endpoint"], json!("/videoplay_plugin"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn abi_writes_json_and_reports_enospc() {
        let req = br#"{"src":"https://cdn/a.m3u8"}"#;
        let mut buf = vec![0u8; 4096];
        let mut len: usize = 0;
        let rc = post_play_v2(
            req.as_ptr() as *const c_char,
            req.len(),
            buf.as_mut_ptr() as *mut c_char,
            buf.len(),
            &mut len,
        );
        assert_eq!(rc, 0);
        assert_eq!(buf[len], 0);
        let resp: Value = serde_json::from_slice(&buf[..len]).unwrap();
        assert_eq!(resp["ok"], json!(true));

        let mut tiny = vec![0u8; 8];
        let mut need: usize = 0;
        let rc = post_play_v2(
            req.as_ptr() as *const c_char,
            req.len(),
            tiny.as_mut_ptr() as *mut c_char,
            tiny.len(),
            &mut need,
        );
        assert_eq!(rc, ENOSPC);
        assert!(need > 8);
    }
}
