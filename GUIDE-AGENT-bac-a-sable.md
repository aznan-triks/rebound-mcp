# AI Agent Guide — Windows Sandbox & Google Drive Sync (`rebound-mcp` v3.21.0)

Specialized walkthrough for setting up, verifying, and troubleshooting the **isolated Windows sandbox** and optional **Google Drive (`rclone`) sync**. For general installation, Direct mode (no Docker), `config.json` schema, and CLI reference, see [LLM-GUIDE.md](LLM-GUIDE.md).

---

## 1. Fastest Path

1. **Automated CLI:** run `rebound-mcp doctor --json`, then `rebound-mcp init --engine <docker|podman|nerdctl|wsl-bwrap|custom> --tunnel <cloudflare|funnel|none> --trust undoable --tray true --shortcut --add-project "<folder>" --mark-onboarded --json`.
2. **Guided Windows installer:** run `INSTALLER.cmd` (bilingual EN/FR, SHA-256 verified, detects Docker across PATH/Rancher Desktop/Scoop/Chocolatey/Registry + Podman/nerdctl/WSL2/Tailscale; `INSTALLER.cmd -Verifier` checks read-only; log at `%LOCALAPPDATA%\rebound-mcp\installation.log`).

Use the manual steps below only when troubleshooting or configuring Docker firewall isolation / `rclone` Drive sync by hand.

---

## 2. Sandbox Prerequisites (Windows)

- Windows 10 22H2+ or Windows 11 (64-bit) with hardware virtualization enabled (`systeminfo` or Task Manager -> Performance -> CPU).
- Pick **one** engine:
  - **WSL2 + `bubblewrap` (lightweight, no Docker Desktop):** run `rebound-mcp sandbox setup-wsl` (or click **Install WSL2+bwrap** in Settings -> Sandbox & engines), then verify with `rebound-mcp sandbox check-wsl` (checks WSL 2, `[interop] enabled=false`, and `bwrap`).
  - **Docker / Podman / nerdctl / Custom CLI:** install via `winget` only with owner approval (`Docker.DockerDesktop`, `RedHat.Podman`, or Rancher Desktop), refresh `PATH`, and confirm `docker --version` / `podman --version` / `nerdctl --version`.
- Optional tools (owner approval): `Tailscale.Tailscale` (for permanent Funnel URLs), `Microsoft.PowerShell` (PowerShell 7 `pwsh`), `Rclone.Rclone` (Drive sync).

**Done when:** chosen engine responds cleanly and `rebound-mcp doctor --json` shows it ready.

---

## 3. Sandbox Config & Mandatory Isolation Proof (Docker / OCI)

1. Copy `bac-a-sable\config.exemple.json` to `bac-a-sable\config.json` (standalone binary uses `<data-dir>\sandbox.json` or **Settings -> Sandbox & engines**).
   - `cpus` (default `4`) and `memoire` (default `6g`) cap container usage so the host stays responsive.
   - `dossierTravail` is the shared folder; `moteur` selects `auto | docker | podman | nerdctl | wsl-bwrap | custom | none`.
   - If `rokit.toml` exists in the shared folder (or a direct subfolder), `bac-a-sable\outils-projet.ps1` downloads Linux binaries + `pwsh` on the host and mounts them read-only at `/outils/bin`.
2. Run the live isolation test:
   ```powershell
   pwsh -NoProfile -File bac-a-sable\tester.ps1
   ```
   Starts the firewall guard + work container, probes the PC gateway, local DNS, host, and Tailscale peers, runs `test-bac-a-sable.js`, then cleans up.

**Done when:** the probe prints `OPEN google.com:443` and `closed` for every internal target, followed by 13 `OK` lines and zero `FAIL`. **Stop immediately if any internal target reports `OPEN`.**

Optional resource-cap load test:
```powershell
pwsh -NoProfile -File bac-a-sable\mesurer-charge.ps1
```
**Done when:** CPU caps near `400%` (4 threads) and the memory hog is OOM-killed (`oom_kill 1`) near 6 GB without crashing the container.

---

## 4. Lifecycle Commands

- **Start / Stop (native binary):** `rebound-mcp sandbox start [--folder <dir>]` and `rebound-mcp sandbox stop [--keep-docker]`, or use the native Studio window (created via `rebound-mcp init --shortcut` or Step 4 of the in-app Guide).
- **PowerShell scripts (source checkout):** `pwsh -NoProfile -File bac-a-sable\allumer.ps1 -SansPause` and `eteindre.ps1 -SansPause` (stops port 9494, Funnel, Docker/WSL to release RAM).
- **Auto-shutdown:** the idle supervisor automatically shuts down the sandbox after 15 minutes of inactivity.

---

## 5. Optional Google Drive Sync (`rclone`)

1. Have the owner create their own Google OAuth **Desktop app** Client ID + Secret in Google Cloud Console (enable Google Drive API, OAuth consent screen -> External -> Publish app; rclone's shared ID is deprecated). The owner enters credentials directly — never in chat.
2. Run:
   ```powershell
   rclone config create bac drive scope=drive config_is_local=true
   rclone mkdir bac:bac-a-sable
   ```
3. Set `drive.distant` to `bac:bac-a-sable` in **Settings -> Automation & Drive** (or `bac-a-sable\config.json`).
   - First sync runs `--resync` once; subsequent syncs run on start and stop.
   - Mirroring propagates deletions (overwritten/deleted files are preserved in dated backup folders: local `drive.sauvegardes` and remote `bac:bac-a-sable-sauvegardes`).

**Done when:** a file created on Drive and a file created in the sandbox appear on both sides after a start/stop cycle, and a deleted file appears in the dated backup folder.
