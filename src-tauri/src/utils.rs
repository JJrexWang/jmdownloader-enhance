use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
};

use eyre::{OptionExt, WrapErr};
use parking_lot::RwLock;
use tauri::AppHandle;
use tracing::instrument;

use crate::{extensions::AppHandleExt, types::Comic};

pub fn filename_filter(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\\' | '/' | '\n' => ' ',
            ':' => '：',
            '*' => '⭐',
            '?' => '？',
            '"' => '\'',
            '<' => '《',
            '>' => '》',
            '|' => '丨',
            _ => c,
        })
        .collect::<String>()
        .trim()
        .trim_end_matches('.')
        .trim()
        .to_string()
}

/// 计算MD5哈希并返回十六进制字符串
pub fn md5_hex(data: &str) -> String {
    format!("{:x}", md5::compute(data))
}

// ============================================================
// 已下载漫画索引缓存
//
// 用来避免每次都重新 walk 一遍下载目录。
// 命中条件：当前 download_dir 与构建缓存时一致。
// 失效时机：用户改了 download_dir 时自动失效；下载/删除漫画后
// 调用 [`invalidate`] 强制重建。
// ============================================================

#[derive(Default)]
pub struct DownloadedComicsIndex {
    inner: RwLock<Option<CachedMap>>,
}

struct CachedMap {
    download_dir: PathBuf,
    map: Arc<HashMap<i64, PathBuf>>,
}

impl DownloadedComicsIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get_or_build(&self, app: &AppHandle) -> eyre::Result<Arc<HashMap<i64, PathBuf>>> {
        let download_dir = app.get_config().read().download_dir.clone();

        if let Some(cached) = self.inner.read().as_ref() {
            if cached.download_dir == download_dir {
                return Ok(Arc::clone(&cached.map));
            }
        }

        let map = Arc::new(build_id_to_dir_map(&download_dir)?);
        *self.inner.write() = Some(CachedMap {
            download_dir,
            map: Arc::clone(&map),
        });
        Ok(map)
    }

    pub fn invalidate(&self) {
        *self.inner.write() = None;
    }
}

#[instrument(level = "error", skip_all)]
fn build_id_to_dir_map(download_dir: &PathBuf) -> eyre::Result<HashMap<i64, PathBuf>> {
    let mut id_to_dir_map: HashMap<i64, PathBuf> = HashMap::new();
    if !download_dir.exists() {
        return Ok(id_to_dir_map);
    }

    // 手动栈式遍历 + 剪枝：目录里有「元数据.json」即认定为漫画目录，
    // 记录后不再深入其章节/图片子目录。旧实现用 WalkDir 递归整个下载树，
    // 大库（几百本 × 每本几十章 × 每章几十张图）冷缓存时要扫几分钟；
    // 剪枝后只遍历到漫画目录这一层，分类子目录嵌套仍然支持。
    let mut stack: Vec<PathBuf> = vec![download_dir.clone()];
    while let Some(dir) = stack.pop() {
        let metadata_path = dir.join("元数据.json");
        if metadata_path.is_file() {
            let metadata_str = std::fs::read_to_string(&metadata_path)
                .wrap_err(format!("读取`{}`失败", metadata_path.display()))?;
            let comic_json: serde_json::Value = serde_json::from_str(&metadata_str).wrap_err(
                format!(
                    "将`{}`反序列化为serde_json::Value失败",
                    metadata_path.display()
                ),
            )?;
            let id = comic_json
                .get("id")
                .and_then(serde_json::Value::as_i64)
                .ok_or_eyre(format!("`{}`没有`id`字段", metadata_path.display()))?;

            id_to_dir_map.entry(id).or_insert(dir);
            continue;
        }

        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            // file_type 不跟随符号链接，与旧 WalkDir 默认行为一致
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                stack.push(entry.path());
            }
        }
    }
    Ok(id_to_dir_map)
}

#[instrument(level = "error", skip_all)]
pub async fn get_comic(app: AppHandle, aid: i64) -> eyre::Result<Comic> {
    let jm_client = app.get_jm_client();

    let comic_resp_data = jm_client.get_comic(aid).await?;

    let comic = Comic::from_comic_resp_data(&app, comic_resp_data)?;

    Ok(comic)
}

#[instrument(level = "error", skip_all)]
pub async fn get_comic_with_map(
    app: AppHandle,
    aid: i64,
    id_to_dir_map: Arc<HashMap<i64, PathBuf>>,
) -> eyre::Result<Comic> {
    let jm_client = app.get_jm_client();

    let comic_resp_data = jm_client.get_comic(aid).await?;

    let comic = Comic::from_comic_resp_data_with_map(&app, comic_resp_data, id_to_dir_map)?;

    Ok(comic)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_metadata(dir: &std::path::Path, id: i64) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("元数据.json"), format!("{{\"id\": {id}}}")).unwrap();
    }

    #[test]
    fn build_id_to_dir_map_prunes_comic_dirs_but_supports_nesting() {
        let root = std::env::temp_dir().join(format!(
            "jm-index-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);

        // 顶层漫画 + 其章节子目录里埋一个假漫画（应被剪枝跳过）
        write_metadata(&root.join("comic-a"), 1);
        write_metadata(&root.join("comic-a").join("chapter-1"), 999);
        // 分类子目录嵌套的漫画（应找到）
        write_metadata(&root.join("category").join("comic-b"), 2);
        // 无元数据的普通目录
        std::fs::create_dir_all(root.join("empty")).unwrap();

        let map = build_id_to_dir_map(&root).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(&1), Some(&root.join("comic-a")));
        assert_eq!(map.get(&2), Some(&root.join("category").join("comic-b")));
        assert!(!map.contains_key(&999));

        let _ = std::fs::remove_dir_all(&root);
    }
}
