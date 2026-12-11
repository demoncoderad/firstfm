# FirstFM

A self-hosted, offline-first, cross-platform music scrobbling hub and listening analytics dashboard written in Rust—inspired by **Last.fm**, **.fmbot**, and **ESPN Statsguru**.

---

## Features

- **Central Rust Hub (`firstfm-hub`):** Built with Axum, SQLx, and SQLite. Serves the REST API, webhook endpoints, and an embedded single-page Progressive Web App (PWA) directly from a single binary.
- **Interactive Dashboard & Stats Explorer (`/explore`):** Live scrobble timer, recent plays log, and a Statsguru-style query builder with clickable presets, editable search syntax (`view=tracks period=1month artist="Radiohead"`), and entity drill-downs.
- **Cross-Platform Capture:**
  - **Desktop (`firstfm-client`):** Native background daemon capturing media sessions via **MPRIS** (Linux) and **SMTC** (Windows) into a local offline SQLite outbox before syncing to the hub.
  - **Browsers:** Compatible with **Web Scrobbler** via `POST /webhook/webscrobbler`.
  - **Android:** Compatible with **Pano Scrobbler** via ListenBrainz endpoints (`GET /1/validate-token` and `POST /1/submit-listens`).
- **Offline Resilience & Deduplication:** Queues scrobbles locally when disconnected and merges batches idempotently using deterministic scrobble IDs (plus compressed QR-code transfer support in `firstfm-core`).

---

## Workspace Layout

```text
firstfm/
├── crates/firstfm-core/   # Shared models, scrobble threshold tracker, QR frame packer
├── apps/hub/              # Axum HTTP server, SQLite repository, CLI, and embedded web UI
└── apps/client/           # Headless desktop media capture daemon + offline SQLite outbox
```

---

## Quick Start

### 1. Configure Environment

Create a `.env` file in the repository root:

```env
FIRSTFM_HOST=0.0.0.0
FIRSTFM_PORT=3000
FIRSTFM_DB_PATH=./firstfm.db
FIRSTFM_OWNER_USER=aditya
FIRSTFM_OWNER_TOKEN=your_secret_token_here
```

### 2. Run the Hub

```bash
cargo run -p firstfm-hub -- serve
```

Open `http://localhost:3000` for the dashboard or `http://localhost:3000/explore` for the Stats Explorer.

### 3. Run the Desktop Scrobbler Daemon (Optional)

```bash
cargo run -p firstfm-client
```

---

## Connecting Scrobblers

- **Web Scrobbler (Firefox / Brave):** Add `http://localhost:3000/webhook/webscrobbler?token=<YOUR_OWNER_TOKEN>` under *Settings → Accounts → Webhook*.
- **Pano Scrobbler (Android):** Set Server URL to `http://<PC_LAN_OR_TAILSCALE_IP>:3000` and Token to `<YOUR_OWNER_TOKEN>` under *Configure → Scrobblers → ListenBrainz*.