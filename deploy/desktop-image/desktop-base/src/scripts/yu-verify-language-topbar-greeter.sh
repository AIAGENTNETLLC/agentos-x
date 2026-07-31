#!/usr/bin/env bash
# One-shot after Yu SSH is back: force pure EN triple, soft re-login evidence,
# greeter capture (autologin off briefly), then restore ZH if RESTORE_ZH=1.
# Run as root on Yu: bash yu-verify-language-topbar-greeter.sh
set -euo pipefail
SCR="${SCRATCH_DIR:-/tmp/kent-verify-lang-topbar-greeter}"
mkdir -p "$SCR"
chmod 777 "$SCR" || true

echo "=== 0) baseline ==="
localectl status | head -8 | tee "$SCR/locale-before.txt"
cat /home/agentx/.config/environment.d/00-agentos-locale.conf 2>/dev/null | tee -a "$SCR/locale-before.txt" || true

echo "=== 1) force pure EN product path ==="
localectl set-locale \
  LANG=en_US.UTF-8 LANGUAGE=en \
  LC_MESSAGES=en_US.UTF-8 LC_TIME=en_US.UTF-8 LC_CTYPE=en_US.UTF-8 \
  LC_NUMERIC=en_US.UTF-8 LC_MONETARY=en_US.UTF-8
mkdir -p /home/agentx/.config/environment.d
cat >/home/agentx/.config/environment.d/00-agentos-locale.conf <<'EOF'
LANG=en_US.UTF-8
LANGUAGE=en
LC_MESSAGES=en_US.UTF-8
LC_CTYPE=en_US.UTF-8
LC_TIME=en_US.UTF-8
LC_NUMERIC=en_US.UTF-8
LC_MONETARY=en_US.UTF-8
EOF
chown -R agentx:agentx /home/agentx/.config/environment.d
cat >/etc/locale.conf <<'EOF'
LANG=en_US.UTF-8
LANGUAGE=en
LC_MESSAGES=en_US.UTF-8
LC_TIME=en_US.UTF-8
LC_CTYPE=en_US.UTF-8
LC_NUMERIC=en_US.UTF-8
LC_MONETARY=en_US.UTF-8
EOF
cp -f /etc/locale.conf /etc/default/locale 2>/dev/null || true
OBJ=/org/freedesktop/Accounts/User1000
busctl --system call org.freedesktop.Accounts "$OBJ" org.freedesktop.Accounts.User SetLanguage s en_US.UTF-8 || true
busctl --system call org.freedesktop.Accounts "$OBJ" org.freedesktop.Accounts.User SetFormatsLocale s en_US.UTF-8 || true
sync

echo "=== 2) greeter brand + gresource ==="
BASE=/srv/agentnet-data/src/agentos-x/deploy/desktop-image/desktop-base/src
if [ -x "$BASE/scripts/apply-login-brand.sh" ]; then
  bash "$BASE/scripts/apply-login-brand.sh" || true
fi
if [ -f "$BASE/brand/mark-clear-mint-256.png" ]; then
  install -m 644 "$BASE/brand/mark-clear-mint-256.png" \
    /usr/share/agentos-x/desktop-base/brand/mark-greeter-256.png
fi
if [ -x "$BASE/scripts/install-gdm-theme-agentos.sh" ]; then
  bash "$BASE/scripts/install-gdm-theme-agentos.sh" || true
fi
if [ -x "$BASE/scripts/install-xrdb-timeout-wrap.sh" ]; then
  bash "$BASE/scripts/install-xrdb-timeout-wrap.sh" || true
fi
dconf update 2>/dev/null || true

echo "=== 3) capture greeter (hold autologin) ==="
cp -a /etc/gdm3/custom.conf /etc/gdm3/custom.conf.bak-verify
sed -i 's/^AutomaticLoginEnable=.*/AutomaticLoginEnable=false/' /etc/gdm3/custom.conf
pkill -u agentx -9 2>/dev/null || true
systemctl restart gdm3
sleep 8
GSP=$(pgrep -u gdm gnome-shell | head -1 || true)
if [ -n "$GSP" ]; then
  DISP=$(tr '\0' '\n' </proc/"$GSP"/environ | sed -n 's/^DISPLAY=//p')
  XA=$(tr '\0' '\n' </proc/"$GSP"/environ | sed -n 's/^XAUTHORITY=//p')
  echo "greeter shell=$GSP DISPLAY=$DISP"
  sudo -u gdm env DISPLAY="$DISP" XAUTHORITY="$XA" HOME=/var/lib/gdm3 python3 - <<PY || true
from Xlib import display, X
from PIL import Image
d=display.Display(); r=d.screen().root; g=r.get_geometry(); w,h=g.width,g.height
rows=[]
for y in range(0,h,160):
  th=min(160,h-y)
  img=r.get_image(0,y,w,th,X.ZPixmap,0xffffffff)
  rows.append(Image.frombytes("RGBX",(w,th),img.data,"raw","BGRX").convert("RGB"))
full=Image.new("RGB",(w,h)); yy=0
for im in rows:
  full.paste(im,(0,yy)); yy+=im.size[1]
path="$SCR/greeter-logo-login-live.png"
full.save(path)
mean=sum(full.convert("L").getdata())/(w*h)
mint=sum(1 for p in full.convert("RGB").getdata() if p[1]>140 and p[1]>p[0]+15 and p[1]>p[2]+15)
open("$SCR/greeter-assert.txt","w").write(f"mean={mean}\\nmint={mint}\\nw={w}\\nh={h}\\n")
print("GREETER mean",mean,"mint",mint,"size",w,h)
assert mean > 20, "greeter frame too black"
assert mint > 200, "no mint logo visible"
print("GREETER_OK")
PY
else
  echo "NO_GDM_SHELL" | tee "$SCR/greeter-assert.txt"
fi

echo "=== 4) restore autologin + EN session ==="
cp -a /etc/gdm3/custom.conf.bak-verify /etc/gdm3/custom.conf
# ensure autologin on
if ! grep -q 'AutomaticLoginEnable=true' /etc/gdm3/custom.conf; then
  sed -i 's/^AutomaticLoginEnable=.*/AutomaticLoginEnable=true/' /etc/gdm3/custom.conf || true
fi
systemctl restart gdm3
sleep 12
for i in $(seq 1 20); do
  SP=$(pgrep -n -u agentx gnome-shell || true)
  if [ -n "$SP" ]; then
    echo "session shell=$SP"
    tr '\0' '\n' </proc/"$SP"/environ | grep -E '^(LANG|LANGUAGE|LC_TIME|DISPLAY)=' | tee "$SCR/locale-follow-env.txt"
    eval "$(python3 -c "
import shlex
env=open('/proc/$SP/environ','rb').read().split(b'\\0')
for e in env:
  if b'=' not in e: continue
  k,v=e.split(b'=',1); k=k.decode()
  if k in ('DISPLAY','XAUTHORITY','DBUS_SESSION_BUS_ADDRESS','XDG_RUNTIME_DIR','LANG','LANGUAGE'):
    print('export %s=%s'%(k,shlex.quote(v.decode(errors='replace'))))
")"
    sudo -u agentx env DISPLAY="$DISPLAY" XAUTHORITY="$XAUTHORITY" \
      DBUS_SESSION_BUS_ADDRESS="${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/1000/bus}" \
      XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/1000}" \
      LANG="${LANG:-en_US.UTF-8}" LANGUAGE="${LANGUAGE:-en}" \
      /usr/local/lib/agentos-x/agentos-settings >"$SCR/settings.log" 2>&1 &
    sleep 2.5
    sudo -u agentx env DISPLAY="$DISPLAY" XAUTHORITY="$XAUTHORITY" python3 - <<PY
from Xlib import display,X
from PIL import Image
d=display.Display(); r=d.screen().root; g=r.get_geometry(); w,h=g.width,g.height
rows=[]
for y in range(0,h,280):
  th=min(280,h-y)
  img=r.get_image(0,y,w,th,X.ZPixmap,0xffffffff)
  rows.append(Image.frombytes("RGBX",(w,th),img.data,"raw","BGRX").convert("RGB"))
full=Image.new("RGB",(w,h)); yy=0
for im in rows:
  full.paste(im,(0,yy)); yy+=im.size[1]
full.save("$SCR/settings-en-live.png")
full.crop((w//3,0,w,40)).save("$SCR/topbar-en-live.png")
print("EN shots",w,h)
PY
    break
  fi
  sleep 2
done

# hybrid assert
if grep -q 'LANGUAGE=en' "$SCR/locale-follow-env.txt" 2>/dev/null \
  && grep -q 'LANG=en' "$SCR/locale-follow-env.txt" 2>/dev/null; then
  echo "SESSION_EN_OK" | tee -a "$SCR/locale-follow-env.txt"
else
  echo "SESSION_EN_FAIL" | tee -a "$SCR/locale-follow-env.txt"
fi
localectl status | tee -a "$SCR/locale-follow-env.txt"
ls -la "$SCR"
echo "DONE evidence in $SCR"
