fn main() {
    // server-only 构建（--no-default-features）不跑 Tauri 构建脚本，
    // 避免引入 GTK/WebKit 的 pkg-config 依赖。
    #[cfg(feature = "desktop")]
    tauri_build::build()
}
