#!/bin/bash
# fnOS 生命周期脚本共用逻辑：路径、向导值落盘与启动环境。
# 所有目录都优先使用 fnOS 注入的 TRIM_* 环境变量，不硬编码卷路径。

APP_NAME="jmdownloader"
APP_DEST="${TRIM_APPDEST:-/var/apps/${APP_NAME}/target}"
PKG_VAR="${TRIM_PKGVAR:-/var/apps/${APP_NAME}/var}"
PKG_ETC="${TRIM_PKGETC:-/var/apps/${APP_NAME}/etc}"
PATHS_FILE="${PKG_ETC}/paths.env"
LOG_FILE="${PKG_VAR}/app.log"
PID_FILE="${PKG_VAR}/supervisor.pid"
CHILD_PID_FILE="${PKG_VAR}/server.pid"
SOCKET_PATH="${APP_DEST}/app.sock"

log_msg() {
  mkdir -p "${PKG_VAR}" 2>/dev/null || true
  printf '%s - %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$1" >> "${LOG_FILE}" 2>/dev/null || true
}

fail_with_message() {
  log_msg "错误：$1"
  if [ -n "${TRIM_TEMP_LOGFILE:-}" ]; then
    printf '%s\n' "$1" > "${TRIM_TEMP_LOGFILE}" 2>/dev/null || true
  fi
  return 1
}

# TRIM_DATA_SHARE_PATHS 以冒号分隔，顺序与 config/resource 中声明一致：
# 第一个是漫画下载，第二个是漫画导出。
share_path() {
  local index="$1"
  local old_ifs="${IFS}"
  IFS=':'
  # shellcheck disable=SC2206
  local paths=(${TRIM_DATA_SHARE_PATHS:-})
  IFS="${old_ifs}"
  printf '%s' "${paths[${index}]:-}"
}

validate_download_dir() {
  local dir="$1"
  case "${dir}" in
    ""|"/"|"/etc"|"/etc/"*|"/usr"|"/usr/"*|"/bin"|"/bin/"*|"/sbin"|"/sbin/"*|"/proc"|"/proc/"*|"/sys"|"/sys/"*|"/dev"|"/dev/"*)
      fail_with_message "下载目录不安全或为空：${dir:-（空）}。请留空使用共享目录，或填写数据卷上的绝对路径。"
      return 1
      ;;
    /*) ;;
    *)
      fail_with_message "下载目录必须是绝对路径：${dir}"
      return 1
      ;;
  esac
  case "${dir}" in
    *$'\n'*|*$'\r'*)
      fail_with_message "下载目录不能包含换行符。"
      return 1
      ;;
  esac
}

# 安装/配置向导提交后，把最终路径保存到应用 etc 目录。
# cmd/main 每次启动都读这份文件，因此向导改路径后重启应用即可生效。
persist_wizard_paths() {
  local download_dir="${wizard_download_dir:-}"
  local export_dir=""

  if [ -z "${download_dir}" ]; then
    download_dir="$(share_path 0)"
    export_dir="$(share_path 1)"
  fi
  if [ -z "${download_dir}" ]; then
    download_dir="${PKG_VAR}/漫画下载"
  fi
  if [ -z "${export_dir}" ]; then
    # 自定义下载目录只授权了该目录本身，父目录未必可写；
    # 导出目录优先用共享目录，没有共享目录时才退到同级目录。
    export_dir="$(share_path 1)"
  fi
  if [ -z "${export_dir}" ]; then
    export_dir="$(dirname "${download_dir}")/漫画导出"
  fi

  validate_download_dir "${download_dir}" || return 1
  validate_download_dir "${export_dir}" || return 1
  mkdir -p "${PKG_ETC}" "${PKG_VAR}" "${download_dir}" "${export_dir}" || {
    fail_with_message "无法创建下载或导出目录：${download_dir}。自定义目录需先在应用设置里授权该目录，再到配置向导填写；首次安装请留空使用共享目录。"
    return 1
  }
  {
    printf 'JM_DOWNLOADS_DIR=%q\n' "${download_dir}"
    printf 'JM_EXPORT_DIR=%q\n' "${export_dir}"
  } > "${PATHS_FILE}.tmp"
  chmod 600 "${PATHS_FILE}.tmp"
  mv "${PATHS_FILE}.tmp" "${PATHS_FILE}"
  log_msg "下载目录已保存：${download_dir}；导出目录：${export_dir}"
}

load_paths() {
  if [ -f "${PATHS_FILE}" ]; then
    # paths.env 由 persist_wizard_paths 用 %q 生成，只含两个目录变量。
    # shellcheck disable=SC1090
    . "${PATHS_FILE}"
  fi
  if [ -z "${JM_DOWNLOADS_DIR:-}" ]; then
    JM_DOWNLOADS_DIR="$(share_path 0)"
  fi
  if [ -z "${JM_EXPORT_DIR:-}" ]; then
    JM_EXPORT_DIR="$(share_path 1)"
  fi
  if [ -z "${JM_DOWNLOADS_DIR:-}" ]; then
    JM_DOWNLOADS_DIR="${PKG_VAR}/漫画下载"
  fi
  if [ -z "${JM_EXPORT_DIR:-}" ]; then
    JM_EXPORT_DIR="$(dirname "${JM_DOWNLOADS_DIR}")/漫画导出"
  fi
  export JM_DOWNLOADS_DIR JM_EXPORT_DIR
}

prepare_runtime_dirs() {
  load_paths
  mkdir -p "${PKG_VAR}" "${PKG_ETC}" "${JM_DOWNLOADS_DIR}" "${JM_EXPORT_DIR}" || {
    fail_with_message "无法创建应用或下载目录，请检查共享目录与授权。"
    return 1
  }
  chmod 700 "${PKG_VAR}" 2>/dev/null || true
  # 打包/安装后文件权限可能偏紧；确保应用专用用户能执行二进制、读取 WebUI。
  chmod 755 "${APP_DEST}/server" 2>/dev/null || true
  find "${APP_DEST}/webui" "${APP_DEST}/ui" -type d -exec chmod 755 {} + 2>/dev/null || true
  find "${APP_DEST}/webui" "${APP_DEST}/ui" -type f -exec chmod 644 {} + 2>/dev/null || true
}
