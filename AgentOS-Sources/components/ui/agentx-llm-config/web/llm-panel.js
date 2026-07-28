/**
 * AgentOS · AgentX LLM panel (list-first) · 0.6.0
 * OAuth: login → user_code + open browser → poll(session_id) → authorized.
 * Never writes llm.json / tokens. Never asks for AGENTX_*_OAUTH_CLIENT_ID.
 *
 * Usage:
 *   AgentOsLlmPanel.mount(document.getElementById("page-llm"), { api, banner });
 *   api(method, path, body?) → Promise<json>
 */
(function (global) {
  "use strict";

  const PATH = {
    status: "/api/v1/ax/llm/status",
    presets: "/api/v1/ax/llm/presets",
    profiles: "/api/v1/ax/llm/profiles",
    enable: (id) => `/api/v1/ax/llm/profiles/${encodeURIComponent(id)}/enable`,
    del: (id) => `/api/v1/ax/llm/profiles/${encodeURIComponent(id)}`,
    test: "/api/v1/ax/llm/test",
    oauthLogin: "/api/v1/ax/llm/oauth/login",
    oauthPoll: "/api/v1/ax/llm/oauth/poll",
    oauthLogout: "/api/v1/ax/llm/oauth/logout",
  };

  const POLL_TIMEOUT_MS = 15 * 60 * 1000;

  function openBrowser(url) {
    if (!url) return false;
    try {
      if (global.AgentOsShell && typeof global.AgentOsShell.openExternal === "function") {
        const r = global.AgentOsShell.openExternal(url);
        // host may return false / {ok:false}
        if (r === false || (r && r.ok === false)) return false;
        return true;
      }
    } catch (_) {}
    try {
      const w = window.open(url, "_blank", "noopener,noreferrer");
      // WebView often blocks window.open → null
      return !!w;
    } catch (_) {
      return false;
    }
  }

  function pickLoginUrl(r) {
    return (
      (r && (r.login_url || r.verification_uri_complete || r.verification_uri)) || ""
    );
  }

  function humanize(err) {
    const raw = String(err || "");
    const low = raw.toLowerCase();
    if (
      /agentx_.*oauth_client_id|client_id missing|oauth_not_provisioned|oauth_client_id/.test(
        low
      )
    ) {
      return "登录暂时不可用（后端未就绪）。xAI / OpenAI 无需配置环境变量；请升级 agentx-api 后重试。";
    }
    if (
      low.includes("device_code_http") ||
      low.includes("auth.x.ai") ||
      low.includes("oauth2/device")
    ) {
      return "无法连接厂商授权服务（网络超时）。请检查能否访问 auth.x.ai；可复制链接在浏览器手动打开。";
    }
    if (low.includes("timeout") || low.includes("timed out") || low.includes("超时")) {
      return "登录请求超时（多为访问不了 xAI/OpenAI 授权网）。请检查网络/代理。";
    }
    if (low.includes("404")) {
      return "后端 LLM 接口未部署（需 oauth/login + oauth/poll）";
    }
    if (low.includes("connection refused") || low.includes("errno 111")) {
      return "连不上 agentx-api（127.0.0.1:18086）。请确认 systemctl is-active agentx-api 为 active 后重试。";
    }
    return raw
      .replace(/AGENTX_[A-Z0-9_*]+_OAUTH_CLIENT_ID/gi, "")
      .trim() || "操作失败";
  }

  function vendorHint(vendor) {
    const v = String(vendor || "").toLowerCase();
    if (v === "openai") return "在打开的网页输入本机显示的配对码并确认授权。";
    if (v === "xai") return "网页通常已带上配对码；登录账号后确认授权即可。";
    return "在浏览器打开网址，输入配对码并完成授权。";
  }

  function el(html) {
    const t = document.createElement("template");
    t.innerHTML = html.trim();
    return t.content.firstChild;
  }

  function esc(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  async function copyText(text) {
    const t = String(text || "");
    if (!t) return;
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(t);
        return;
      }
    } catch (_) {}
    try {
      const ta = document.createElement("textarea");
      ta.value = t;
      ta.style.position = "fixed";
      ta.style.left = "-9999px";
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
    } catch (_) {}
  }

  function mount(root, opts) {
    if (!root) throw new Error("AgentOsLlmPanel: root required");
    const api = opts.api;
    const banner = opts.banner || function () {};
    const onConfigured = opts.onConfigured || function () {};

    root.innerHTML = "";
    root.appendChild(
      el(`
      <div class="llm-root">
        <h2>模型配置</h2>
        <p class="hint" style="margin-bottom:10px">列表启用 · 预设添加 · API Key / OAuth 设备配对 · 不落密钥到界面</p>
        <div class="llm-status" id="llm-status-box"><strong>加载中…</strong></div>
        <div class="llm-toolbar">
          <select id="llm-preset-sel" title="预设"></select>
          <button type="button" class="primary" id="llm-btn-add">添加配置</button>
          <button type="button" id="llm-btn-refresh">刷新</button>
        </div>
        <div class="llm-list" id="llm-list"></div>
        <div class="llm-form hidden" id="llm-form">
          <h3 id="llm-form-title">添加 / 编辑</h3>
          <label>ID</label>
          <input id="llm-f-id" placeholder="deepseek" autocomplete="off"/>
          <label>名称</label>
          <input id="llm-f-name" placeholder="DeepSeek" autocomplete="off"/>
          <label>协议</label>
          <select id="llm-f-protocol">
            <option value="openai_chat">openai_chat</option>
            <option value="openai_responses">openai_responses</option>
            <option value="anthropic">anthropic</option>
          </select>
          <label>Base URL</label>
          <input id="llm-f-url" placeholder="https://api.example.com/v1"/>
          <label>模型（列表选择）</label>
          <select id="llm-f-model-choices"></select>
          <label>自定义模型 ID</label>
          <input id="llm-f-model" placeholder="model-id（可手填覆盖）"/>
          <label>鉴权</label>
          <select id="llm-f-auth">
            <option value="api_key">api_key</option>
            <option value="oauth">oauth</option>
          </select>
          <label>API Key（OAuth 可留空 · xAI/OpenAI 无需 client_id）</label>
          <input id="llm-f-key" type="password" placeholder="sk-… 或留空" autocomplete="off"/>
          <div class="row-btns">
            <button type="button" class="primary" id="llm-f-save">保存</button>
            <button type="button" id="llm-f-save-enable">保存并启用</button>
            <button type="button" id="llm-f-cancel">取消</button>
          </div>
        </div>
        <p class="llm-fb" id="llm-fb"></p>
        <div class="llm-oauth-mask hidden" id="llm-oauth-mask" role="dialog" aria-modal="true">
          <div class="llm-oauth-card">
            <h3>设备配对登录</h3>
            <p class="meta" id="llm-oauth-hint"></p>
            <p class="meta">配对码</p>
            <div class="llm-oauth-code" id="llm-oauth-code">—</div>
            <div class="row-btns">
              <button type="button" class="primary" id="llm-oauth-copy-code">复制码</button>
              <button type="button" id="llm-oauth-open">打开浏览器</button>
              <button type="button" id="llm-oauth-copy-url">复制链接</button>
            </div>
            <p class="meta" style="margin-top:10px">授权网址</p>
            <p class="llm-oauth-url" id="llm-oauth-url"></p>
            <p class="llm-fb" id="llm-oauth-status">等待授权…</p>
            <div class="row-btns">
              <button type="button" id="llm-oauth-cancel">取消</button>
            </div>
          </div>
        </div>
      </div>
    `)
    );

    const $ = (id) => root.querySelector("#" + id);
    let presets = [];
    let profiles = [];
    let editingId = null;
    let pollTimer = null;
    let pollAbort = false;
    let activeLoginUrl = "";
    let activeUserCode = "";

    
    function fillModelChoices(p) {
      const sel = $("llm-f-model-choices");
      if (!sel) return;
      sel.innerHTML = "";
      const choices = (p && p.model_choices) || [];
      const def = (p && p.model) || "";
      const list = choices.length ? choices.slice() : (def ? [def] : []);
      if (def && !list.includes(def)) list.unshift(def);
      list.forEach((m) => {
        if (!m) return;
        const o = document.createElement("option");
        o.value = m;
        o.textContent = m;
        if (m === def) o.selected = true;
        sel.appendChild(o);
      });
      if ($("llm-f-model") && def && !$("llm-f-model").value) $("llm-f-model").value = def;
    }

    function fb(msg) {
      const n = $("llm-fb");
      if (n) n.textContent = msg || "";
    }

    function stopPoll() {
      pollAbort = true;
      if (pollTimer) {
        clearTimeout(pollTimer);
        pollTimer = null;
      }
    }

    function hideOauth() {
      stopPoll();
      const m = $("llm-oauth-mask");
      if (m) m.classList.add("hidden");
    }

    function showOauth(login) {
      activeUserCode = login.user_code || "";
      activeLoginUrl = pickLoginUrl(login);
      $("llm-oauth-code").textContent = activeUserCode || "—";
      $("llm-oauth-url").textContent = activeLoginUrl || "（无网址 · 请用配对码）";
      $("llm-oauth-hint").textContent = vendorHint(login.vendor);
      $("llm-oauth-status").textContent = "等待授权…";
      $("llm-oauth-mask").classList.remove("hidden");
    }

    function fillPresets(list) {
      presets = list || [];
      const sel = $("llm-preset-sel");
      sel.innerHTML = "";
      const o0 = document.createElement("option");
      o0.value = "";
      o0.textContent = "选择预设…";
      sel.appendChild(o0);
      presets.forEach((p) => {
        const o = document.createElement("option");
        o.value = p.preset_id;
        o.textContent = `${p.name} (${p.auth})`;
        sel.appendChild(o);
      });
    }

    function applyPresetToForm(presetId) {
      const p = presets.find((x) => x.preset_id === presetId);
      if (!p) return;
      $("llm-f-id").value = (p.preset_id || "").replace(/_api$|_oauth$/g, "") || p.preset_id;
      if (String(p.preset_id || "").endsWith("_oauth")) {
        $("llm-f-id").value = $("llm-f-id").value + "_oauth";
      }
      $("llm-f-name").value = p.name || "";
      $("llm-f-protocol").value = p.protocol || "openai_chat";
      $("llm-f-url").value = p.base_url || "";
      fillModelChoices(p);
      $("llm-f-model").value = p.model || "";
      $("llm-f-auth").value = p.auth || "api_key";
      $("llm-f-key").value = "";
    }

    function showForm(show, title) {
      $("llm-form").classList.toggle("hidden", !show);
      if (title) $("llm-form-title").textContent = title;
    }

    function renderStatus(st) {
      const box = $("llm-status-box");
      if (!st || !st.configured) {
        box.innerHTML =
          "<strong>尚未配置模型</strong>请从预设添加配置并启用。对话需要可用凭证。";
        onConfigured(false);
        return;
      }
      const cred = st.has_credential ? "凭证就绪" : "凭证未就绪";
      box.innerHTML = `<strong>当前启用 · ${esc(st.enabled_name || st.enabled_profile_id || "—")}</strong>
        ${esc(st.auth)} · ${esc(st.model)} · ${esc(cred)}<br/>
        <span style="opacity:.85">${esc(st.base_url || "")}</span>`;
      onConfigured(!!st.has_credential);
    }

    function oauthMeta(p) {
      if (p.oauth_logged_in) return "OAuth 已登录";
      let s = "OAuth 未登录";
      // Do not steer users to env; provisioned=false = backend bug for xAI/OpenAI
      if (p.oauth_provisioned === false) s += " · （后端未就绪）";
      return s;
    }

    function renderList() {
      const list = $("llm-list");
      list.innerHTML = "";
      if (!profiles.length) {
        list.appendChild(el('<div class="llm-empty">还没有配置。选预设后点「添加配置」。</div>'));
        return;
      }
      profiles.forEach((p) => {
        const card = el(`
          <div class="llm-card ${p.enabled ? "enabled" : ""}" data-id="${esc(p.id)}">
            <div>
              <div class="title">${esc(p.name || p.id)}
                ${p.enabled ? '<span class="llm-badge on">启用中</span>' : ""}
                <span class="llm-badge">${esc(p.auth)}</span>
              </div>
              <div class="meta">
                ${esc(p.model)} · ${esc(p.protocol)}<br/>
                ${esc(p.base_url)}<br/>
                ${
                  p.auth === "oauth"
                    ? oauthMeta(p)
                    : p.has_api_key
                      ? "API Key 已配置"
                      : "API Key 未配置"
                }
              </div>
            </div>
            <div class="actions">
              ${p.enabled ? "" : '<button type="button" class="primary act-enable">启用</button>'}
              <button type="button" class="act-edit">编辑</button>
              <button type="button" class="act-test">测试</button>
              ${
                p.auth === "oauth"
                  ? p.oauth_logged_in
                    ? '<button type="button" class="act-oauth-out">登出</button>'
                    : '<button type="button" class="primary act-oauth-in">登录</button>'
                  : ""
              }
              <button type="button" class="danger act-del">删除</button>
            </div>
          </div>
        `);
        const id = p.id;
        card.querySelector(".act-enable")?.addEventListener("click", () => doEnable(id));
        card.querySelector(".act-edit")?.addEventListener("click", () => openEdit(p));
        card.querySelector(".act-test")?.addEventListener("click", () => doTest(id));
        card.querySelector(".act-del")?.addEventListener("click", () => doDelete(id));
        card.querySelector(".act-oauth-in")?.addEventListener("click", () => doOauthLogin(id));
        card.querySelector(".act-oauth-out")?.addEventListener("click", () => doOauthLogout(id));
        list.appendChild(card);
      });
    }

    async function reload() {
      fb("");
      try {
        const [st, pr, pf] = await Promise.all([
          api("GET", PATH.status).catch(() => null),
          api("GET", PATH.presets).catch(() => []),
          api("GET", PATH.profiles).catch(() => []),
        ]);
        fillPresets(Array.isArray(pr) ? pr : pr?.presets || []);
        profiles = Array.isArray(pf) ? pf : pf?.profiles || [];
        renderStatus(st);
        renderList();
      } catch (e) {
        fb(humanize(e.message || e));
        banner("模型配置加载失败：" + humanize(e.message || e), false);
      }
    }

    function openEdit(p) {
      editingId = p.id;
      $("llm-f-id").value = p.id;
      $("llm-f-id").readOnly = true;
      $("llm-f-name").value = p.name || "";
      $("llm-f-protocol").value = p.protocol || "openai_chat";
      $("llm-f-url").value = p.base_url || "";
      $("llm-f-model").value = p.model || "";
      $("llm-f-auth").value = p.auth || "api_key";
      $("llm-f-key").value = "";
      showForm(true, "编辑 · " + (p.name || p.id));
    }

    function openAdd() {
      editingId = null;
      $("llm-f-id").readOnly = false;
      const pid = $("llm-preset-sel").value;
      if (pid) applyPresetToForm(pid);
      else {
        $("llm-f-id").value = "";
        $("llm-f-name").value = "";
        $("llm-f-protocol").value = "openai_chat";
        $("llm-f-url").value = "";
        $("llm-f-model").value = "";
        $("llm-f-auth").value = "api_key";
        $("llm-f-key").value = "";
      }
      showForm(true, "添加配置");
    }

    async function saveProfile(enable) {
      const id = $("llm-f-id").value.trim();
      const name = $("llm-f-name").value.trim() || id;
      if (!id) {
        fb("请填写 ID");
        return;
      }
      const body = {
        id,
        name,
        protocol: $("llm-f-protocol").value,
        base_url: $("llm-f-url").value.trim(),
        model: ($("llm-f-model").value.trim() || ($("llm-f-model-choices") && $("llm-f-model-choices").value) || "").trim(),
        auth: $("llm-f-auth").value,
        enable: !!enable,
      };
      const preset = $("llm-preset-sel").value;
      if (preset && !editingId) body.preset_id = preset;
      const key = $("llm-f-key").value;
      if (key) body.api_key = key;
      try {
        await api("POST", PATH.profiles, body);
        banner(enable ? "已保存并启用" : "已保存", true);
        showForm(false);
        $("llm-f-key").value = "";
        await reload();
        if (body.auth === "oauth") {
          await doOauthLogin(id);
        }
      } catch (e) {
        const m = humanize(e.message);
        banner("保存失败：" + m, false);
        fb(m);
      }
    }

    async function doEnable(id) {
      try {
        await api("POST", PATH.enable(id), {});
        banner("已切换启用：" + id, true);
        await reload();
      } catch (e) {
        banner("启用失败：" + humanize(e.message), false);
      }
    }

    async function doTest(id) {
      fb("测试中…");
      try {
        const r = await api("POST", PATH.test, { profile_id: id });
        const ok = r && (r.ok === true || r.success === true || r.status === "ok");
        const msg = (r && (r.message || r.detail || r.error)) || (ok ? "连通正常" : JSON.stringify(r));
        fb(msg);
        banner(ok ? "测连接成功" : "测连接：" + msg, !!ok);
      } catch (e) {
        const m = humanize(e.message);
        fb(m);
        banner("测连接失败：" + m, false);
      }
    }

    async function doDelete(id) {
      if (!confirm("删除配置 " + id + "？")) return;
      try {
        await api("DELETE", PATH.del(id));
        banner("已删除 " + id, true);
        await reload();
      } catch (e) {
        banner("删除失败：" + humanize(e.message), false);
      }
    }

    function oauthIntervalSecs(obj) {
      const raw = obj && (obj.interval_secs != null ? obj.interval_secs : obj.interval);
      const base = Math.max(1, Number(raw) || 5);
      // 设备登录: interval + 3s buffer, floor 8s
      return Math.max(base + 3, 8);
    }

    function oauthPollOutcome(pr) {
      if (!pr) return "pending";
      const st = String(pr.status || pr.state || "").toLowerCase();
      const err = String(pr.error || "").toLowerCase();
      const msg = String(pr.message || "").toLowerCase();
      if (
        pr.ok === true ||
        ["authorized", "success", "ok", "complete", "logged_in", "authenticated"].includes(st)
      ) {
        return "ok";
      }
      if (["pending", "pending_user", "authorization_pending", "waiting"].includes(st)) {
        return "pending";
      }
      if (
        err === "authorization_pending" ||
        err === "pending" ||
        err === "slow_down" ||
        msg.includes("slow_down") ||
        msg.includes("pending")
      ) {
        return "pending";
      }
      if (st === "error" || st === "denied" || st === "expired" || st === "failed") {
        return "error";
      }
      if (err && !["", "authorization_pending", "pending", "slow_down"].includes(err)) {
        return "error";
      }
      return "pending";
    }

    async function doOauthLogin(id) {
      stopPoll();
      pollAbort = false;
      fb("正在连接厂商授权服务…");
      banner("正在连接厂商授权服务…", true);
      try {
        const r = await api("POST", PATH.oauthLogin, { profile_id: id });
        if (!r) throw new Error("login failed");
        // Live: pending_user + user_code, may set error only on hard fail
        if (
          r.error &&
          !r.user_code &&
          r.status !== "pending" &&
          r.status !== "pending_user"
        ) {
          throw new Error(r.message || r.error || "login failed");
        }
        const userCode = r.user_code || "";
        const loginUrl = pickLoginUrl(r);
        const sessionId = r.session_id || "";
        let interval = oauthIntervalSecs(r);
        const expMs = Math.max(60, Math.min(Number(r.expires_in) || 900, 1800)) * 1000;

        showOauth(r);
        const opened = r.open_browser !== false && loginUrl ? openBrowser(loginUrl) : false;
        if (!userCode && !sessionId && !loginUrl) {
          $("llm-oauth-status").textContent = "login 无配对信息";
          banner("登录响应缺少 user_code", false);
          return;
        }
        if (!opened && loginUrl) {
          $("llm-oauth-status").textContent =
            "未能自动打开浏览器 · 请点「打开浏览器」或复制链接";
        } else if (!loginUrl) {
          $("llm-oauth-status").textContent =
            "无浏览器环境 · 请用配对码在厂商设备页完成授权";
        } else {
          $("llm-oauth-status").textContent =
            "浏览器已打开 · 等待授权（配对码 " + userCode + "）";
        }
        banner("请在浏览器完成授权 · 配对码 " + userCode, true);
        fb("等待授权… 配对码 " + userCode);

        const deadline = Date.now() + expMs;
        const loop = async () => {
          if (pollAbort) return;
          if (Date.now() >= deadline) {
            const m = "OAuth 登录超时。请重新点登录。";
            $("llm-oauth-status").textContent = m;
            banner(m, false);
            fb(m);
            return;
          }
          const body = { profile_id: id };
          if (sessionId) body.session_id = sessionId;
          else if (r.device_code) body.device_code = r.device_code;
          let pr;
          try {
            pr = await api("POST", PATH.oauthPoll, body);
          } catch (e) {
            const em = String((e && e.message) || e || "").toLowerCase();
            if (
              !em.includes("pending") &&
              !em.includes("slow_down") &&
              !em.includes("authorization_pending")
            ) {
              // soft: keep polling for network blips; hard errors already thrown by api()
            }
            if (!pollAbort) pollTimer = setTimeout(loop, interval * 1000);
            return;
          }
          if (pollAbort) return;
          const outcome = oauthPollOutcome(pr);
          if (outcome === "ok") {
            hideOauth();
            banner("OAuth 登录成功", true);
            fb("已登录");
            await reload();
            return;
          }
          if (outcome === "error") {
            const m = humanize((pr && (pr.message || pr.error)) || "poll failed");
            $("llm-oauth-status").textContent = m;
            banner("OAuth 登录：" + m, false);
            fb(m);
            return;
          }
          if (pr && (pr.interval_secs != null || pr.interval != null)) {
            interval = oauthIntervalSecs(pr);
          }
          $("llm-oauth-status").textContent =
            "等待浏览器授权… 配对码 " + userCode;
          fb("等待浏览器授权… 配对码 " + userCode);
          pollTimer = setTimeout(loop, interval * 1000);
        };
        pollTimer = setTimeout(loop, interval * 1000);
      } catch (e) {
        hideOauth();
        const m = humanize(e.message);
        banner("OAuth 登录：" + m, false);
        fb(m);
      }
    }

    async function doOauthLogout(id) {
      try {
        await api("POST", PATH.oauthLogout, { profile_id: id });
        banner("已登出 OAuth", true);
        await reload();
      } catch (e) {
        banner("登出失败：" + humanize(e.message), false);
      }
    }

    $("llm-btn-add").onclick = openAdd;
    $("llm-btn-refresh").onclick = () => reload();
    $("llm-preset-sel").onchange = () => {
      if ($("llm-preset-sel").value) {
        openAdd();
        applyPresetToForm($("llm-preset-sel").value);
      }
    };
    $("llm-f-save").onclick = () => saveProfile(false);
    $("llm-f-save-enable").onclick = () => saveProfile(true);
    $("llm-f-cancel").onclick = () => showForm(false);

    $("llm-oauth-copy-code").onclick = () => {
      copyText(activeUserCode);
      $("llm-oauth-status").textContent = "配对码已复制";
    };
    $("llm-oauth-copy-url").onclick = () => {
      copyText(activeLoginUrl);
      $("llm-oauth-status").textContent = "链接已复制";
    };
    $("llm-oauth-open").onclick = () => {
      if (activeLoginUrl && openBrowser(activeLoginUrl)) {
        $("llm-oauth-status").textContent = "已再次打开浏览器";
      } else if (activeLoginUrl) {
        $("llm-oauth-status").textContent = "打开失败 · 请复制链接";
      }
    };
    $("llm-oauth-cancel").onclick = () => {
      hideOauth();
      fb("已取消登录");
    };

    reload();
    return { reload, hideOauth };
  }

  global.AgentOsLlmPanel = { mount, PATH };
})(typeof window !== "undefined" ? window : globalThis);
