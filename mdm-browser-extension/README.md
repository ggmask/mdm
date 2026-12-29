# MDM Browser Extension (Standalone)

Completely independent, zero-build **Manifest V3** browser extension for **Mask Download Manager (MDM)**.
This folder has **zero dependency on Cargo/Rust or Node.js**—it can be loaded directly as an unpacked extension or moved into its own separate repository.

## Features
- Automatic download interception (`downloads.onDeterminingFilename`)
- Configurable extension filter, minimum size filter, and wildcard excluded sites
- Bypass key (`Alt` / `Ctrl` / `Shift`) and inverted **Hold-to-Capture** mode
- Floating **"↓ Download with MDM"** pill on hovered `<video>` elements
- Live HLS / DASH / MP4 media stream sniffer with one-click download from popup
- Context menus: *Download with MDM*, *Download page video with MDM*, *Send all links on page to MDM*
- Authenticated loopback communication (`127.0.0.1` + 256-bit Bearer token)
- Optional cookie forwarding (encrypted at rest by MDM using Windows DPAPI v2)

## Install (Chromium: Chrome, Edge, Brave, Opera, Vivaldi)
1. Open `chrome://extensions` (or `edge://extensions` / `brave://extensions`).
2. Enable **Developer mode**.
3. Click **Load unpacked** and select this `mdm-browser-extension/` folder.

## Install (Firefox 109+)
1. Copy `manifest.firefox.json` over `manifest.json` (in a separate copy if keeping both).
2. Open `about:debugging#/runtime/this-firefox`.
3. Click **Load Temporary Add-on…** and choose `manifest.json`.

## Connect to MDM
1. Launch **MDM** and go to **Settings → Advanced**.
2. Enable **Enable local IPC API (127.0.0.1)** and save settings.
3. Restart MDM so it binds a fresh loopback port and generates a 256-bit token.
4. Click **Copy Port** and **Copy Token** in **Settings → Advanced**.
5. Open this extension's **Options** page, paste the Port & Token, click **Test Connection**, then **Save Settings**.
