# shellcheck shell=sh
# AgentOS X · WebKit/Epiphany runtime env (sourced by agentos-browser-launch)
# E-20260801-1: WebKit + nouveau/DMABUF often paints blank pages while net works.
# Factory: prefer stable software/compositing-off path unless user opts into GPU.

# Already set by caller wins (allow override).
: "${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:=1}"
: "${WEBKIT_DISABLE_COMPOSITING_MODE:=1}"
: "${WEBKIT_DISABLE_DMABUF_RENDERER:=1}"
: "${GDK_BACKEND:=x11}"
: "${GTK_A11Y:=none}"

export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS
export WEBKIT_DISABLE_COMPOSITING_MODE
export WEBKIT_DISABLE_DMABUF_RENDERER
export GDK_BACKEND
export GTK_A11Y

# Detect nouveau / known-bad GPU paths → force llvmpipe + cairo unless opt-out.
_need_sw=0
if [ "${AGENTOS_WEBKIT_FORCE_LLVMPIPE:-0}" = "1" ]; then
  _need_sw=1
elif [ "${AGENTOS_WEBKIT_ALLOW_GPU:-0}" = "1" ]; then
  _need_sw=0
else
  # kernel module name or DRM driver
  if [ -r /proc/modules ] && grep -q '^nouveau ' /proc/modules 2>/dev/null; then
    _need_sw=1
  fi
  if [ -d /sys/class/drm ]; then
    for _d in /sys/class/drm/*/device/driver; do
      [ -e "$_d" ] || continue
      _name=$(basename "$(readlink -f "$_d" 2>/dev/null)" 2>/dev/null || true)
      case "$_name" in
        nouveau) _need_sw=1 ;;
      esac
    done
  fi
  # glxinfo optional
  if command -v glxinfo >/dev/null 2>&1; then
    if glxinfo 2>/dev/null | grep -qiE 'nouveau|llvmpipe|softpipe'; then
      # If already llvmpipe, still keep compositing disabled (set above).
      if glxinfo 2>/dev/null | grep -qi 'nouveau'; then
        _need_sw=1
      fi
    fi
  fi
fi

if [ "$_need_sw" = "1" ]; then
  export LIBGL_ALWAYS_SOFTWARE=1
  export GALLIUM_DRIVER=llvmpipe
  export GSK_RENDERER=cairo
  export AGENTOS_WEBKIT_SW_PATH=1
fi

unset _need_sw _d _name 2>/dev/null || true
