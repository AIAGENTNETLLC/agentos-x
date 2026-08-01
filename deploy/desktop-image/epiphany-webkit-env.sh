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

# E-20260802: first open may paint then second open whites with GPU path + bwrap.
# Factory default = software/llvmpipe unless AGENTOS_WEBKIT_ALLOW_GPU=1 (explicit opt-in).
# Cost: higher CPU (fan) on first paint; still better than permanent white screen.
_need_sw=1
if [ "${AGENTOS_WEBKIT_ALLOW_GPU:-0}" = "1" ]; then
  _need_sw=0
elif [ "${AGENTOS_WEBKIT_FORCE_LLVMPIPE:-0}" = "1" ]; then
  _need_sw=1
fi

if [ "$_need_sw" = "1" ]; then
  export LIBGL_ALWAYS_SOFTWARE=1
  export GALLIUM_DRIVER=llvmpipe
  export GSK_RENDERER=cairo
  export MESA_LOADER_DRIVER_OVERRIDE=llvmpipe
  export AGENTOS_WEBKIT_SW_PATH=1
fi

unset _need_sw _d _name 2>/dev/null || true
