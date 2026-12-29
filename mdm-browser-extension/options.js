const api = typeof browser !== "undefined" ? browser : chrome;

const fields = {
  port: document.getElementById("port"),
  token: document.getElementById("token"),
  enabled: document.getElementById("enabled"),
  videoButton: document.getElementById("videoButton"),
  shareCookies: document.getElementById("shareCookies"),
  holdToCapture: document.getElementById("holdToCapture"),
  bypassKey: document.getElementById("bypassKey"),
  minSizeKb: document.getElementById("minSizeKb"),
  extensions: document.getElementById("extensions"),
  excludedSites: document.getElementById("excludedSites")
};
const statusEl = document.getElementById("status");

function collect() {
  return {
    port: fields.port.value.trim(),
    token: fields.token.value.trim(),
    enabled: fields.enabled.checked,
    videoButton: fields.videoButton.checked,
    shareCookies: fields.shareCookies.checked,
    holdToCapture: fields.holdToCapture.checked,
    bypassKey: fields.bypassKey.value,
    minSizeKb: Number(fields.minSizeKb.value) || 0,
    extensions: fields.extensions.value
      .split(",")
      .map((s) => s.trim().replace(/^\./, "").toLowerCase())
      .filter(Boolean),
    excludedSites: fields.excludedSites.value
      .split(",")
      .map((s) => s.trim().toLowerCase())
      .filter(Boolean)
  };
}

async function load() {
  const resp = await api.runtime.sendMessage({ type: "get_settings" });
  const s = resp?.settings || {};
  fields.port.value = s.port || "";
  fields.token.value = s.token || "";
  fields.enabled.checked = !!s.enabled;
  fields.videoButton.checked = s.videoButton !== false;
  fields.shareCookies.checked = s.shareCookies !== false;
  fields.holdToCapture.checked = !!s.holdToCapture;
  fields.bypassKey.value = s.bypassKey || "Alt";
  fields.minSizeKb.value = s.minSizeKb || 0;
  fields.extensions.value = (s.extensions || []).join(", ");
  fields.excludedSites.value = (s.excludedSites || []).join(", ");
}

document.getElementById("saveBtn").addEventListener("click", async () => {
  const patch = collect();
  await api.runtime.sendMessage({ type: "save_settings", patch });
  statusEl.textContent = "Saved!";
  statusEl.style.color = "#34d399";
});

document.getElementById("testBtn").addEventListener("click", async () => {
  statusEl.textContent = "Testing connection…";
  statusEl.style.color = "#94a3b8";
  const r = await api.runtime.sendMessage({ type: "test_connection", settings: collect() });
  if (r?.ok) {
    statusEl.textContent = `Connected to MDM v${r.data?.version || ""}!`;
    statusEl.style.color = "#34d399";
  } else {
    statusEl.textContent = `Failed: ${r?.error}`;
    statusEl.style.color = "#fb7185";
  }
});

load();
