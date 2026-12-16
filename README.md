# WinDive

**WinDive** is a native Windows desktop AI computer-use assistant built with **Tauri v2**, **Rust**, and **React 19**. It combines multi-backend screen capture, **Windows UI Automation (`IUIAutomation`)**, a dedicated visible AI cursor overlay, real-time physical mouse monitoring, voice-to-text, and full keyboard/mouse control.

---

## Download (Windows x64)

- **Windows Installer (Recommended):** [Download WinDive-Setup.exe](https://github.com/mahimurrahman/WinDive/raw/main/WinDive-Setup.exe)
- **Standalone Portable Executable:** [Download WinDive.exe](https://github.com/mahimurrahman/WinDive/raw/main/WinDive.exe)
- **Automated Releases:** Check the [Releases](https://github.com/mahimurrahman/WinDive/releases) page for tagged builds produced by GitHub Actions.

---

## Key Features

- **Screen & Browser Understanding:** Captures the virtual desktop (GDI `BitBlt`, `PrintWindow`, and Windows Graphics Capture with WARP fallback) and reads live foreground **UI Automation (`IUIAutomation`)** element trees with automatic `[password]` redaction and browser context extraction.
- **Dedicated Visible AI Cursor & Mouse Monitoring:**
  - Full-screen click-through overlay (`WinDive Overlay`) showing a glowing AI cursor, motion trail, click ripples, target rings, and active key-combo pills.
  - Non-blocking `WH_MOUSE_LL` physical mouse monitor that ignores minor hand/desk shake (`80 px` threshold) and yields immediately on deliberate user clicks or movement.
- **Full Keyboard & Mouse Control:** Layout-aware `VkKeyScanExW` + paced `KEYEVENTF_UNICODE` typing, hardware scan-code shortcuts, minimum-jerk cursor gliding, and automatic stuck-key cleanup (`HeldInputGuard`).
- **Voice-to-Text & Hands-Free Mode:** Supports Groq Whisper, OpenAI Whisper, Gemini Audio, local `whisper-cli.exe`, and a built-in **Windows `System.Speech` fallback** when no cloud API key is configured.
- **Local Fast-Paths & Safety Gating:** Instant local commands (`open settings`, `open windive settings`, `click <button>`, app launching, shortcuts) plus confirmation gating for destructive actions and privacy blocking for password managers.

---

## Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+Space` | Push-to-talk voice command |
| `Ctrl+Shift+J` | Toggle command bar |
| `Ctrl+Shift+P` | Power On / Off |
| `Ctrl+Shift+H` | Show / Hide floating island |
| `Ctrl+Shift+Q` | Quit WinDive |
| `Esc` | Emergency stop active AI turn |

---

## Architecture

- **`src/`** — React 19 + TypeScript + Tailwind CSS v4 floating island (`FloatingIsland`, `ComposerPanel`, `SettingsPanel`) and transparent cursor overlay (`AgentOverlay`).
- **`src-tauri/`** — Tauri v2 host, autonomous turn loop, global shortcuts, system tray, and IPC commands.
- **`crates/windive-core/`** — Turn engine, `CoordinateMapper`, `LocalIntent`, `SafetyPolicy`, `MemoryStore` (SQLite), and `SpeechVAD`.
- **`crates/windive-providers/`** — `ProviderRouter`, direct LLM APIs (Groq, Gemini, OpenAI, Anthropic, OpenRouter, Custom), CLI/ACP runner, and STT clients.
- **`crates/windive-windows/`** — Win32 OS integration (`capture.rs`, `uia.rs`, `input.rs`, `mouse_monitor.rs`, `permissions.rs`, `window_ctx.rs`, `audio.rs`, `apps.rs`, `secrets.rs`).

---

## Building from Source

### Prerequisites
- Windows 10/11 (x64)
- [Rust](https://rustup.rs/) (stable)
- [Node.js](https://nodejs.org/) 20+

### Commands
```powershell
npm install
npm run build
cargo test --workspace
npx tauri build
```

The compiled executable and installers will be generated under `target/release/` (`windive.exe`, `bundle/nsis/*-setup.exe`, and `bundle/msi/*.msi`).
