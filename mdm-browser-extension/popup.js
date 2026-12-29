const api = typeof browser !== "undefined" ? browser : chrome;

const statusBadge = document.getElementById("statusBadge");
const captureToggle = document.getElementById("captureToggle");
const sendVideoBtn = document.getElementById("sendVideoBtn");
const openOptionsBtn = document.getElementById("openOptionsBtn");
const feedback = document.getElementById("feedback");
const streamsList = document.getElementById("streamsList");

async function init() {
  const settingsResp = await api.runtime.sendMessage({ type: "get_settings" });
  const settings = settingsResp?.settings || {};
  captureToggle.checked = !!settings.enabled;

  const conn = await api.runtime.sendMessage({ type: "test_connection" });
  if (conn?.ok) {
    statusBadge.textContent = `Connected v${conn.data?.version || ""}`;
    statusBadge.className = "status ok";
  } else {
    statusBadge.textContent = "Disconnected";
    statusBadge.className = "status err";
    feedback.textContent = conn?.error || "Pair in Options.";
  }

  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  if (tab?.id != null) {
    const res = await api.runtime.sendMessage({ type: "get_tab_streams", tabId: tab.id });
    const streams = res?.streams || [];
    if (streams.length === 0) {
      streamsList.innerHTML = `<div class="muted">No streams sniffed yet. Play a video to detect HLS/DASH/MP4.</div>`;
    } else {
      streamsList.innerHTML = "";
      for (const st of streams) {
        const div = document.createElement("div");
        div.className = "stream-item";
        const label = document.createElement("span");
        label.textContent = `[${st.kind.toUpperCase()}] ${st.url}`;
        label.title = st.url;
        const btn = document.createElement("button");
        btn.className = "primary";
        btn.textContent = "Get";
        btn.addEventListener("click", async () => {
          const r = await api.runtime.sendMessage({
            type: "send_download",
            url: st.url,
            filename: tab.title,
            referrer: tab.url,
            kind: st.kind === "video" ? "direct" : "video"
          });
          feedback.textContent = r?.ok ? "Sent to MDM!" : `Error: ${r?.error}`;
        });
        div.append(label, btn);
        streamsList.appendChild(div);
      }
    }
  }
}

captureToggle.addEventListener("change", async () => {
  await api.runtime.sendMessage({ type: "save_settings", patch: { enabled: captureToggle.checked } });
  feedback.textContent = captureToggle.checked ? "Download capture enabled." : "Download capture paused.";
});

sendVideoBtn.addEventListener("click", async () => {
  const [tab] = await api.tabs.query({ active: true, currentWindow: true });
  if (!tab?.url) return;
  const r = await api.runtime.sendMessage({
    type: "send_download",
    url: tab.url,
    filename: tab.title,
    kind: "video"
  });
  feedback.textContent = r?.ok ? "Video queued in MDM!" : `Error: ${r?.error}`;
});

openOptionsBtn.addEventListener("click", () => {
  api.runtime.openOptionsPage();
});

init();
