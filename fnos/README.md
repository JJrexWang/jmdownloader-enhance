# JMComic Downloader fnOS 原生版

这是不套 Docker 的 fnOS 原生应用包：Rust `server` 二进制直接运行在 NAS 上，
通过 fnOS 统一网关的 Unix socket 提供 WebUI，入口为 `/app/jmdownloader/`。

## 运行方式

- 应用名：`jmdownloader`
- 架构：首版仅 x86_64（`platform=x86`），arm64 需另编二进制再出包
- 运行用户：应用专用用户 `jmdownloader`，不以 root 运行
- 配置与日志：应用私有数据目录（`TRIM_PKGVAR`）
- 默认下载目录：共享目录 `jmdownloader/漫画下载`
- 默认导出目录：共享目录 `jmdownloader/漫画导出`
- 自定义下载目录：安装或配置向导填写绝对路径；留空使用共享目录
- 入口鉴权：先过 fnOS 登录与统一网关，不额外开放 TCP 端口
- 卸载：下载与导出文件始终保留；私有配置可按卸载向导保留或删除

## 构建

先按飞牛开发者文档取得官方 `fnpack`，然后在仓库根目录执行：

```bash
FNPACK=/path/to/fnpack fnos/build-fpk.sh
```

脚本会：

1. 以 `vendored-openssl` 构建 release `server`，把 OpenSSL 静态编入；
2. 有 zig 时用 `zig cc -target x86_64-linux-gnu.2.31` 链接，降低 glibc 要求；
3. 组装 `dist/fnos/stage`（二进制、WebUI、图标、生命周期脚本、向导）；
4. 用 `fnpack build --nosign` 生成自用手动安装包；
5. 输出 `dist/fnos/jmdownloader-<version>-x86.fpk` 与 SHA-256。

无签名包手动安装时 fnOS 会提示未知发布者，这是自用包的正常表现；
不上架官方应用中心。
