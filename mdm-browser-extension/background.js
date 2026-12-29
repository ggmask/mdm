// MDM Browser Extension — Standalone Background Worker (Chromium & Firefox MV3)
const api = typeof browser !== "undefined" ? browser : chrome;

const DEFAULT_SETTINGS = {
  enabled: true,
  port: "",
  token: "",
  extensions: [
    "7z", "aac", "apk", "appimage", "avi", "bin", "bz2", "deb", "dmg",
    "exe", "flac", "gz", "img", "iso", "m4a", "m4v", "mkv", "mov", "mp3",
    "mp4", "msi", "msix", "ogg", "opus", "pdf", "pkg", "rar", "rpm", "tar",
    "tgz", "torrent", "wav", "webm", "xz", "zip", "zst"
  ],
  excludedSites: ["*.update.microsoft.com", "*.windowsupdate.com", "accounts.google.com"],
  minSizeKb: 0,
  bypassKey: "Alt",
  holdToCapture: false,
  videoButton: true,
  shareCookies: true
};

// Per-tab sniffed streams map: tabId -> Map<url, {url, kind, mime, title}>
const tabStreams = new Map();
let lastModifierState = { key: null, at: 0 };

async function getSettings() {
  const stored = await api.storage.local.get("mdmSettings");
  return { ...DEFAULT_SETTINGS, ...(stored.mdmSettings || {}) };
}

async function saveSettings(patch) {
  const current = await getSettings();
  const next = { ...current, ...patch };
  await api.storage.local.set({ mdmSettings: next });
  updateBadge(null);
  return next;
}

function getBaseUrl(settings) {
  const port = String(settings.port || "").trim();
  if (!port || !/^\d+$/.test(port)) return null;
  return `http://127.0.0.1:${port}`;
}

async function checkConnection(settings) {
  const base = getBaseUrl(settings);
  if (!base || !settings.token) {
    return { ok: false, error: "Set IPC port & token in Options (from MDM Settings → Advanced)." };
  }
  try {
    const resp = await fetch(`${base}/v1/browser/hello`, {
      method: "GET",
      headers: { Authorization: `Bearer ${settings.token}` }
    });
    const data = await resp.json().catch(() => ({}));
    if (!resp.ok) {
      return { ok: false, error: data.error || `HTTP ${resp.status}` };
    }
    return { ok: true, data };
  } catch (err) {
    return { ok: false, error: `Cannot reach MDM at ${base}: ${err.message}` };
  }
}

async function collectCookies(urlStr, enabled) {
  if (!enabled) return "";
  try {
    const list = await api.cookies.getAll({ url: urlStr });
    if (!Array.isArray(list) || list.length === 0) return "";
    return list.map((c) => `${c.name}=${c.value}`).join("; ");
  } catch {
    return "";
  }
}

async function sendToMdm({ url, filename, referrer, kind = "direct", autoStart = true }) {
  const settings = await getSettings();
  const base = getBaseUrl(settings);
  if (!base || !settings.token) {
    return { ok: false, error: "Extension not paired with MDM. Open Options to enter Port & Token." };
  }
  const cookies = kind === "direct" ? await collectCookies(url, settings.shareCookies) : "";
  try {
    const resp = await fetch(`${base}/v1/browser/download`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${settings.token}`
      },
      body: JSON.stringify({
        url,
        filename: filename || undefined,
        referrer: referrer || undefined,
        cookies: cookies || undefined,
        userAgent: navigator.userAgent,
        kind,
        autoStart
      })
    });
    const data = await resp.json().catch(() => ({}));
    if (!resp.ok) {
      return { ok: false, error: data.error || `HTTP ${resp.status}` };
    }
    return { ok: true, data };
  } catch (err) {
    return { ok: false, error: err.message };
  }
}

function hostMatchesPattern(host, pattern) {
  const h = host.toLowerCase();
  const p = pattern.trim().toLowerCase();
  if (!p) return false;
  if (p.startsWith("*.")) {
    const suffix = p.slice(1);
    return h.endsWith(suffix) || h === p.slice(2);
  }
  return h === p;
}

function shouldCapture(item, settings) {
  if (!settings.enabled || !item.url) return false;
  if (!/^https?:|^ftp:/i.test(item.url)) return false;

  let parsed;
  try {
    parsed = new URL(item.url);
  } catch {
    return false;
  }
  if (parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost") {
    return false;
  }
  if (settings.excludedSites.some((pat) => hostMatchesPattern(parsed.hostname, pat))) {
    return false;
  }

  // Bypass / hold-to-capture key handling
  const keyActive =
    settings.bypassKey !== "None" &&
    lastModifierState.key === settings.bypassKey &&
    Date.now() - lastModifierState.at < 3500;
  if (settings.holdToCapture && !keyActive) return false;
  if (!settings.holdToCapture && keyActive) return false;

  // Size filter
  if (settings.minSizeKb > 0 && item.fileSize > 0 && item.fileSize < settings.minSizeKb * 1024) {
    return false;
  }

  // Extension filter
  const name = (item.filename || parsed.pathname || "").toLowerCase();
  const dot = name.lastIndexOf(".");
  if (dot >= 0) {
    const ext = name.slice(dot + 1).split(/[?#]/)[0];
    if (settings.extensions.includes(ext)) return true;
  }

  // MIME check for common downloadable types
  const mime = (item.mime || "").toLowerCase();
  if (
    mime.includes("octet-stream") ||
    mime.includes("zip") ||
    mime.includes("rar") ||
    mime.includes("7z") ||
    mime.includes("msdownload") ||
    mime.includes("iso9660") ||
    mime.includes("bittorrent")
  ) {
    return true;
  }
  return false;
}

function updateBadge(tabId) {
  getSettings().then((settings) => {
    const streams = tabId != null ? tabStreams.get(tabId) : null;
    const count = streams ? streams.size : 0;
    if (!settings.enabled || !settings.port || !settings.token) {
      api.action.setBadgeText({ text: "OFF" });
      api.action.setBadgeBackgroundColor({ color: "#64748b" });
    } else if (count > 0) {
      api.action.setBadgeText({ text: String(count), tabId });
      api.action.setBadgeBackgroundColor({ color: "#0891b2" });
    } else {
      api.action.setBadgeText({ text: "" });
    }
  });
}

// Download interception (Chromium onDeterminingFilename + Firefox onCreated fallback)
function interceptDownload(item) {
  getSettings().then(async (settings) => {
    if (!shouldCapture(item, settings)) return;
    const res = await sendToMdm({
      url: item.finalUrl || item.url,
      filename: item.filename,
      referrer: item.referrer,
      kind: "direct"
    });
    if (res.ok) {
      api.downloads.cancel(item.id, () => {
        api.downloads.erase({ id: item.id });
      });
    }
  });
}

if (api.downloads && api.downloads.onDeterminingFilename) {
  api.downloads.onDeterminingFilename.addListener((item, suggest) => {
    suggest();
    interceptDownload(item);
  });
} else if (api.downloads && api.downloads.onCreated) {
  api.downloads.onCreated.addListener((item) => {
    interceptDownload(item);
  });
}

// Media stream sniffer (HLS, DASH, direct MP4/WebM)
if (api.webRequest && api.webRequest.onHeadersReceived) {
  api.webRequest.onHeadersReceived.addListener(
    (details) => {
      if (details.tabId < 0 || !details.url) return;
      const lower = details.url.toLowerCase();
      const ct = (details.responseHeaders || [])
        .find((h) => h.name.toLowerCase() === "content-type")
        ?.value?.toLowerCase() || "";

      let kind = null;
      if (lower.includes(".m3u8") || ct.includes("mpegurl")) kind = "hls";
      else if (lower.includes(".mpd") || ct.includes("dash+xml")) kind = "dash";
      else if (
        (ct.startsWith("video/") || lower.endsWith(".mp4") || lower.endsWith(".webm")) &&
        !lower.includes("range=")
      ) {
        kind = "video";
      }
      if (!kind) return;

      if (!tabStreams.has(details.tabId)) {
        tabStreams.set(details.tabId, new Map());
      }
      const map = tabStreams.get(details.tabId);
      if (!map.has(details.url) && map.size < 40) {
        map.set(details.url, {
          url: details.url,
          kind,
          mime: ct || kind
        });
        updateBadge(details.tabId);
      }
    },
    { urls: ["http://*/*", "https://*/*"] },
    ["responseHeaders"]
  );
}

api.tabs.onRemoved.addListener((tabId) => tabStreams.delete(tabId));
api.tabs.onUpdated.addListener((tabId, info) => {
  if (info.status === "loading") {
    tabStreams.delete(tabId);
    updateBadge(tabId);
  }
});

// Context menus
function setupMenus() {
  api.contextMenus.removeAll(() => {
    api.contextMenus.create({
      id: "mdm-download-link",
      title: "Download with MDM",
      contexts: ["link", "video", "audio", "image"]
    });
    api.contextMenus.create({
      id: "mdm-download-video-page",
      title: "Download page video with MDM",
      contexts: ["page"]
    });
    api.contextMenus.create({
      id: "mdm-download-all-links",
      title: "Send all links on page to MDM",
      contexts: ["page"]
    });
  });
}

api.runtime.onInstalled.addListener(setupMenus);
api.runtime.onStartup.addListener(setupMenus);

api.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId === "mdm-download-link") {
    const target = info.linkUrl || info.srcUrl;
    if (target) {
      await sendToMdm({ url: target, referrer: info.pageUrl, kind: "direct" });
    }
  } else if (info.menuItemId === "mdm-download-video-page" && tab?.url) {
    await sendToMdm({ url: tab.url, filename: tab.title, kind: "video" });
  } else if (info.menuItemId === "mdm-download-all-links" && tab?.id != null) {
    try {
      const resp = await api.tabs.sendMessage(tab.id, { type: "collect_links" });
      if (resp && Array.isArray(resp.links)) {
        for (const url of resp.links.slice(0, 50)) {
          await sendToMdm({ url, referrer: tab.url, kind: "direct", autoStart: false });
        }
      }
    } catch {
      // Tab may not allow content scripts (chrome:// etc.)
    }
  }
});

// Message router for popup, options, and content script
api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  (async () => {
    switch (msg?.type) {
      case "modifier":
        lastModifierState = { key: msg.key || null, at: Date.now() };
        sendResponse({ ok: true });
        break;
      case "get_settings":
        sendResponse({ ok: true, settings: await getSettings() });
        break;
      case "save_settings":
        sendResponse({ ok: true, settings: await saveSettings(msg.patch || {}) });
        break;
      case "test_connection": {
        const s = msg.settings || (await getSettings());
        sendResponse(await checkConnection(s));
        break;
      }
      case "send_download":
        sendResponse(await sendToMdm(msg));
        break;
      case "get_tab_streams": {
        const id = msg.tabId;
        const map = tabStreams.get(id);
        sendResponse({ ok: true, streams: map ? Array.from(map.values()) : [] });
        break;
      }
      default:
        sendResponse({ ok: false, error: "unknown message" });
    }
  })();
  return true;
});
