# 更新日志

所有版本变更与本 fork 专属的优化都在此记录。GitHub Release 自动生成的 commit 列表是另一份详细记录。

## [0.18.0-enhance.15] - 2026-12-24

### 修复

- **更新库存点下去长时间没反应**：点「更新库存」后要先扫描整个本地下载目录，大库（几百本）冷缓存时扫描要几分钟，这段时间界面没有任何进度反馈，看起来像卡死。现在点击后立刻显示「扫描本地库存中：已扫 X 本」，扫完才进入逐本查新章节阶段。
- **本地库存扫描大幅加速**：索引构建与库存扫描改为剪枝遍历——找到漫画目录就不再递归其章节/图片子目录（分类子目录嵌套仍然支持），逐本解析改为并行处理。大库冷启动扫描从几分钟降到秒级。

## [0.18.0-enhance.14] - 2026-12-23

### 新增

- **收藏/取消收藏按钮**：点开漫画的章节页新增「收藏/已收藏」按钮，点击直接收藏或取消收藏到 JM 账号（状态以服务端返回为准，未登录等失败会有提示）；搜索、每周必看、收藏夹的漫画卡片上，已收藏的会显示红心标记。此前想收藏只能去 JM 网页端操作。
- 含 enhance.13 的修复：线路域名更新 + 接口删 `fname` 字段后登录解析不再失败、登录错误日志脱敏。

## [0.18.0-enhance.13] - 2026-12-22

### 修复

- **登录仍失败（接口删字段）**：JM 登录接口响应不再返回 `fname` 字段，enhance.12 虽已连通新域名，但用户信息解析因缺 `fname` 整体失败。用户信息结构体改为缺失字段用默认值，接口再增删无关字段也不会拖垮登录，并加了按实际响应形状的回归测试。
- **日志脱敏**：登录/获取用户信息解析失败时，错误信息不再带解密后的原始数据（其中含 jwttoken），避免敏感信息落进日志文件。

## [0.18.0-enhance.12] - 2026-12-22

### 修复

- **登录失败（线路5域名失效）**：旧线路5 `www.cdn-mspjmapiproxy.xyz` 已不再返回 JM API，而是第三方 HTML 跳转页，导致登录与「每周必看」因响应非 JSON 解析失败。5 条内置线路全部换成 2026-12-22 实测可用（签名请求 `/week` 返回 code 200）的域名：
  - 线路1 `www.cdnbtd.cc`、线路2 `www.cdnutc.cc`、线路3 `www.cdnhth.net`、线路4 `www.cdnbea.net`、线路5 `www.cdngwc.net`
  - 已选线路5 的用户升级后会自动映射到新线路5域名，无需手动改配置
  - ⚠️ 近期用旧线路5 登录过的用户：登录表单曾发往该可疑域名，建议登录成功后修改 JM 密码

## [0.18.0-enhance.11] - 2026-09-04

### 优化

- **收藏夹 / 周刊页「已下载徽标」开关**：在「设置 → 下载设置 → 性能」里新增两个 checkbox
  - 收藏页显示已下载徽标
  - 周刊页显示已下载徽标
  - **默认关闭**：本地库存大（≥几百本）时，每次翻页/章节完成会触发 hashmap 匹配 + 前端连锁 sync IPC，阻塞 UI 主线程造成卡顿。徽标信息本来在「本地库存」模块里也有，所以默认关闭换取流畅。需要徽标可手动开启。

### 改动

- `src-tauri/src/config.rs`：新增 `favorite_show_downloaded_badge` / `weekly_show_downloaded_badge`（bool，默认 `false`）
- `src-tauri/src/types/get_favorite_result.rs` 与 `get_weekly_result.rs`：`from_resp_data` / `update_fields` 改为接收 `Option<&HashMap>`；新增 `sync_one()` 帮助方法统一遵守开关
- `src-tauri/src/commands.rs`：`get_synced_comic_in_favorite` / `get_synced_comic_in_weekly` 改为调用 `*Result::sync_one`
- `src/panes/ProgressesPane/ProgressesPane.vue`：watcher 用对应配置门控 `syncComicInFavorite` / `syncComicInWeekly`
- `src/dialogs/SettingsDialog/components/DownloadSettings.vue`：新增「性能」分类与两个 checkbox（含提示 tooltip）
- `src/bindings.ts`：类型同步
- 版本号 `0.18.0-enhance.10` → `0.18.0-enhance.11`
