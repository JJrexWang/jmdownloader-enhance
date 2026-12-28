//! 在线阅读器共享逻辑：桌面 Tauri 命令与 server HTTP 接口共用。
//! 已下载章节优先读本地图片，未下载走在线拉图+服务端解扰。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use eyre::eyre;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::downloader::download_img_task::{calculate_block_num, descramble_to_jpeg};
use crate::jm_client::IMAGE_DOMAIN;
use crate::service::AppContext;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ReaderChapterInfo {
    pub total: i64,
    pub source: String,
}

/// 章节图片清单缓存：chapter_id -> [(url, block_num)]，避免每页重复拉清单。
static READER_CACHE: Mutex<Option<HashMap<i64, Vec<(String, u32)>>>> = Mutex::new(None);

async fn reader_pages(ctx: &dyn AppContext, chapter_id: i64) -> eyre::Result<Vec<(String, u32)>> {
    if let Ok(guard) = READER_CACHE.lock() {
        if let Some(map) = guard.as_ref() {
            if let Some(pages) = map.get(&chapter_id) {
                return Ok(pages.clone());
            }
        }
    }
    let jm = ctx.jm_client();
    let (scramble_id, chapter) =
        tokio::try_join!(jm.get_scramble_id(chapter_id), jm.get_chapter(chapter_id))?;
    let pages: Vec<(String, u32)> = chapter
        .images
        .into_iter()
        .filter_map(|filename| {
            let path = std::path::Path::new(&filename);
            let ext = path.extension()?.to_str()?.to_lowercase();
            let url = format!("https://{IMAGE_DOMAIN}/media/photos/{chapter_id}/{filename}");
            if ext == "gif" {
                return Some((url, 0));
            }
            if ext != "webp" {
                return None;
            }
            let stem = path.file_stem()?.to_str()?;
            let block_num = calculate_block_num(scramble_id, chapter_id, stem);
            Some((url, block_num))
        })
        .collect();
    if let Ok(mut guard) = READER_CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() > 64 {
            map.clear();
        }
        map.insert(chapter_id, pages.clone());
    }
    Ok(pages)
}

/// 本地已下载章节的图片文件（按文件名排序），没有返回空。
pub fn local_chapter_images(ctx: &dyn AppContext, comic_id: i64, chapter_id: i64) -> Vec<PathBuf> {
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
                            .map(|e| {
                                matches!(
                                    e.to_lowercase().as_str(),
                                    "jpg" | "jpeg" | "png" | "webp" | "gif"
                                )
                            })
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

pub async fn chapter_info(
    ctx: &dyn AppContext,
    comic_id: i64,
    chapter_id: i64,
) -> eyre::Result<ReaderChapterInfo> {
    let local = local_chapter_images(ctx, comic_id, chapter_id);
    if !local.is_empty() {
        return Ok(ReaderChapterInfo {
            total: local.len() as i64,
            source: "local".to_string(),
        });
    }
    let pages = reader_pages(ctx, chapter_id).await?;
    Ok(ReaderChapterInfo {
        total: pages.len() as i64,
        source: "online".to_string(),
    })
}

/// 返回 (图片字节, content_type)，已解扰。
pub async fn page_image(
    ctx: &dyn AppContext,
    comic_id: i64,
    chapter_id: i64,
    page: usize,
) -> eyre::Result<(Vec<u8>, &'static str)> {
    let local = local_chapter_images(ctx, comic_id, chapter_id);
    if let Some(path) = local.get(page) {
        let bytes = std::fs::read(path)?;
        let content_type = match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
            "png" => "image/png",
            "webp" => "image/webp",
            "gif" => "image/gif",
            _ => "image/jpeg",
        };
        return Ok((bytes, content_type));
    }
    let pages = reader_pages(ctx, chapter_id).await?;
    let (url, block_num) = pages
        .get(page)
        .ok_or_else(|| eyre!("页码超出范围: {page}"))?
        .clone();
    let (data, format) = ctx.jm_client().get_img_data_and_format(&url).await?;
    let (bytes, content_type) =
        tokio::task::spawn_blocking(move || descramble_to_jpeg(data, format, block_num)).await??;
    Ok((bytes, content_type))
}
