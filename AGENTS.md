# Project instructions

- Run Linux builds, tests, and captures on `ssh test-env` via `scripts/check-repo.sh` or `/opt/kindle-toolchain/ubuntu-run <dir> <cmd>`.
- Serialize physical Kindle access via `scripts/kindle_device_lock.py`; hold the lock only during active device commands and cleanup.
- Never edit frozen baseline directories under `docs/uiux-baselines/2026-*`.
