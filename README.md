# ci-telegram-bot

Rust watcher & Telegram controller for `Exynos7870-Revived-Beta/Releases` CircleCI pipelines (`main`, `fox_12.1`, `pbrp_12.1`, `kernel-24`).

## Features
- **Live CircleCI Cards**: Polls CircleCI v2 API, shows commit SHA & subject, live progress bar (`✅/⚙️/⏳/❌`), elapsed time, and auto-pins completed releases.
- **Inline Buttons**: **📦 GitHub Release**, **🔧 CircleCI**, **📥 Device Downloads (19)** expandable 3-column grid, **📋 Error Log** tail fetcher, and admin-only **🔄 Rerun Failed** / **🛑 Cancel** callbacks.
- **Commands & Shortcuts**:
  - `/builds` or `/status` — Live overview of all 4 branches
  - `/releases` — Latest GitHub Releases with asset counts & links
  - `/get <device>` or `#<device>` (e.g. `#j7xelte`) — Direct download buttons with file sizes (`MB`/`KB`) for TWRP, OrangeFox, PBRP, and ZephyrKernel-24
  - `/inspect <job#>` — Fetch failing CircleCI step log tail
  - `/build <twrp|ofox|pbrp|kernel>`, `/rerun <...>`, `/cancel <...>` — Admin-only CI control
