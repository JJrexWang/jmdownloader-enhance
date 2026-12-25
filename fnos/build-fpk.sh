#!/bin/bash
# 构建 JMComic Downloader 的 fnOS 原生 FPK（首版仅 x86_64）。
# 用法：
#   fnos/build-fpk.sh
# 可选环境变量：
#   FNPACK=/path/to/fnpack   官方 fnpack 路径（默认从 PATH 找）
#   ZIG=/path/to/zig         用 zig cc 锁定 glibc 2.31，提高 NAS 兼容性
#   VERSION=0.18.0-18
#   SKIP_BUILD=1             复用已有 release 二进制，只重新组包
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${VERSION:-0.18.0-18}"
FNPACK="${FNPACK:-fnpack}"
DIST_DIR="${ROOT}/dist/fnos"
STAGE_DIR="${DIST_DIR}/stage"
TARGET_DIR="${ROOT}/src-tauri/target"
SERVER_BIN="${TARGET_DIR}/release/server"

export PATH="${HOME}/.cargo/bin:${PATH}"

if [ "${SKIP_BUILD:-0}" != "1" ]; then
  ZIG_BIN="${ZIG:-}"
  if [ -z "${ZIG_BIN}" ] && [ -x "${HOME}/tools/zig/zig" ]; then
    ZIG_BIN="${HOME}/tools/zig/zig"
  fi
  if [ -n "${ZIG_BIN}" ]; then
    # Rust 与 vendored OpenSSL 都经 zig cc 链接到 glibc 2.31，
    # 避免在较新 Ubuntu 上编出的二进制要求 NAS 没有的 glibc 符号。
    TOOL_DIR="${TARGET_DIR}/fnos-tools"
    mkdir -p "${TOOL_DIR}"
    # OpenSSL 等 C 构建会传 --target=x86_64-unknown-linux-gnu，zig 不认这个三元组，
    # 包装脚本先把这类参数滤掉，再统一指定 glibc 2.31 目标。
    for pair in "zig-cc cc" "zig-cxx c++"; do
      set -- ${pair}
      cat > "${TOOL_DIR}/$1" <<WRAP
#!/bin/bash
out=()
for a in "\$@"; do
  case "\$a" in
    --target=x86_64-unknown-linux-gnu|-target=x86_64-unknown-linux-gnu) ;;
    *) out+=("\$a") ;;
  esac
done
exec "${ZIG_BIN}" $2 -target x86_64-linux-gnu.2.31 "\${out[@]}"
WRAP
    done
    chmod 755 "${TOOL_DIR}/zig-cc" "${TOOL_DIR}/zig-cxx"
    export CC="${TOOL_DIR}/zig-cc"
    export CXX="${TOOL_DIR}/zig-cxx"
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="${TOOL_DIR}/zig-cc"
  fi
  cargo build --release --locked --bin server \
    --no-default-features --features vendored-openssl \
    --manifest-path "${ROOT}/src-tauri/Cargo.toml"
fi

if [ ! -x "${SERVER_BIN}" ]; then
  echo "找不到 server 二进制：${SERVER_BIN}" >&2
  exit 1
fi
rm -rf "${STAGE_DIR}"
mkdir -p "${DIST_DIR}" "${STAGE_DIR}/app/ui/images"
cp -a "${ROOT}/fnos/package/." "${STAGE_DIR}/"
cp "${SERVER_BIN}" "${STAGE_DIR}/app/server"
cp -a "${ROOT}/src-tauri/webui" "${STAGE_DIR}/app/webui"

# 图标统一从项目现有 icon.png 生成 64/256 两档。
python3 - "${ROOT}/src-tauri/icons/icon.png" "${STAGE_DIR}" <<'PY'
import sys
from pathlib import Path
from PIL import Image

source = Image.open(sys.argv[1]).convert("RGBA")
stage = Path(sys.argv[2])
for size, targets in {
    64: [stage / "ICON.PNG", stage / "app/ui/images/icon_64.png"],
    256: [stage / "ICON_256.PNG", stage / "app/ui/images/icon_256.png"],
}.items():
    icon = source.resize((size, size), Image.LANCZOS)
    for target in targets:
        target.parent.mkdir(parents=True, exist_ok=True)
        icon.save(target, format="PNG")
PY

# manifest 版本可由 VERSION 覆盖；其余字段以 fnos/package/manifest 为准。
python3 - "${STAGE_DIR}/manifest" "${VERSION}" <<'PY'
import re
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
text = re.sub(r"^version=.*$", f"version={sys.argv[2]}", text, flags=re.M)
path.write_text(text, encoding="utf-8", newline="\n")
PY

find "${STAGE_DIR}" -type d -exec chmod 755 {} +
find "${STAGE_DIR}" -type f -exec chmod 644 {} +
chmod 755 "${STAGE_DIR}/app/server" "${STAGE_DIR}"/cmd/*

if ! command -v "${FNPACK}" >/dev/null 2>&1 && [ ! -x "${FNPACK}" ]; then
  echo "组包目录已生成：${STAGE_DIR}" >&2
  echo "找不到官方 fnpack，请先按飞牛开发者文档下载，并用 FNPACK=/path/to/fnpack 指定。" >&2
  exit 1
fi

# 用时间标记识别本次生成的 FPK，避免误认旧包。
MARKER="${DIST_DIR}/.fnpack-start"
touch "${MARKER}"
# 自用手动安装包不签名；正式上架才需要开发者证书签名。
"${FNPACK}" build --nosign --directory "${STAGE_DIR}"
FPK_SRC="$(find "${STAGE_DIR}" "${DIST_DIR}" . -maxdepth 2 -type f -name '*.fpk' -newer "${MARKER}" -print 2>/dev/null | head -n 1)"
if [ -z "${FPK_SRC}" ]; then
  echo "fnpack 已执行，但没有找到生成的 .fpk 文件。" >&2
  exit 1
fi
FPK_OUT="${DIST_DIR}/jmdownloader-${VERSION}-x86.fpk"
if [ "$(realpath "${FPK_SRC}")" != "$(realpath -m "${FPK_OUT}")" ]; then
  cp "${FPK_SRC}" "${FPK_OUT}"
fi
sha256sum "${FPK_OUT}"
ls -lh "${FPK_OUT}"
