#!/usr/bin/env bash
# 组装嵌入式 PostgreSQL + pgvector bundle → <target_home>/runtime/pg/（模型 A 服务包·WP-F.2）。
# connect_embedded（pg_embedded.rs）从 home/runtime/pg/bin/{initdb,postgres,pg_ctl} 读取并管理。
# bundle 可重定位（postgres 按二进制位置找 ../share、../lib）；initdb 用 --locale=C（已在代码）避免 locale 依赖。
#
# 用法：assemble_embedded_pg.sh <target_home> [pg_major=16]
# 前置（宇/构建机·Linux）：apt install postgresql-<maj> postgresql-<maj>-pgvector
set -euo pipefail
TARGET="${1:?usage: assemble_embedded_pg.sh <target_home> [pg_major]}"
PGMAJ="${2:-16}"
PGDIR="/usr/lib/postgresql/$PGMAJ"
SHAREDIR="/usr/share/postgresql/$PGMAJ"

[ -x "$PGDIR/bin/initdb" ] || { echo "ERR: postgresql-$PGMAJ 缺失 ($PGDIR) — apt install postgresql-$PGMAJ"; exit 1; }
[ -f "$PGDIR/lib/vector.so" ] || { echo "ERR: pgvector 缺失 — apt install postgresql-$PGMAJ-pgvector"; exit 1; }

B="$TARGET/runtime/pg"
mkdir -p "$B/bin" "$B/lib"
cp "$PGDIR/bin/"{initdb,postgres,pg_ctl,psql} "$B/bin/"
cp -r "$PGDIR/lib/."* "$B/lib/" 2>/dev/null || cp -r "$PGDIR/lib/"* "$B/lib/"   # 含 vector.so + 扩展库
rm -rf "$B/share"; cp -r "$SHAREDIR" "$B/share"                                 # bki/timezone/extension(含 vector.control+sql)

echo "OK: 嵌入式 pg+pgvector 已组装 → $B"
echo "  bin: $(ls "$B/bin" | tr '\n' ' ')"
echo "  pgvector: $(ls "$B/lib/vector.so" 2>/dev/null && echo present) / $(ls "$B/share/extension/vector.control" 2>/dev/null && echo control)"
