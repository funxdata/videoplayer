//! 普通 2 参数 FFI 的 JSON 编解码组件。
//!
//! cyctron 1.0.22+ 调用插件时提供 1 MiB 输出缓冲区（1.0.21 及更早为 64 KiB）；
//! 插件必须写入以 `\0` 结尾的 JSON。

use serde_json::{Value, json};
use std::ffi::{CStr, c_char};

/// cyctron（普通接口）提供给插件的输出缓冲区大小；本插件要求 cyctron >= 1.0.22。
/// 1.0.21 及更早只有 64 KiB，若需兼容旧宿主，单次响应应控制在 64 KiB 以内。
pub const MAX_OUTPUT_LEN: usize = 1024 * 1024;

/// 读取以 NUL 结尾的 JSON；NULL/空串按“无参数”处理。
pub fn parse_input(json_in: *const c_char) -> Value {
    if json_in.is_null() {
        return Value::Null;
    }
    let bytes = unsafe { CStr::from_ptr(json_in).to_bytes() };
    let text = std::str::from_utf8(bytes).unwrap_or("").trim();
    if text.is_empty() {
        return Value::Null;
    }
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// 把 JSON 写入宿主缓冲区；返回 0 成功，-1 参数错误，-2 输出超限。
pub fn write_out(json_out: *mut c_char, value: &Value) -> i32 {
    if json_out.is_null() {
        return -1;
    }
    let text = match serde_json::to_string(value) {
        Ok(text) => text,
        Err(_) => return -1,
    };
    write_str(json_out, &text)
}

fn write_str(json_out: *mut c_char, text: &str) -> i32 {
    if text.len() + 1 > MAX_OUTPUT_LEN {
        const FALLBACK: &str =
            r#"{"ok":false,"error":"output_too_large","message":"response exceeds 1 MiB"}"#;
        if FALLBACK.len() + 1 <= MAX_OUTPUT_LEN {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    FALLBACK.as_ptr(),
                    json_out as *mut u8,
                    FALLBACK.len(),
                );
                *json_out.add(FALLBACK.len()) = 0;
            }
        }
        return -2;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), json_out as *mut u8, text.len());
        *json_out.add(text.len()) = 0;
    }
    0
}

/// 写一个统一格式的错误响应（主要供测试或简单组件复用）。
pub fn write_error(json_out: *mut c_char, code: i32, message: &str) -> i32 {
    write_out(
        json_out,
        &json!({ "ok": false, "error": code, "message": message }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::ffi::CStr;

    #[test]
    fn parses_null_and_json() {
        assert!(parse_input(std::ptr::null()).is_null());
        let input = b"{\"a\":1}\0";
        assert_eq!(parse_input(input.as_ptr() as *const c_char), json!({"a":1}));
        let invalid = b"not-json\0";
        assert!(parse_input(invalid.as_ptr() as *const c_char).is_null());
    }

    #[test]
    fn writes_into_host_buffer() {
        let value = json!({"ok": true, "data": {"a": 1}});
        let mut buffer = vec![0u8; 4096];
        let rc = write_out(buffer.as_mut_ptr() as *mut c_char, &value);
        assert_eq!(rc, 0);
        let text = unsafe { CStr::from_ptr(buffer.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert!(text.contains("\"ok\":true"));
    }

    #[test]
    fn null_output_fails() {
        assert_eq!(write_out(std::ptr::null_mut(), &json!({})), -1);
    }
}
