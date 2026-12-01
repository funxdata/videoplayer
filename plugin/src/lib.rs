//! videoplay_plugin — cyctron 插件。
//!
//! 目录结构参考其它 sys 插件模板：
//! - `player/`：FFI 入口（普通 2 参数接口）与路由；
//! - `utils/`：组件模块（`cjson`、`config`、`ffmpeg`、`jobs`、`source`）。
//!
//! 接口契约见 `docs/plugin-api.md`。

pub mod player;
pub mod utils;

pub use player::ffi::*;
