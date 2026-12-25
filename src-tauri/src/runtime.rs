//! 统一的任务启动入口。
//!
//! 桌面端走 Tauri 的 async runtime（可在任意线程调用）；
//! server-only 构建走当前 Tokio runtime（调用点都在 async 上下文里）。

use std::future::Future;

pub fn spawn<F>(future: F)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    #[cfg(feature = "desktop")]
    {
        tauri::async_runtime::spawn(future);
    }
    #[cfg(not(feature = "desktop"))]
    {
        tokio::spawn(future);
    }
}
