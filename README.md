# ci-telegram-bot

Rust watcher & Telegram controller for `Exynos7870-Revived-Beta/Releases` CircleCI pipelines (`main`, `fox_12.1`, `pbrp_12.1`, `kernel-24`).

## Features
- Polls CircleCI v2 API and posts live-updating build progress to Telegram.
- Attaches inline buttons: **GitHub Release**, **CircleCI**, expandable 19-device **Device Downloads**, and admin-only **Rerun Failed** / **Cancel** callbacks.
- Supports `/status` for instant pipeline status across all 4 branches.

## Environment Variables
- `TELEGRAM_BOT_TOKEN`
- `CIRCLECI_TOKEN`
- `TELEGRAM_CHAT_ID`
- `TELEGRAM_ADMIN_ID`
- `CIRCLECI_PROJECT_SLUG` (optional, default `gh/Exynos7870-Revived-Beta/Releases`)
- `STATE_PATH` (optional, default `~/.local/state/ci-telegram-bot/state.json`)
