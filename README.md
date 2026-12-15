# ci-telegram-bot

Rust watcher & Telegram controller for `Exynos7870-Revived-Beta/Releases` CircleCI pipelines (`main`, `fox_12.1`, `pbrp_12.1`, `kernel-24`).

## Features
- **Live CircleCI Cards**: Polls CircleCI v2 API, shows commit SHA & subject, live progress bar (`✅/⚙️/⏳/❌`), elapsed time, and auto-pins completed releases.
- **Direct Telegram File Uploads (`📤`)**: Downloads `.img`/`.zip` (<50 MB) from GitHub Releases, computes `SHA256`, uploads via `sendDocument`, and caches Telegram `file_id` for instant re-sends.
- **19-Device Picker & Tester Matrix**: `/devices` interactive grid, `/test <dev> <twrp|ofox|pbrp|kernel> <pass|fail> [note]`, and `/matrix` overview.
- **Inline Mode (`@BatuhansCI_bot <device>`)**: Share device download cards in any Telegram chat.
- **Admin CI Control**: `/build`, `/rerun`, `/cancel` (`<twrp|ofox|pbrp|kernel>`), `/inspect <job#>`, and **📋 Error Log** button.
