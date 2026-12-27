//! `server` binary — 把 JMComic 下载器跑成一个 axum HTTP 服务。
//!
//! 启动流程：
//! 1. 读取 `JM_CONFIG_DIR`（默认 `/config`）作为 data_dir；
//!    `JM_DOWNLOADS_DIR` / `JM_EXPORT_DIR` 可指定下载与导出根目录；
//!    `JM_WEBUI_DIR` 指定 WebUI 静态目录（默认 `/app/webui`）；
//! 2. 构造 `HttpAppContext`（包含 Config、JmClient、DownloadManager 等）；
//! 3. 设置 tracing subscriber，把日志也写到 stdout（docker logs 能看到）；
//! 4. 设置 axum 路由 + SSE；
//! 5. 默认监听 `0.0.0.0:${JM_PORT:-8080}`；设置 `JM_UNIX_SOCKET` 时改为
//!    Unix socket（fnOS 统一网关），`JM_BASE_PATH` 可设置网关路径前缀。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use axum::{
    extract::{Path, Request, State},
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Json,
    },
    routing::{get, post},
    Router,
};
use futures::stream::Stream;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;

use jmcomic_downloader_lib::config::Config;
use jmcomic_downloader_lib::export;
use jmcomic_downloader_lib::logger;
use jmcomic_downloader_lib::service::{AppContext, HttpAppContext};
use jmcomic_downloader_lib::task_center::{self, DownloadTaskInfo, TaskCenterSnapshot};
use jmcomic_downloader_lib::types::{
    Comic, ComicInFavorite, ComicInSearch, ComicInWeekly, FavoriteSort, SearchSort,
};
use jmcomic_downloader_lib::downloader::batch_ops;
use jmcomic_downloader_lib::types;
use jmcomic_downloader_lib::utils;
use axum::handler::HandlerWithoutStateExt;
use tower_http::services::ServeDir;

type SharedState = Arc<HttpAppContext>;

static WEBUI_DIR: OnceLock<PathBuf> = OnceLock::new();

fn webui_dir() -> PathBuf {
    WEBUI_DIR
        .get_or_init(|| {
            std::env::var_os("JM_WEBUI_DIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/app/webui"))
        })
        .clone()
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 应用下载/导出目录环境变量。
/// 默认仅首次生成 config.json 时生效，已有配置以 WebUI 保存的路径为准；
/// fnOS 原生版通过 JM_FORCE_CONFIG_DIRS=1 让安装/配置向导成为路径的唯一来源。
fn apply_config_dirs(config: &mut Config, data_dir: &std::path::Path) -> eyre::Result<()> {
    if let Some(download_dir) = env_path("JM_DOWNLOADS_DIR") {
        std::fs::create_dir_all(&download_dir)?;
        config.download_dir = download_dir;
    }
    if let Some(export_dir) = env_path("JM_EXPORT_DIR") {
        std::fs::create_dir_all(&export_dir)?;
        config.export_dir = export_dir;
    } else if env_path("JM_DOWNLOADS_DIR").is_some() {
        // 原生包只给一个共享目录时，导出目录放在下载目录同级，避免落回应用私有目录。
        if let Some(parent) = config.download_dir.parent() {
            config.export_dir = parent.join("漫画导出");
            std::fs::create_dir_all(&config.export_dir)?;
        }
    }
    config.save(data_dir)?;
    Ok(())
}

fn normalized_base_path() -> eyre::Result<String> {
    let raw = std::env::var("JM_BASE_PATH").unwrap_or_default();
    let base = raw.trim().trim_end_matches('/');
    if base.is_empty() || base == "/" {
        return Ok(String::new());
    }
    if !base.starts_with('/') || base.contains("..") || base.contains('?') || base.contains('#') {
        eyre::bail!("JM_BASE_PATH 必须是绝对路径前缀，例如 /app/jmdownloader");
    }
    Ok(base.to_string())
}

#[cfg(unix)]
async fn serve_unix_socket(app: Router, socket_path: PathBuf) -> eyre::Result<()> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if socket_path.exists() {
        let metadata = std::fs::metadata(&socket_path)?;
        if !metadata.file_type().is_socket() {
            eyre::bail!(
                "JM_UNIX_SOCKET 已存在且不是 socket: {}",
                socket_path.display()
            );
        }
        std::fs::remove_file(&socket_path)?;
    }

    let listener = tokio::net::UnixListener::bind(&socket_path)?;
    // fnOS 网关进程与应用专用用户不同，socket 需要允许网关连接。
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o666))?;
    tracing::info!(
        "jmcomic-downloader HTTP server listening on unix socket {}",
        socket_path.display()
    );

    loop {
        let (stream, _) = listener.accept().await?;
        let app = app.clone();
        tokio::spawn(async move {
            let service = hyper_util::service::TowerToHyperService::new(app);
            let io = hyper_util::rt::TokioIo::new(stream);
            if let Err(err) =
                hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new())
                    .serve_connection(io, service)
                    .await
            {
                tracing::debug!(?err, "Unix socket HTTP 连接结束");
            }
        });
    }
}

#[tokio::main]
async fn main() -> eyre::Result<()> {
    // tracing 由 logger::init 统一初始化（包括 stdout 输出和 RUST_LOG 过滤），
    // 避免重复 init global subscriber 失败。

    // 1. 加载/构造配置 + 路径。
    let paths = HttpAppContext::paths_from_env()?;
    let config_existed = paths.data_dir.join("config.json").exists();
    let mut config = Config::new(&paths.data_dir)?;
    if !config_existed || std::env::var("JM_FORCE_CONFIG_DIRS").as_deref() == Ok("1") {
        apply_config_dirs(&mut config, &paths.data_dir)?;
    }

    // 2. 构造 ctx。
    let ctx = HttpAppContext::build(paths, config);

    // 3. 设置文件日志（写到 ctx.paths().logs_dir）+ stdout + RUST_LOG。
    logger::init(ctx.clone())?;

    // 4. 触发自动登录（如果设置了 JM_USERNAME/JM_PASSWORD）。
    {
        let username = std::env::var("JM_USERNAME").unwrap_or_default();
        let password = std::env::var("JM_PASSWORD").unwrap_or_default();
        if !username.is_empty() {
            tracing::info!("检测到 JM_USERNAME，启动时尝试自动登录");
            {
                let mut cfg = ctx.config_mut();
                cfg.username = username;
                cfg.password = password;
            }
            if let Err(err) = ctx.auto_login().await {
                tracing::warn!(?err, "自动登录失败，将以未登录状态继续运行");
            }
        } else if !ctx.config().username.is_empty() && !ctx.config().password.is_empty() {
            // 上次登录保存的账号，重启/升级后自动恢复登录态
            tracing::info!("检测到已保存账号，启动时尝试自动登录");
            if let Err(err) = ctx.auto_login().await {
                tracing::warn!(?err, "自动登录失败，将以未登录状态继续运行");
            }
        } else {
            tracing::info!("未设置 JM_USERNAME 且无已保存账号，跳过自动登录");
        }
    }

    // 5. 构造 axum router。
    let shared: SharedState = ctx.clone();
    let app = Router::new()
        .route("/health", get(health))
        .route("/events", get(sse_events))
        .route("/config", get(get_config).post(save_config))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/user-profile", get(get_user_profile))
        .route("/search", post(search))
        .route("/comic/:id", get(get_comic))
        .route("/favorites", post(get_favorite_folder))
        .route("/weekly-info", get(get_weekly_info))
        .route("/weekly", post(get_weekly))
        .route("/download/task", post(create_download_task))
        .route("/download/tasks", post(create_download_tasks))
        .route("/download/pause", post(pause_download_task))
        .route("/download/resume", post(resume_download_task))
        .route("/download/delete", post(delete_download_task))
        .route("/download/comic", post(download_comic))
        .route("/download/all-favorites", post(download_all_favorites))
        .route("/download/update-downloaded", post(update_downloaded_comics))
        .route("/export/cbz", post(export_cbz))
        .route("/export/pdf", post(export_pdf))
        .route("/export/cbz/chapters", post(export_cbz_chapters))
        .route("/export/pdf/chapters", post(export_pdf_chapters))
        .route("/logs/size", get(get_logs_dir_size))
        .route("/downloaded-comics", get(get_downloaded_comics))
        .route("/sync-favorite", post(sync_favorite))
        .route("/toggle-favorite", post(toggle_favorite))
        .route("/sync-comic", post(sync_comic))
        .route("/sync-comic-in-favorite", post(sync_comic_in_favorite))
        .route("/sync-comic-in-search", post(sync_comic_in_search))
        .route("/sync-comic-in-weekly", post(sync_comic_in_weekly))
        .route("/logs/list", get(get_logs_list))
        .route("/logs/content", get(get_logs_content))
        .route("/logs/download", get(download_log_file))
        .route("/logs/clear", post(clear_logs))
        .route("/task-center", get(get_task_center))
        .route("/discover", get(discover))
        .route("/reader/chapter/:chapter_id", get(reader_chapter))
        .route("/reader/image/:chapter_id/:page", get(reader_image))
        .route("/index.html", get(serve_index_html))
        .fallback_service(ServeDir::new(webui_dir()).fallback(serve_index_html.into_service()))
        .with_state(shared);
    let base_path = normalized_base_path()?;
    let app = if base_path.is_empty() {
        app
    } else {
        let redirect_target = format!("{base_path}/");
        Router::new()
            .route(
                &base_path,
                get(move || {
                    let redirect_target = redirect_target.clone();
                    async move { axum::response::Redirect::permanent(&redirect_target) }
                }),
            )
            // nest 后 /app/<name>/ 的内部 URI 为空、fallback 会 404，显式挂 index。
            .route(&format!("{base_path}/"), get(serve_index_html))
            .nest(&base_path, app)
    };

    // 6. 监听。fnOS 原生版走统一网关 Unix socket；Docker 版保持 TCP。
    #[cfg(unix)]
    if let Some(socket_path) = env_path("JM_UNIX_SOCKET") {
        return serve_unix_socket(app, socket_path).await;
    }
    let port: u16 = std::env::var("JM_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8080);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("jmcomic-downloader HTTP server listening on {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app.into_make_service()).await?;
    Ok(())
}

// -----------------------------------------------------------------------
// 通用响应类型
// -----------------------------------------------------------------------

#[derive(Serialize)]
struct ApiError {
    err_title: String,
    message: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (StatusCode::INTERNAL_SERVER_ERROR, Json(self)).into_response()
    }
}

fn to_api_error(err_title: &str, err: impl std::fmt::Debug) -> ApiError {
    let message = format!("{:?}", err);
    tracing::error!(err_title, message);
    ApiError {
        err_title: err_title.to_string(),
        message,
    }
}

// -----------------------------------------------------------------------
// 路由 handlers
// -----------------------------------------------------------------------

async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok", "service": "jmcomic-downloader" }))
}

async fn sse_events(
    State(state): State<SharedState>,
) -> Sse<impl Stream<Item = Result<Event, axum::Error>>> {
    let rx = state.subscribe_events();
    let stream = async_stream::stream! {
        let mut rx = rx;
        loop {
            match rx.recv().await {
                Ok((event_name, payload)) => {
                    let data = serde_json::to_string(&payload).unwrap_or_default();
                    yield Ok::<_, axum::Error>(Event::default()
                        .event(event_name)
                        .data(data));
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(n, "SSE 客户端滞后，丢弃 {n} 条事件");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => {
                    break;
                }
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
}

async fn get_config(State(state): State<SharedState>) -> impl IntoResponse {
    let mut cfg = state.config().clone();
    if !cfg.password.is_empty() {
        cfg.password = "********".to_string();
    }
    Json(cfg)
}

#[derive(Deserialize)]
struct SaveConfigBody {
    #[serde(flatten)]
    config: Config,
}

async fn save_config(
    State(state): State<SharedState>,
    Json(body): Json<SaveConfigBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let jm_client = ctx.jm_client();

    let proxy_changed;
    let file_logger_changed;
    let enable_file_logger = body.config.enable_file_logger;
    {
        let current = ctx.config();
        proxy_changed = current.proxy_mode != body.config.proxy_mode
            || current.proxy_host != body.config.proxy_host
            || current.proxy_port != body.config.proxy_port;
        file_logger_changed = current.enable_file_logger != enable_file_logger;
    }

    let mut new_config = body.config;
    if new_config.password == "********" {
        // 前端拿到的是掩码，保存配置时不能把真密码覆盖掉
        new_config.password = ctx.config().password.clone();
        if new_config.username.is_empty() {
            new_config.username = ctx.config().username.clone();
        }
    }
    {
        let mut config_state = ctx.config_mut();
        *config_state = new_config;
        config_state
            .save(ctx.paths().data_dir.as_path())
            .map_err(|err| to_api_error("保存配置失败", err))?;
    }

    if proxy_changed {
        jm_client.reload_client();
    }

    if file_logger_changed {
        if enable_file_logger {
            logger::reload_file_logger()
                .map_err(|err| to_api_error("重新加载文件日志失败", err))?;
        } else {
            logger::disable_file_logger()
                .map_err(|err| to_api_error("禁用文件日志失败", err))?;
        }
    }

    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct LoginBody {
    username: String,
    password: String,
}

async fn login(
    State(state): State<SharedState>,
    Json(body): Json<LoginBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let profile = ctx
        .jm_client()
        .login(&body.username, &body.password)
        .await
        .map_err(|err| to_api_error("登录失败", err))?;
    // 保存账号到 config.json，应用重启/升级后自动登录，不用每次重输
    {
        let mut cfg = ctx.config_mut();
        cfg.username = body.username.clone();
        cfg.password = body.password.clone();
        if let Err(err) = cfg.save(ctx.paths().data_dir.as_path()) {
            tracing::warn!(?err, "保存登录账号到配置失败");
        }
    }
    Ok(Json(profile))
}

async fn logout(State(state): State<SharedState>) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    {
        let mut cfg = ctx.config_mut();
        cfg.username.clear();
        cfg.password.clear();
        cfg.save(ctx.paths().data_dir.as_path())
            .map_err(|err| to_api_error("保存配置失败", err))?;
    }
    ctx.jm_client().clear_cookies();
    Ok(Json(json!({ "ok": true })))
}

async fn get_user_profile(State(state): State<SharedState>) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let profile = ctx
        .jm_client()
        .get_user_profile()
        .await
        .map_err(|err| to_api_error("获取用户信息失败", err))?;
    Ok(Json(profile))
}

#[derive(Deserialize)]
struct SearchBody {
    keyword: String,
    page: i64,
    sort: SearchSort,
}

async fn search(
    State(state): State<SharedState>,
    Json(body): Json<SearchBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let resp = ctx
        .jm_client()
        .search(&body.keyword, body.page, body.sort)
        .await
        .map_err(|err| to_api_error("搜索失败", err))?;
    let result = types::SearchResultVariant::from_search_resp(ctx, resp)
        .map_err(|err| to_api_error("搜索失败", err))?;
    Ok(Json(result))
}

async fn get_comic(
    State(state): State<SharedState>,
    Path(id): Path<i64>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let comic = utils::get_comic(ctx, id)
        .await
        .map_err(|err| to_api_error("获取漫画信息失败", err))?;
    Ok(Json(comic))
}

#[derive(Deserialize)]
struct FavoriteBody {
    folder_id: i64,
    page: i64,
    sort: FavoriteSort,
}

async fn get_favorite_folder(
    State(state): State<SharedState>,
    Json(body): Json<FavoriteBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let data = ctx
        .jm_client()
        .get_favorite_folder(body.folder_id, body.page, body.sort)
        .await
        .map_err(|err| to_api_error("获取收藏夹失败", err))?;
    let result = types::GetFavoriteResult::from_resp_data(ctx, data)
        .map_err(|err| to_api_error("获取收藏夹失败", err))?;
    Ok(Json(result))
}

async fn get_weekly_info(State(state): State<SharedState>) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let info = ctx
        .jm_client()
        .get_weekly_info()
        .await
        .map_err(|err| to_api_error("获取每周必看信息失败", err))?;
    Ok(Json(info))
}

#[derive(Deserialize)]
struct WeeklyBody {
    category_id: String,
    type_id: String,
}

async fn get_weekly(
    State(state): State<SharedState>,
    Json(body): Json<WeeklyBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let data = ctx
        .jm_client()
        .get_weekly(&body.category_id, &body.type_id)
        .await
        .map_err(|err| to_api_error("获取每周必看失败", err))?;
    let result = types::GetWeeklyResult::from_resp_data(ctx, data)
        .map_err(|err| to_api_error("获取每周必看失败", err))?;
    Ok(Json(result))
}

#[derive(Deserialize)]
struct CreateDownloadTaskBody {
    comic: Comic,
    chapter_id: i64,
}

async fn create_download_task(
    State(state): State<SharedState>,
    Json(body): Json<CreateDownloadTaskBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    ctx.download_manager()
        .create_download_task(body.comic, body.chapter_id)
        .map_err(|err| to_api_error("创建下载任务失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct CreateDownloadTasksBody {
    comic: Comic,
    chapter_ids: Vec<i64>,
}

async fn create_download_tasks(
    State(state): State<SharedState>,
    Json(body): Json<CreateDownloadTasksBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    ctx.download_manager()
        .create_download_tasks(body.comic, &body.chapter_ids);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ChapterIdBody {
    chapter_id: i64,
}

async fn pause_download_task(
    State(state): State<SharedState>,
    Json(body): Json<ChapterIdBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    ctx.download_manager()
        .pause_download_task(body.chapter_id)
        .map_err(|err| to_api_error("暂停下载任务失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

async fn resume_download_task(
    State(state): State<SharedState>,
    Json(body): Json<ChapterIdBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    ctx.download_manager()
        .resume_download_task(body.chapter_id)
        .map_err(|err| to_api_error("恢复下载任务失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

async fn delete_download_task(
    State(state): State<SharedState>,
    Json(body): Json<ChapterIdBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    ctx.download_manager()
        .delete_download_task(body.chapter_id)
        .map_err(|err| to_api_error("删除下载任务失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct DownloadComicBody {
    aid: i64,
}

async fn download_comic(
    State(state): State<SharedState>,
    Json(body): Json<DownloadComicBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let _jm = ctx.jm_client();
    let dm = ctx.download_manager();

    let comic = utils::get_comic(ctx, body.aid)
        .await
        .map_err(|err| to_api_error("获取漫画信息失败", err))?;

    let chapter_ids: Vec<i64> = comic
        .chapter_infos
        .iter()
        .map(|c| c.chapter_id)
        .collect();

    let owned = comic;
    dm.create_download_tasks(owned.clone(), &chapter_ids);
    let _ = owned;
    Ok(Json(json!({ "ok": true, "chapter_count": chapter_ids.len() })))
}

/// 长任务防重入：更新库存 / 一键下载收藏夹同时只跑一轮。
static BATCH_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn spawn_batch<F, Fut>(state: SharedState, task_name: &'static str, run: F) -> Result<impl IntoResponse, ApiError>
where
    F: FnOnce(std::sync::Arc<dyn AppContext>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = eyre::Result<()>> + Send + 'static,
{
    if BATCH_RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err(to_api_error("已有批量任务在运行", task_name));
    }
    // 后台跑、立刻返回：整轮更新要几分钟，同步等会撞飞牛网关超时报 HTTP 504，
    // 前端误以为失败。进度走 SSE 事件 + 任务中心快照。
    tokio::spawn(async move {
        let ctx: std::sync::Arc<dyn AppContext> = state;
        if let Err(err) = run(ctx).await {
            tracing::error!(task_name, message = format!("{err:?}"), "批量任务失败");
        }
        BATCH_RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    Ok(Json(json!({ "ok": true, "started": true })))
}

async fn download_all_favorites(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, ApiError> {
    spawn_batch(state, "一键下载收藏夹", |ctx| async move {
        batch_ops::download_all_favorites(ctx.as_ref()).await
    })
}

async fn update_downloaded_comics(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, ApiError> {
    spawn_batch(state, "更新库存", |ctx| async move {
        batch_ops::update_downloaded_comics(ctx.as_ref()).await
    })
}

/// 任务中心快照：更新库存状态 + 下载队列，刷新页面后重新拉取即可恢复显示。
async fn get_task_center(State(state): State<SharedState>) -> impl IntoResponse {
    let update_inventory = task_center::task_center().snapshot_update();

    // 从 DownloadManager 实时读取下载任务
    let tasks = state.download_manager().download_tasks.read();
    let mut downloads: Vec<DownloadTaskInfo> = tasks
        .values()
        .map(|t| {
            let st = t.state_sender.borrow().clone();
            DownloadTaskInfo {
                chapter_id: t.chapter_info.chapter_id,
                comic_id: t.comic.id,
                comic_title: t.comic.name.clone(),
                chapter_title: t.chapter_info.chapter_title.clone(),
                state: format!("{:?}", st),
                downloaded: t.downloaded_img_count.load(std::sync::atomic::Ordering::Relaxed),
                total: t.total_img_count.load(std::sync::atomic::Ordering::Relaxed),
            }
        })
        .collect();
    // 下载中的排前面
    downloads.sort_by_key(|d| match d.state.as_str() {
        "Downloading" => 0,
        "Pending" => 1,
        "Paused" => 2,
        "Failed" => 3,
        _ => 4,
    });

    Json(TaskCenterSnapshot {
        update_inventory,
        downloads,
    })
}

async fn export_cbz(
    State(state): State<SharedState>,
    Json(comic): Json<Comic>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let synced = sync_comic_impl(ctx, comic)
        .map_err(|err| to_api_error("同步漫画信息失败", err))?;
    export::cbz(ctx, &synced)
        .map_err(|err| to_api_error("导出 CBZ 失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

async fn export_pdf(
    State(state): State<SharedState>,
    Json(comic): Json<Comic>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let synced = sync_comic_impl(ctx, comic)
        .map_err(|err| to_api_error("同步漫画信息失败", err))?;
    export::pdf(ctx, &synced)
        .map_err(|err| to_api_error("导出 PDF 失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ExportChaptersBody {
    comic: Comic,
    chapter_ids: Vec<i64>,
}

async fn export_cbz_chapters(
    State(state): State<SharedState>,
    Json(body): Json<ExportChaptersBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let synced = sync_comic_impl(ctx, body.comic)
        .map_err(|err| to_api_error("同步漫画信息失败", err))?;
    export::cbz_chapters(ctx, &synced, body.chapter_ids)
        .map_err(|err| to_api_error("导出 CBZ (chapters) 失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

async fn export_pdf_chapters(
    State(state): State<SharedState>,
    Json(body): Json<ExportChaptersBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let synced = sync_comic_impl(ctx, body.comic)
        .map_err(|err| to_api_error("同步漫画信息失败", err))?;
    export::pdf_chapters(ctx, &synced, body.chapter_ids)
        .map_err(|err| to_api_error("导出 PDF (chapters) 失败", err))?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_logs_dir_size(State(state): State<SharedState>) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let logs_dir = logger::logs_dir(ctx)
        .map_err(|err| to_api_error("获取日志目录失败", err))?;
    let size: u64 = std::fs::read_dir(&logs_dir)
        .map_err(|err| to_api_error("读取日志目录失败", err))?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.metadata().ok())
        .map(|m| m.len())
        .sum();
    Ok(Json(json!({ "size": size })))
}


/// 跟桌面端 `get_synced_comic` 等价：把 Comic 字段跟本地已下载索引对齐
/// （download_dir / chapter.is_downloaded / chapter.chapter_download_dir 等）。
pub fn sync_comic_impl(ctx: &dyn AppContext, mut comic: Comic) -> eyre::Result<Comic> {
    let id_to_dir_map = ctx.downloaded_comics_index().get_or_build(ctx)?;
    let config = ctx.config();
    let dir_fmt = config.dir_fmt.clone();
    let mode = config.chinese_normalization;
    comic.update_fields(&id_to_dir_map, &dir_fmt, mode)?;
    Ok(comic)
}

// =========================================================================
// Webui 静态文件 / SPA fallback
// =========================================================================

/// 任何未命中的路径（包括 `/`、`/config-page` 这种 deep link）都回 index.html，
/// 让前端用 hash 路由或自己 history API 处理。
async fn serve_index_html(_req: Request) -> impl IntoResponse {
    match tokio::fs::read(webui_dir().join("index.html")).await {
        Ok(html) => (
            StatusCode::OK,
            [("content-type", "text/html; charset=utf-8")],
            html,
        )
            .into_response(),
        Err(err) => {
            tracing::warn!(?err, "webui index.html 读取失败,返回提示");
            (
                StatusCode::NOT_FOUND,
                [("content-type", "text/plain; charset=utf-8")],
                format!(
                    "webui 未找到。请确认 {} 存在 ({err})",
                    webui_dir().join("index.html").display()
                ),
            )
                .into_response()
        }
    }
}

// =========================================================================
// 新增的 webui 用 endpoint
// =========================================================================

/// 列出本地下载目录里所有已下载的漫画。
/// 跟桌面端 `getDownloadedComics` 等价。
async fn get_downloaded_comics(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let comics = batch_ops::get_downloaded_comics(ctx);
    Ok(Json(comics))
}

/// 同步收藏夹：跟桌面端 `syncFavoriteFolder` 等价。
/// 实现:对一本固定漫画连续 toggle 两次,触发收藏夹服务端刷新缓存。
async fn sync_favorite(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let jm_client = ctx.jm_client();
    // 跟 commands.rs::sync_favorite_folder 同款
    let task1 = jm_client.toggle_favorite_comic(468_984);
    let task2 = jm_client.toggle_favorite_comic(468_984);
    let (resp1, resp2) = tokio::try_join!(task1, task2)
        .map_err(|err| to_api_error("同步收藏夹失败", err))?;
    if resp1.toggle_type == resp2.toggle_type {
        return Err(to_api_error(
            "同步收藏夹失败",
            format!(
                "两个请求都是`{:?}`操作,toggle 没生效",
                resp1.toggle_type
            ),
        ));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ToggleFavoriteBody {
    aid: i64,
}

/// POST /toggle-favorite (body: { aid }) -> ToggleFavoriteRespData
/// 收藏/取消收藏一本漫画，跟桌面端 `toggleFavoriteComic` 等价；
/// 响应 type 字段为 "add"(已收藏) 或 "remove"(已取消)，未登录会报错。
async fn toggle_favorite(
    State(state): State<SharedState>,
    Json(body): Json<ToggleFavoriteBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let resp = ctx
        .jm_client()
        .toggle_favorite_comic(body.aid)
        .await
        .map_err(|err| to_api_error("收藏/取消收藏失败", err))?;
    Ok(Json(resp))
}

/// POST /sync-comic (body: Comic) -> Comic
/// 给搜索结果、本地库存的漫画加 `downloadDir` / `isDownloaded` 等本地标记。
async fn sync_comic(
    State(state): State<SharedState>,
    Json(comic): Json<Comic>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let synced = sync_comic_impl(ctx, comic)
        .map_err(|err| to_api_error("同步漫画信息失败", err))?;
    Ok(Json(synced))
}

async fn sync_comic_in_favorite(
    State(state): State<SharedState>,
    Json(mut comic): Json<ComicInFavorite>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let id_to_dir_map = ctx
        .downloaded_comics_index()
        .get_or_build(ctx)
        .map_err(|err| to_api_error("同步 ComicInFavorite 字段失败", err))?;
    comic.update_fields(&id_to_dir_map);
    Ok(Json(comic))
}

async fn sync_comic_in_search(
    State(state): State<SharedState>,
    Json(mut comic): Json<ComicInSearch>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let id_to_dir_map = ctx
        .downloaded_comics_index()
        .get_or_build(ctx)
        .map_err(|err| to_api_error("同步 ComicInSearch 字段失败", err))?;
    comic.update_fields(&id_to_dir_map);
    Ok(Json(comic))
}

async fn sync_comic_in_weekly(
    State(state): State<SharedState>,
    Json(mut comic): Json<ComicInWeekly>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let id_to_dir_map = ctx
        .downloaded_comics_index()
        .get_or_build(ctx)
        .map_err(|err| to_api_error("同步 ComicInWeekly 字段失败", err))?;
    comic.update_fields(&id_to_dir_map);
    Ok(Json(comic))
}

/// GET /logs/list -> [{ name, size, modified }]
async fn get_logs_list(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let logs_dir = ctx.paths().logs_dir.clone();
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&logs_dir) else {
        return Ok(Json(out));
    };
    for entry in rd.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if !name.ends_with(".log") {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        out.push(json!({
            "name": name,
            "size": meta.len(),
            "modified": modified,
        }));
    }
    // fnOS 原生版把 stdout 落到配置目录 app.log，也列出来方便导出
    if let Some(config_dir) = logs_dir.parent() {
        let app_log = config_dir.join("app.log");
        if let Ok(meta) = std::fs::metadata(&app_log) {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            out.push(json!({
                "name": "app.log",
                "size": meta.len(),
                "modified": modified,
            }));
        }
    }
    out.sort_by(|a, b| {
        let am = a.get("modified").and_then(|v| v.as_u64()).unwrap_or(0);
        let bm = b.get("modified").and_then(|v| v.as_u64()).unwrap_or(0);
        bm.cmp(&am)
    });
    Ok(Json(out))
}

/// GET /logs/content?path=jmcomic-downloader.2026-09-12.log&lines=200
/// 读 tail -N 行日志内容, 供 webui 弹窗看实时日志。
async fn get_logs_content(
    State(state): State<SharedState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let logs_dir = ctx.paths().logs_dir.clone();
    let name = params
        .get("path")
        .ok_or_else(|| to_api_error("缺少 path 参数", "no path"))?;
    let lines: usize = params
        .get("lines")
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    // 安全:只允许读 logs_dir 下面的 .log 文件, 防止路径穿越
    if name.contains('/') || name.contains("..") || !name.ends_with(".log") {
        return Err(to_api_error("非法路径", name.clone()));
    }
    let path = resolve_log_path(&logs_dir, name);
    let content = std::fs::read_to_string(&path)
        .map_err(|err| to_api_error("读取日志失败", err))?;
    // tail
    let buf: Vec<&str> = content.lines().rev().take(lines).collect();
    let mut out: Vec<&str> = buf;
    out.reverse();
    Ok(Json(json!({
        "name": name,
        "lines": out.len(),
        "content": out.join("\n"),
    })))
}

/// 日志文件名 -> 实际路径。app.log 在配置目录（logs_dir 的父目录），
/// 其余滚动日志在 logs_dir 下。调用前须已校验 name 无路径穿越。
fn resolve_log_path(logs_dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    if name == "app.log" {
        if let Some(config_dir) = logs_dir.parent() {
            return config_dir.join("app.log");
        }
    }
    logs_dir.join(name)
}

/// GET /logs/download?path=app.log -> 直接下载日志文件到本地
async fn download_log_file(
    State(state): State<SharedState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let logs_dir = ctx.paths().logs_dir.clone();
    let name = params
        .get("path")
        .ok_or_else(|| to_api_error("缺少 path 参数", "no path"))?;
    if name.contains('/') || name.contains("..") || !name.ends_with(".log") {
        return Err(to_api_error("非法路径", name.clone()));
    }
    let path = resolve_log_path(&logs_dir, name);
    let bytes = std::fs::read(&path).map_err(|err| to_api_error("读取日志失败", err))?;
    let disposition = format!("attachment; filename=\"{name}\"");
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (axum::http::header::CONTENT_DISPOSITION, disposition),
        ],
        bytes,
    ))
}

/// POST /logs/clear -> 一键删除全部日志文件
async fn clear_logs(State(state): State<SharedState>) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let logs_dir = ctx.paths().logs_dir.clone();
    let mut cleared = 0u64;
    let mut freed = 0u64;
    let mut targets: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&logs_dir) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("log") {
                targets.push(path);
            }
        }
    }
    targets.push(resolve_log_path(&logs_dir, "app.log"));
    for path in targets {
        if let Ok(meta) = std::fs::metadata(&path) {
            freed += meta.len();
            if std::fs::remove_file(&path).is_ok() {
                cleared += 1;
            }
        }
    }
    Ok(Json(json!({ "ok": true, "cleared": cleared, "freedBytes": freed })))
}

// ================= 发现板块 + 在线阅读器（纯新增，不动下载链路） =================

/// GET /discover?sort=mr|mv|tf&page=1
/// 空关键词搜索即官网的最新/热门榜单，复用现有 search 接口。
async fn discover(
    State(state): State<SharedState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    let sort = match params.get("sort").map(|v| v.as_str()) {
        Some("mv") => SearchSort::View,
        Some("mp") => SearchSort::Picture,
        Some("tf") => SearchSort::Like,
        _ => SearchSort::Latest,
    };
    let page: i64 = params.get("page").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    // 分类 slug 白名单字符，避免任意参数透传
    let category = params
        .get("c")
        .map(|v| v.as_str())
        .filter(|v| !v.is_empty() && v.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or("");
    let resp = ctx
        .jm_client()
        .discover(page, sort, category)
        .await
        .map_err(|err| to_api_error("获取发现列表失败", err))?;
    let result = types::SearchResultVariant::from_search_resp(ctx, resp)
        .map_err(|err| to_api_error("获取发现列表失败", err))?;
    Ok(Json(result))
}

/// 章节图片清单缓存：chapter_id -> [(url, block_num)]，避免每页重复拉清单。
static READER_CACHE: std::sync::Mutex<Option<std::collections::HashMap<i64, Vec<(String, u32)>>>> =
    std::sync::Mutex::new(None);

async fn reader_pages(
    ctx: &dyn AppContext,
    chapter_id: i64,
) -> Result<Vec<(String, u32)>, ApiError> {
    if let Ok(guard) = READER_CACHE.lock() {
        if let Some(map) = guard.as_ref() {
            if let Some(pages) = map.get(&chapter_id) {
                return Ok(pages.clone());
            }
        }
    }
    let jm = ctx.jm_client();
    let (scramble_id, chapter) = tokio::try_join!(
        jm.get_scramble_id(chapter_id),
        jm.get_chapter(chapter_id)
    )
    .map_err(|err| to_api_error("获取章节图片失败", err))?;
    let pages: Vec<(String, u32)> = chapter
        .images
        .into_iter()
        .filter_map(|filename| {
            let path = std::path::Path::new(&filename);
            let ext = path.extension()?.to_str()?.to_lowercase();
            let url = format!(
                "https://{}/media/photos/{chapter_id}/{filename}",
                jmcomic_downloader_lib::jm_client::IMAGE_DOMAIN
            );
            if ext == "gif" {
                return Some((url, 0));
            }
            if ext != "webp" {
                return None;
            }
            let stem = path.file_stem()?.to_str()?;
            let block_num = jmcomic_downloader_lib::downloader::download_img_task::calculate_block_num(
                scramble_id, chapter_id, stem,
            );
            Some((url, block_num))
        })
        .collect();
    if let Ok(mut guard) = READER_CACHE.lock() {
        let map = guard.get_or_insert_with(std::collections::HashMap::new);
        if map.len() > 64 {
            map.clear();
        }
        map.insert(chapter_id, pages.clone());
    }
    Ok(pages)
}

/// 本地已下载章节的图片文件（按文件名排序），没有返回空。
fn local_chapter_images(ctx: &dyn AppContext, comic_id: i64, chapter_id: i64) -> Vec<PathBuf> {
    let Ok(map) = ctx.downloaded_comics_index().get_or_build(ctx) else {
        return Vec::new();
    };
    let Some(comic_dir) = map.get(&comic_id) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(comic_dir) else {
        return Vec::new();
    };
    for entry in entries.filter_map(Result::ok) {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        // 章节元数据里核对 chapter_id，避免读错章
        let meta_path = dir.join("章节元数据.json");
        let Ok(meta) = std::fs::read_to_string(&meta_path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&meta) else {
            continue;
        };
        let id = value
            .get("chapter_id")
            .or_else(|| value.get("chapterId"))
            .or_else(|| value.get("id"))
            .and_then(|v| v.as_i64());
        if id != Some(chapter_id) {
            continue;
        }
        let mut images: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| matches!(e.to_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif"))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        images.sort();
        return images;
    }
    Vec::new()
}

/// GET /reader/chapter/:chapter_id?comic_id=123 -> { total, source }
async fn reader_chapter(
    State(state): State<SharedState>,
    Path(chapter_id): Path<i64>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    if let Some(comic_id) = params.get("comic_id").and_then(|v| v.parse::<i64>().ok()) {
        let local = local_chapter_images(ctx, comic_id, chapter_id);
        if !local.is_empty() {
            return Ok(Json(json!({ "total": local.len(), "source": "local" })));
        }
    }
    let pages = reader_pages(ctx, chapter_id).await?;
    Ok(Json(json!({ "total": pages.len(), "source": "online" })))
}

/// GET /reader/image/:chapter_id/:page?comic_id=123 -> 图片字节（已解扰）
async fn reader_image(
    State(state): State<SharedState>,
    Path((chapter_id, page)): Path<(i64, usize)>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<impl IntoResponse, ApiError> {
    let ctx = state.as_ref().as_ref();
    if let Some(comic_id) = params.get("comic_id").and_then(|v| v.parse::<i64>().ok()) {
        let local = local_chapter_images(ctx, comic_id, chapter_id);
        if let Some(path) = local.get(page) {
            let bytes = std::fs::read(path).map_err(|err| to_api_error("读取本地图片失败", err))?;
            let content_type = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
                "png" => "image/png",
                "webp" => "image/webp",
                "gif" => "image/gif",
                _ => "image/jpeg",
            };
            return Ok((
                [
                    (axum::http::header::CONTENT_TYPE, content_type.to_string()),
                    (axum::http::header::CACHE_CONTROL, "private, max-age=86400".to_string()),
                ],
                bytes,
            ));
        }
    }
    let pages = reader_pages(ctx, chapter_id).await?;
    let (url, block_num) = pages
        .get(page)
        .ok_or_else(|| to_api_error("页码超出范围", page.to_string()))?
        .clone();
    let (data, format) = ctx
        .jm_client()
        .get_img_data_and_format(&url)
        .await
        .map_err(|err| to_api_error("下载图片失败", err))?;
    let (bytes, content_type) = tokio::task::spawn_blocking(move || {
        jmcomic_downloader_lib::downloader::download_img_task::descramble_to_jpeg(
            data, format, block_num,
        )
    })
    .await
    .map_err(|err| to_api_error("图片处理失败", err.to_string()))?
    .map_err(|err| to_api_error("图片处理失败", err))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, content_type.to_string()),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400".to_string()),
        ],
        bytes,
    ))
}
