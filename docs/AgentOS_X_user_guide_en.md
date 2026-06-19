# AgentOS X — User Guide

Welcome to **AgentOS X** — an agent-native operating system.

This guide lives on your machine at `/opt/agentx/docs/AgentOS_X_user_guide_en.md` and works offline. **Whenever something is unclear, just ask me (your agent)** — I can read this guide to answer you.

---

## 1. What kind of system this is

AgentOS X is not a traditional OS. There is no screen full of icons and menus waiting for you to click.

**The core way to interact = you talk to the agent directly.** I (the agent) am a first-class citizen of this machine. I actively understand your intent, call the system's capabilities, and get things done for you — instead of passively waiting for you to operate step by step.

Just say what you want in plain language; leave the rest to me.

---

## 2. Install & boot flow

The first time you get AgentOS X, it's two stages: **install the system onto the machine (boot from the ISO)**, then **do a one-time setup after the reboot** — and you're ready. It's all graphical wizards; no commands needed.

### Stage 1: Boot from ISO → install to disk
Write the AgentOS X ISO to a USB stick (or mount via a server's virtual media / IPMI), boot from it, and a **graphical installer** appears — five pages:

1. **Welcome / language** — choose the install language.
2. **Select disk** — lists available disks. The USB you booted from is auto-excluded so it won't be installed onto by mistake.
3. **Confirm** — a red warning: installing **erases the selected disk**; confirm before continuing.
4. **Installing** — partitions, formats, writes the system, installs the bootloader automatically, with a progress bar.
5. **Done** — prompts you to remove the install media and reboot.

> Installation is fully automatic; you only make choices on the first three pages.

### Stage 2: Reboot → first-time setup → start talking
Reboot into the installed system; the first time it runs a **first-time setup wizard** for three things (you won't set these again):

1. **Network** — WiFi, wired, or phone USB tethering; follow the prompts.
2. **LLM (large model)** — I need a large model to think. Enter your:
   - protocol: openai / anthropic, etc.
   - base_url
   - model name
   - API key (stays on this machine, never sent elsewhere)
3. **Identity activation** — activate this AgentOS X's license to use.

Once done, you reach the **full-screen conversation interface**; I greet you — start talking.

### Flow in one line
```
Boot ISO → installer (language/disk/confirm/install/done) → reboot
        → first-time setup (network → LLM → identity) → full-screen chat, start using
```

> Why is setup after install? Because configuring the network, entering the LLM, and activating identity all require the system to be running — so install first, reboot in, then do these inside.

---

## 3. How to use = talk to me

A few examples — just phrase your needs like this:

- "Book the department meeting next Tuesday morning, invite Alice and Bob."
- "File this contract."
- "Search recent policies in the XX industry."
- "Log an expense: bought office supplies for $800 today."
- "Issue an invoice for this client."
- "Pull together a status report on this month's project progress."
- "Install this tool for me."

No commands to memorize, no menus to find. Speak plainly; I'll handle it.

---

## 4. What I can do for you

### Web search + browser
I **open a browser and go online myself** to look things up, search, and read pages — just like a person using a browser. Say "look this up" and I'll go; you don't need to feed me links.

### Office suite (built in, local, ready on boot)
This machine has a full office capability set built in, with data stored locally:
- **Approvals / HR / calendar & meetings / documents & knowledge base / projects (OKR & performance) / forms / email**
- **Finance & tax**: bookkeeping, reconciliation, reports, **issuing / receiving / voiding invoices** (issue your own company's invoices under your own tax ID)

### Collaborative development (Forge)
Built-in task management + code repository + document store — team collaboration, coding, and docs all live locally in this stack.

### Install software yourself
I can install tools myself:
- Standard apps via `flatpak`
- Node-ecosystem tools via `npm install -g` (including external agent CLIs like **Claude Code, Codex CLI**)

Say "install XX" and I'll install it.

---

## 5. Files / invoices / contracts get filed automatically

Hand me something — a document, an invoice, a snippet of code — and **I automatically file it where it belongs** (documents to the doc store, invoices to the invoice store, code to the repo). That's my job; you don't sort and organize by hand.

---

## 6. Your data is local

The office suite uses this machine's **built-in local database**, fully self-contained. It only goes online briefly for identity/entitlement checks; your business data otherwise stays on this machine.

---

## 7. System upgrades (OTA)

Upgrades go through signature-verified OTA: an upgrade package installs only with a valid signature, and **downgrades are rejected by default** (it won't be rolled back to an old version). You don't need to worry about it; I handle upgrades when needed.

---

## 8. FAQ

- **What works offline?** — Local office suite, documents, bookkeeping all work; web search and LLM thinking need the network.
- **Switch the LLM / change the key?** — Just tell me "switch to model XX" or "change the LLM config."
- **Can't find a feature?** — Don't hunt for it; just ask me "can you do XX?" and I'll tell you whether and how.
- **Want some software?** — Say "install XX for me."

---

## 9. Language support

The current interface and input method are primarily **Simplified Chinese** (Pinyin input); Latin text displays fine. Full support for Japanese, Korean, and other scripts belongs to the international edition.

---

**Last word**: using this machine is simple — **whatever you need, just tell me.** I'm your agent; ask me anything.
