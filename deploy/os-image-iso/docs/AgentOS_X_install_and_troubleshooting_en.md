# AgentOS X — Installation Guide + Troubleshooting

> Read this before installing. Pairs with the in-system **AgentOS X User Guide** (after install, at `/opt/agentx/docs/`, or just ask the agent "how do I use this?").
> Image version 1.0.2 · Download: https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2

---

## ⚠️ First: what this image is

A **USB / bare-metal installer ISO** — flash it to a USB stick → boot a real computer from it → install onto the disk.
It is **not a cloud disk image**: Alibaba Cloud / Tencent Cloud ECS **cannot install this ISO from the console** (it is a bare-metal installer, not a cloud-disk format). Use it on a real PC / industrial PC / mini-PC.

---

## 1. Installation

### Step 1 · Download + verify (always verify, to catch corruption)
Download `agentos-x-full.iso` (~1.3 GB) and verify its SHA256.
**The authoritative SHA256 is published on the release page** (it changes on every re-bake; trust the value on the release page):
https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2

- **Windows** (PowerShell): `Get-FileHash agentos-x-full.iso -Algorithm SHA256`
- **macOS**: `shasum -a 256 agentos-x-full.iso`
- **Linux**: `sha256sum agentos-x-full.iso`

If it doesn't match, the download is corrupt — download again.

### Step 2 · Flash to a USB stick (≥ 4 GB · erases the stick)
- **Cross-platform (recommended)**: [balenaEtcher](https://etcher.balena.io/) (GUI · Windows/Mac/Linux · pick ISO → pick USB → Flash).
- **Windows**: [Rufus](https://rufus.ie/) (select ISO · partition scheme GPT · target UEFI).
- **macOS / Linux** (command line · replace `/dev/diskN` with YOUR stick · **don't pick the wrong disk**):
  - macOS: `diskutil list` → `diskutil unmountDisk /dev/diskN` → `sudo dd if=agentos-x-full.iso of=/dev/rdiskN bs=4m`
  - Linux: `lsblk` → `sudo dd if=agentos-x-full.iso of=/dev/sdX bs=4M status=progress oflag=sync`

### Step 3 · Boot from the USB stick
1. Insert the stick, power on, and tap the boot-menu key (commonly F12 / F2 / Esc / Del — depends on your board).
2. Choose the USB stick (the entry prefixed "UEFI").
3. Can't get in? Enter BIOS/UEFI setup:
   - Disable **Secure Boot** (some machines require this).
   - Set boot mode to **UEFI** (not Legacy/CSM).
   - Move the USB stick to the top of the boot order.

### Step 4 · Install to disk (graphical installer)
The AgentOS X installer appears:
1. Choose language → choose target disk (**this erases that disk — pick the right one**; the USB stick itself cannot be selected as the target).
2. Confirm (a red warning page asks again).
3. Wait for the progress bar to reach 100% → done.

### Step 5 · Reboot → first-time setup
Remove the USB stick, reboot into the installed system's **first-time setup** (graphical):
1. **Network**: DHCP / static IP / WiFi.
2. **Time zone**.
3. **LLM**: enter your cloud large-model protocol / base_url / model / API key (the agent's brain).
4. **Identity activation**: register online, or offline mode.
5. **Office-suite license** (if you want the office suite · offline two-step activation):
   - The screen shows this machine's **hardware anchor** (a hex string) → copy it to our website to obtain a license → type it back.
   - Without a valid license, the office suite stays locked (the rest of the system works normally).

### Step 6 · Start using = talk to it
After setup you reach the conversation screen. Just tell the agent what you want in plain language (web search / office work / install software / collaboration). See the in-system User Guide for more.

---

## 2. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| **SHA256 doesn't match** | Corrupt download → re-download (different network/browser) |
| **USB flashing fails** | Try another tool (balenaEtcher is the most reliable) / another stick / stick ≥ 4 GB |
| **Won't boot from USB** | Pick the UEFI USB entry in the boot menu; in BIOS disable Secure Boot, set UEFI mode, put USB first in boot order |
| **Black / garbled screen after boot** | If the GPU lacks f16, it auto-falls back to CPU software rendering (expected · first frame still shows, a bit slower); make sure the monitor is on the right port (HDMI/DP); on old GPUs try another port/monitor |
| **Reboots back into the installer** | USB not removed / BIOS boot order still points to USB → remove the stick or put the hard disk first |
| **Can't connect in first-time setup** | WiFi: correct SSID/password; wired: cable + DHCP; static IP: correct gateway/DNS |
| **Agent won't respond / says "not configured"** | LLM not set up (protocol/base_url/model/key are all required); invalid key or no balance; no network |
| **Office suite won't open / "not activated"** | No valid license → do Step 5 offline two-step activation (hardware anchor → website → license → type back); a license is bound to the hardware anchor (one machine, one license), so it fails after moving to another machine |
| **Want to install on cloud ECS** | Not supported — this is a bare-metal installer ISO, not a cloud disk image. For cloud hosts, wait for a future "cloud disk image" format |

---

## 3. Data & security
- Your data stays **local** (the built-in database is self-contained · no cloud dependency).
- Office-suite data is **encrypted at rest**, with the key derived from your license — without a valid license, local office data cannot be read (anti-piracy).
- System upgrades go through OTA (signature-verified · downgrades rejected).

---

## 4. Need help
- After install, just ask the on-screen agent "how do I use this?" — it reads the User Guide and answers.
- Release / checksum: https://github.com/AIAGENTNETLLC/agentos-x/releases/tag/1.0.2
