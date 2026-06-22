#!/usr/bin/env bash
# 组装真自包含、可重定位的嵌入式 PostgreSQL + pgvector bundle → <target_home>/runtime/pg/。
#
# 自包含设计（关键·不靠 host 装 PG、不靠 ISO 软链兜）：
#   1. 保留编译期目录树：bundle 内复刻 usr/lib/postgresql/$MAJ/{bin,lib} 与
#      usr/share/postgresql/$MAJ。postgres/initdb 的 get_share_path/pkglibdir 是按
#      编译期 bindir↔sharedir/pkglibdir 的相对偏移（../../../../share/postgresql/$MAJ、
#      ../lib）从二进制实际位置算的——只要保留这棵 usr/ 树，偏移就能落回 bundle 内，
#      无需 -L、无需软链、无需 host 装 postgresql-$MAJ。
#   2. 运行时库自带：ldd 解析 initdb/postgres/pg_ctl/psql + vector.so 的 NEEDED 共享库，
#      除 glibc 核心 + 动态加载器外全部拷进 runtime/pg/runtimelibs/。消费方
#      （pg_embedded.rs connect_embedded / pg-init.sh）spawn 时设
#      LD_LIBRARY_PATH=runtimelibs:usr/lib/postgresql/$MAJ/lib，minbase rootfs 即可起。
#      （glibc/loader 刻意不带：与目标机加载器版本耦合，带了反而炸。)
#
# initdb 用 --locale=C（已在 pg_embedded.rs / pg-init.sh）避免 locale 依赖。
#
# 用法：assemble_embedded_pg.sh <target_home> [pg_major=16]
# 前置（宇/构建机·Linux）：apt install postgresql-<maj> postgresql-<maj>-pgvector
set -euo pipefail
TARGET="${1:?usage: assemble_embedded_pg.sh <target_home> [pg_major]}"
PGMAJ="${2:-16}"
PGLIBDIR="/usr/lib/postgresql/$PGMAJ"        # bin + lib(pkglibdir·vector.so)
PGSHAREDIR="/usr/share/postgresql/$PGMAJ"    # bki/timezone/extension(vector.control+sql)

[ -x "$PGLIBDIR/bin/initdb" ] || { echo "ERR: postgresql-$PGMAJ 缺失 ($PGLIBDIR) — apt install postgresql-$PGMAJ"; exit 1; }
[ -f "$PGLIBDIR/lib/vector.so" ] || { echo "ERR: pgvector 缺失 — apt install postgresql-$PGMAJ-pgvector"; exit 1; }

B="$TARGET/runtime/pg"
rm -rf "$B"
mkdir -p "$B/usr/lib/postgresql/$PGMAJ" "$B/usr/share/postgresql/$PGMAJ" "$B/runtimelibs"

# ── 1. 保留编译期 usr/ 树（相对偏移可重定位）──────────────────────────────────
cp -a "$PGLIBDIR/bin"   "$B/usr/lib/postgresql/$PGMAJ/bin"
mkdir -p "$B/usr/lib/postgresql/$PGMAJ/lib"
cp -a "$PGLIBDIR/lib/." "$B/usr/lib/postgresql/$PGMAJ/lib/"
cp -a "$PGSHAREDIR/." "$B/usr/share/postgresql/$PGMAJ/"

# ── 2. 收集运行时库（ldd·除 glibc 核心 + 加载器）─────────────────────────────
# glibc 核心 + 动态加载器：与目标机加载器耦合，不带（minbase/任何 Linux 必有）。
GLIBC_RE='^(ld-linux.*|ld\.so.*|libc|libm|libdl|libpthread|librt|libresolv|libnss_.*|libBrokenLocale|libanl|libutil|libcrypt)\.so'
SCAN_BINS=(
  "$B/usr/lib/postgresql/$PGMAJ/bin/initdb"
  "$B/usr/lib/postgresql/$PGMAJ/bin/postgres"
  "$B/usr/lib/postgresql/$PGMAJ/bin/pg_ctl"
  "$B/usr/lib/postgresql/$PGMAJ/bin/psql"
  "$B/usr/lib/postgresql/$PGMAJ/lib/vector.so"
)
declare -A SEEN=()
for bin in "${SCAN_BINS[@]}"; do
  [ -e "$bin" ] || continue
  while read -r name _arrow path _addr; do
    # ldd 行形如：  libxml2.so.2 => /usr/lib/x86_64-linux-gnu/libxml2.so.2 (0x...)
    [ -n "${path:-}" ] && [ -f "$path" ] || continue
    base="$(basename "$name")"
    [[ "$base" =~ $GLIBC_RE ]] && continue
    [ -n "${SEEN[$base]:-}" ] && continue
    SEEN[$base]=1
    cp -aL "$path" "$B/runtimelibs/$base"
  done < <(ldd "$bin" 2>/dev/null)
done

NLIBS="$(ls "$B/runtimelibs" 2>/dev/null | wc -l | tr -d ' ')"
echo "OK: 真自包含嵌入式 pg+pgvector 已组装 → $B"
echo "  bin        : $(ls "$B/usr/lib/postgresql/$PGMAJ/bin" | tr '\n' ' ')"
echo "  bki        : $([ -f "$B/usr/share/postgresql/$PGMAJ/postgres.bki" ] && echo present || echo MISSING)"
echo "  pgvector   : $([ -f "$B/usr/lib/postgresql/$PGMAJ/lib/vector.so" ] && echo so) / $([ -f "$B/usr/share/postgresql/$PGMAJ/extension/vector.control" ] && echo control)"
echo "  runtimelibs: $NLIBS 个共享库（自带·不依赖 host PG/系统 libpq）"
