#!/bin/sh
# Shared message helper for agentos-ota-* scripts (source this file).
# Usage: . ota-i18n.sh ; ota_msg source_missing
ota_lang_zh() {
  case "${LANG:-}${LC_ALL:-}${LANGUAGE:-}" in
    *zh*|*ZH*) return 0 ;;
    *) return 1 ;;
  esac
}

ota_msg() {
  key="$1"
  if ota_lang_zh; then
    case "$key" in
      status_ok) echo "状态：可查询（agentx-api）" ;;
      check_ok) echo "检查完成：有更新或已是最新" ;;
      source_missing) echo "更新源未发布：CDN 无 latest.json（正确阻塞态，非系统故障）" ;;
      check_err) echo "检查失败：无法访问 agentx-api 或网络错误" ;;
      apply_ok) echo "更新已完成" ;;
      apply_blocked) echo "应用被阻塞：更新源未就绪或需确认" ;;
      curl_required) echo "需要 curl" ;;
      need_admin) echo "需要管理员权限：将请求确认（优先无密码 sudo -n；否则 pkexec）" ;;
      starting|checking|downloading|applying|applying_ui|elevating|completed|failed|blocked) ;;
      *) echo "$key" ;;
    esac
  else
    case "$key" in
      status_ok) echo "status: ok (agentx-api)" ;;
      check_ok) echo "check complete: update available or up to date" ;;
      source_missing) echo "source missing: no CDN latest.json (correct blocked state)" ;;
      check_err) echo "check failed: agentx-api or network error" ;;
      apply_ok) echo "apply completed" ;;
      apply_blocked) echo "apply blocked: source not ready or needs confirm" ;;
      curl_required) echo "curl required" ;;
      need_admin) echo "administrator required: prefer sudo -n, else pkexec (UI stays open)" ;;
      starting|checking|downloading|applying|applying_ui|elevating|completed|failed|blocked) ;;
      *) echo "$key" ;;
    esac
  fi
}
