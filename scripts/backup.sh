#!/usr/bin/env bash
# CBM 平台备份脚本（V1.3）。
#
# 用法（cron 每日）:
#   CBM_DB_URL=sqlite:///var/lib/cbm/cbm_admin.db?mode=rwc \
#   CBM_CACHE_DIR=/var/lib/cbm/cache \
#   ./scripts/backup.sh /var/backups/cbm 14
#
# 备份内容:
#   - 管理库（sqlite：VACUUM INTO 一致性快照；MySQL/PG 走 mysqldump/pg_dump 分支）
#   - 图谱库目录（每个项目的 *.db / *.db.zst 打包）
# 保留期：最近 N 天（默认 14），更早的备份自动删除。
set -euo pipefail

BACKUP_DIR="${1:-./backups}"
RETAIN_DAYS="${2:-14}"
CACHE_DIR="${CBM_CACHE_DIR:-./cache}"
DB_URL="${CBM_DB_URL:-}"
TS="$(date +%Y%m%d-%H%M%S)"
DEST="${BACKUP_DIR}/${TS}"
mkdir -p "${DEST}"

echo "[cbm-backup] → ${DEST}"

# 1. 管理库
if [[ "${DB_URL}" == sqlite://* ]]; then
  SQLITE_PATH="${DB_URL#sqlite://}"
  SQLITE_PATH="${SQLITE_PATH%%\?*}"   # 去掉 ?mode=rwc
  if [[ -f "${SQLITE_PATH}" ]]; then
    echo "[cbm-backup] sqlite VACUUM INTO → admin.db"
    sqlite3 "${SQLITE_PATH}" "VACUUM INTO '${DEST}/admin.db'"
  else
    echo "[cbm-backup] WARN: 管理库文件不存在: ${SQLITE_PATH}" >&2
  fi
elif [[ "${DB_URL}" == mysql://* ]]; then
  echo "[cbm-backup] mysqldump → admin.sql"
  mysqldump "${DB_URL}" > "${DEST}/admin.sql"
elif [[ "${DB_URL}" == postgres://* ]] || [[ "${DB_URL}" == postgresql://* ]]; then
  echo "[cbm-backup] pg_dump → admin.sql"
  pg_dump "${DB_URL}" -f "${DEST}/admin.sql"
else
  echo "[cbm-backup] WARN: 未配置 CBM_DB_URL，跳过管理库备份" >&2
fi

# 2. 图谱库目录
if [[ -d "${CACHE_DIR}" ]]; then
  echo "[cbm-backup] tar 图谱库目录 → graphs.tar.gz"
  tar -C "${CACHE_DIR}" -czf "${DEST}/graphs.tar.gz" .
else
  echo "[cbm-backup] WARN: 图谱库目录不存在: ${CACHE_DIR}" >&2
fi

# 3. 清理保留期外的备份
find "${BACKUP_DIR}" -mindepth 1 -maxdepth 1 -type d -mtime "+${RETAIN_DAYS}" -exec rm -rf {} +

echo "[cbm-backup] 完成（保留 ${RETAIN_DAYS} 天）"
