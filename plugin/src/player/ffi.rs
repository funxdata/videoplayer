//! videoplay_plugin 的 FFI 入口。
//!
//! 使用普通 2 参数接口（与 cyctron 1.0.21+ / 官方 rust_demo 模板一致）：
//!
//! ```c
//! int fn(const char *json_in, char *json_out);
//! ```
//!
//! cyctron 1.0.21 起 HTTP/WS/SSE 统一调用无 `_v2` 的普通符号；
//! 1.0.22 起 `json_out` 为 1 MiB（1.0.21 为 64 KiB）。
//! 插件直接写入以 `\0` 结尾的 JSON，并保证不超过缓冲区。
//!
//! 注意：cyctron 1.0.19 / 1.0.20 曾只调用 `_v2` 五参数符号，与本插件不兼容。

use std::ffi::c_char;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::player::routes::{config, route};
use crate::utils::cjson;

fn dispatch<F>(
    method: &str,
    interface: &str,
    json_in: *const c_char,
    json_out: *mut c_char,
    handler: F,
) -> i32
where
    F: FnOnce(&serde_json::Value) -> serde_json::Value,
{
    let input = cjson::parse_input(json_in);
    let response = catch_unwind(AssertUnwindSafe(|| handler(&input))).unwrap_or_else(|_| {
        serde_json::json!({
            "ok": false,
            "method": method,
            "interface": interface,
            "error": "internal_error",
            "message": "插件内部错误",
        })
    });
    cjson::write_out(json_out, &response)
}

macro_rules! export_interface {
    ($fn_name:ident, $method:literal, $interface:literal) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn $fn_name(json_in: *const c_char, json_out: *mut c_char) -> i32 {
            dispatch($method, $interface, json_in, json_out, |input| {
                route(config(), $interface, $method, input)
            })
        }
    };
}

export_interface!(post_health, "POST", "health");
export_interface!(get_health, "GET", "health");
export_interface!(post_play, "POST", "play");
export_interface!(get_play, "GET", "play");
export_interface!(post_prepare, "POST", "prepare");
export_interface!(get_prepare, "GET", "prepare");
export_interface!(post_task, "POST", "task");
export_interface!(get_task, "GET", "task");
export_interface!(post_stop, "POST", "stop");
export_interface!(get_stop, "GET", "stop");
export_interface!(post_media_start, "POST", "media_start");
export_interface!(get_media_start, "GET", "media_start");
export_interface!(post_media_status, "POST", "media_status");
export_interface!(get_media_status, "GET", "media_status");
export_interface!(post_media_stop, "POST", "media_stop");
export_interface!(get_media_stop, "GET", "media_stop");
export_interface!(post_media_list, "POST", "media_list");
export_interface!(get_media_list, "GET", "media_list");
export_interface!(post_info, "POST", "info");
export_interface!(get_info, "GET", "info");

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::ffi::CStr;

    #[test]
    fn writes_json_into_host_buffer() {
        let input = b"{\"src\":\"https://cdn/a.m3u8\"}\0";
        let mut buffer = vec![0u8; 1024 * 1024];
        let rc = post_play(
            input.as_ptr() as *const c_char,
            buffer.as_mut_ptr() as *mut c_char,
        );
        assert_eq!(rc, 0);
        let text = unsafe { CStr::from_ptr(buffer.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        let response: Value = serde_json::from_str(text).unwrap();
        assert_eq!(response["ok"], json!(true));
        assert_eq!(response["data"]["url"], json!("https://cdn/a.m3u8"));
    }

    #[test]
    fn rejects_null_output() {
        let input = b"{}\0";
        let rc = post_health(input.as_ptr() as *const c_char, std::ptr::null_mut());
        assert_eq!(rc, -1);
    }
}
