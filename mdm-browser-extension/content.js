// MDM Browser Extension — Content Script (Bypass key tracking, link collector, floating video button)
(() => {
  const api = typeof browser !== "undefined" ? browser : chrome;

  // Track modifier keys on link clicks for bypass / hold-to-capture
  document.addEventListener(
    "click",
    (e) => {
      const key = e.altKey ? "Alt" : e.ctrlKey ? "Ctrl" : e.shiftKey ? "Shift" : null;
      if (key) {
        api.runtime.sendMessage({ type: "modifier", key }).catch(() => {});
      }
    },
    true
  );

  // Collect downloadable links for context menu batch action
  api.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (msg?.type === "collect_links") {
      const seen = new Set();
      const links = [];
      for (const a of document.querySelectorAll("a[href]")) {
        const href = a.href;
        if (!href || !/^https?:/i.test(href) || seen.has(href)) continue;
        if (/\.(zip|7z|rar|tar|gz|pdf|mp4|mkv|mp3|flac|iso|exe|msi|dmg|deb|rpm)(\?|#|$)/i.test(href)) {
          seen.add(href);
          links.push(href);
        }
      }
      sendResponse({ links });
      return true;
    }
    return false;
  });

  // Floating "Download with MDM" pill on hovered <video> elements
  let floatingBtn = null;
  let activeVideo = null;
  let videoBtnEnabled = true;

  api.runtime.sendMessage({ type: "get_settings" }).then((r) => {
    if (r?.settings) videoBtnEnabled = r.settings.videoButton !== false;
  }).catch(() => {});

  function ensureButton() {
    if (floatingBtn) return floatingBtn;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.textContent = "↓ Download with MDM";
    btn.setAttribute("data-mdm-floating-btn", "true");
    Object.assign(btn.style, {
      position: "fixed",
      zIndex: "2147483647",
      padding: "6px 12px",
      borderRadius: "999px",
      border: "1px solid rgba(34,211,238,0.65)",
      background: "rgba(15,23,42,0.88)",
      color: "#22d3ee",
      fontFamily: "system-ui, -apple-system, sans-serif",
      fontSize: "12px",
      fontWeight: "600",
      cursor: "pointer",
      boxShadow: "0 4px 16px rgba(0,0,0,0.45)",
      backdropFilter: "blur(8px)",
      display: "none",
      transition: "opacity 140ms ease, transform 140ms ease"
    });
    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const targetUrl =
        activeVideo?.currentSrc && /^https?:/i.test(activeVideo.currentSrc)
          ? activeVideo.currentSrc
          : window.location.href;
      const kind = targetUrl === window.location.href ? "video" : "direct";
      btn.textContent = "Sending…";
      api.runtime
        .sendMessage({
          type: "send_download",
          url: targetUrl,
          filename: document.title || undefined,
          referrer: window.location.href,
          kind
        })
        .then((res) => {
          btn.textContent = res?.ok ? "✓ Sent to MDM" : "⚠ Open Options";
          setTimeout(() => (btn.textContent = "↓ Download with MDM"), 1800);
        })
        .catch(() => {
          btn.textContent = "↓ Download with MDM";
        });
    });
    document.documentElement.appendChild(btn);
    floatingBtn = btn;
    return btn;
  }

  function positionButton(video) {
    if (!video || !videoBtnEnabled) return;
    const rect = video.getBoundingClientRect();
    if (rect.width < 180 || rect.height < 120) return;
    const btn = ensureButton();
    btn.style.top = `${Math.max(8, rect.top + 10)}px`;
    btn.style.left = `${Math.max(8, rect.right - 165)}px`;
    btn.style.display = "block";
    activeVideo = video;
  }

  document.addEventListener("mouseover", (e) => {
    if (!videoBtnEnabled) return;
    const v = e.target.closest?.("video");
    if (v) positionButton(v);
  });

  document.addEventListener("fullscreenchange", () => {
    if (floatingBtn) floatingBtn.style.display = "none";
  });
})();
