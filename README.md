<p align="center">
  <img src="./assets/readme/hero.svg" width="100%" alt="AI Cut — a local-first, agent-operable video editing workspace">
</p>

<p align="center">
  <a href="https://github.com/heshengtao/ai-cut/releases"><img src="https://img.shields.io/github/v/release/heshengtao/ai-cut?style=flat-square&color=1A6CFF" alt="GitHub release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-1A6CFF?style=flat-square" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/platforms-Windows%20/%20macOS%20/%20Linux%20/%20Web-1A6CFF?style=flat-square" alt="Platforms: Windows, macOS, Linux, Web">
  <a href="https://hub.docker.com/r/ailm32442/ai-cut"><img src="https://img.shields.io/docker/pulls/ailm32442/ai-cut?style=flat-square&color=1A6CFF" alt="Docker pulls"></a>
</p>

<p align="center">
  <a href="README_zh.md">简体中文</a> ·
  <a href="README_zh-TW.md">繁體中文</a> ·
  <a href="README.md"><b>English</b></a> ·
  <a href="README_ja.md">日本語</a> ·
  <a href="README_ko.md">한국어</a> ·
  <a href="README_es.md">Español</a> ·
  <a href="README_fr.md">Français</a> ·
  <a href="README_de.md">Deutsch</a> ·
  <a href="README_ru.md">Русский</a> ·
  <a href="README_ar.md">العربية</a>
</p>

<p align="center">
  <a href="https://hub.docker.com/r/ailm32442/ai-cut"><b>Docker Hub</b></a> ·
  <a href="https://github.com/heshengtao/ai-cut/releases">Download</a>
</p>

## What is AI Cut?

**AI Cut is a small, AI-native video editor for your desktop** — cut, caption, voice, mix, and export in one lightweight app, and let an AI agent work in the timeline alongside you.

It is a real editor: a multi-track timeline, **an infinite canvas for node-based workflows**, **a branching episode graph**, a media library, an inspector, text clips, captions, voiceover, audio and video AI tools, **OpenFX (OFX) effect plugins**, and export to MP4, ProRes, or GIF. The timeline, the canvas and the episode graph are three views of the same project. It is also built to be **operated by a model** — a bundled Skill teaches any AI harness to drive the running app over MCP, so an agent can import media, add tracks, place and trim clips, rewrite text, build a canvas or rewire a branch, and read the project back while you watch the UI update.

Everything runs on your own machine. No account, no uploads, and no API key needed for the editor itself.

<p align="center">
  <img src="./assets/screenshots/00-editor.jpg" width="100%" alt="The AI Cut workspace with its Preview, Canvas and Episodes views; a three-scene launch film sits on the timeline with title, caption and music tracks, and the text inspector is open on a title clip">
</p>

## Why this matters

Models got good at writing code because they could **run** it through a coding-agent framework; models got good at 3D modelling because they could drive real modelling software through Blender MCP. In both cases the model gets a real tool, a real result, and a real feedback loop — and that is what makes fast iteration possible.

Video has mostly been missing that loop. A model can generate a clip, but it cannot *work on a timeline* the way an editor does: no arrangement to edit, no tracks to balance, no undo history, no way to notice that its last cut made things worse.

**AI Cut is a small, deliberate attempt to close that gap.** It is a real editor an AI agent can operate through a Skill and MCP, which makes it useful for:

- **Testing what a model actually knows about editing** — not whether it can generate footage, but whether it can build a sequence, choose shots, and fix pacing.
- **Collecting real editing traces** — every agent edit lands in a normal project with a normal undo history, so a session becomes data about how a model reasons about video.
- **A step toward models that can edit video the way they write code** — with a timeline that talks back.

## Lightweight by design

Being small is a feature, not a compromise.

- **A lightweight footprint** — no Electron, no cloud, no bundled model zoo. The app is a Tauri build, and ffmpeg / ffprobe ship as static sidecars, so users do not need ffmpeg installed.
- **Fast to start** — nothing heavyweight loads at boot; AI models are pulled in only when you use them.
- **Heavy AI stays where it belongs** — generation is deliberately external. Your AI harness can generate or source footage, then hand the files to AI Cut for editing, captioning, mixing, and export.
- **Built to be extended** — every edit is a serializable command, so new editing operations do not need a new CLI or MCP tool; the canvas runs on the same command model, and app extensions can add their own nodes, data types, panes and commands.
- **OFX plugin manager** — the download manager handles installed / external / available OpenFX plugins, search, import, updates and removal; the OFX plugins pane opens the interface of an installed plugin. Free/open-source entries come from the [AI Cut OFX Registry](https://github.com/heshengtao/ai-cut-ofx-registry), with SHA-256 verification. GPL/AGPL entries may download from the author's upstream release, but the app never hosts or bundles their binaries. The native host (`crates/ofx-host`, CLI `ofx-host probe|render`) loads OFX 1.5.1 bundles at the input size and supports all six image-effect contexts: filter / general / generator / paint / retimer attach to a clip's `effects[]` chain, while transition attaches to a clip edge and is baked as a full-frame overlay. Parameters live in a dedicated Parameters pane. Mounting an effect starts a background pre-bake (with progress) so video and image previews keep the effect during playback; export bakes at final size (paint is parameter-driven; retimer asks the plugin for `SourceTime`).

## Drive it from any AI harness

AI Cut ships a **Skill** (`skills/aicut`) that teaches an AI agent how to operate the running app — reading and writing the project, importing media, adding tracks and clips, moving / trimming / splitting, changing text and clip properties, undo and redo, plus production, storyboard, framework, review, and asset references loaded on demand. It works over the built-in **MCP** server, so any harness that supports Agent Skills can pick it up.

**Option 1 · Install from the command line**

```bash
npx skills add heshengtao/ai-cut
```

**Option 2 · Ask your agent to install it**

```
Install this Skill: https://github.com/heshengtao/ai-cut
```

The app also ships `aicut`, a thin MCP client installable onto your `PATH` from Settings. The command surface is the tool surface:

```bash
aicut status
aicut tools
aicut call get_project
```

Every edit an agent makes goes through the same command pipeline as the UI: it lands in the undo history, shows up in the interface, and is attributed to the agent — so you can always see what it did and undo it.

## Features

### Timeline editing — Compose on a real timeline

Lay out a video the way you hear it. Drag clips across tracks, split them where the story changes, trim the edges, and let snapping and the frame grid keep everything aligned. Video, audio, image, and text clips share the same timeline, and every edit is one command in one undo history.

- **Multi-track arranging** — video, audio, image, and text clips side by side; cross-track drag and drop; marquee select
- **A real editing toolkit** — move, split, trim, snapping, frame grid
- **Undo that respects gestures** — drags and sliders coalesce into one step, so undo goes back to before the gesture
- **Safe sessions** — autosave, crash-draft recovery, and project history
- **Text on the timeline** — title and subtitle clips with editable styling

<p align="center">
  <img src="./assets/screenshots/01-timeline.jpg" width="100%" alt="The timeline with three video scenes, title and caption tracks and a music score; the selected clip shows transform, timing and color controls in the inspector">
</p>

### Media & inspector — Read the material, shape the shot

Import a file and AI Cut probes it immediately: duration, resolution, frame rate, and audio. The media library shows thumbnails and waveforms; the inspector gives you the parameters behind the selected clip, so framing, layering, and sound are edited in place rather than in a separate dialog.

- **Drag-in import** — ffprobe metadata, thumbnails, waveforms, and cached previews
- **Transform** — position, scale, rotation, opacity, blend modes, corner radius
- **Audio per clip** — gain, fades, pitch, stereo balance, mute
- **Text styling** — font, size, colour, spacing, background, stroke, shadow, glow
- **Project output** — resolution and frame rate changes re-fit clips proportionally
- **Delivery helpers** — collect media into `<project>-media/` next to the project

<p align="center">
  <img src="./assets/screenshots/02-media.jpg" width="100%" alt="The media library with three video scenes, two poster images and a music score, plus thumbnails and metadata">
</p>

### Canvas & workflows — Build the shot before you cut it

The Canvas view is an infinite node canvas for the parts of a video that are easier to draw than to drag. Drop a poster, a reference clip or a line of copy on the canvas, wire it into a model or a display node, run the chain, and send the result to the current part.

- **One project, many canvases** — every project can hold several named canvases; open, rename, duplicate or clear one without touching the edit.
- **A node for every step** — image / video / audio / text / value inputs, displays and value readouts, local and cloud model nodes, workflow boundaries, loops and groups.
- **One input, one output** — each card exposes a single wire in and out; the inspector chooses which logical value that wire carries, so a graph can be restructured without rewiring.
- **Runs in the background** — manual, on-change or repeat runs with live status, progress and timing; outputs land in the media library and can be inserted into the current part in one click.
- **Workflows are reusable** — declare a start/end signature, save it to the workflow library, publish it as an API, or call one canvas from another (nested up to 8 levels).
- **Open to plugins** — app extensions register node types, data types, panes, controls and commands; the same graph is writable headlessly through the board MCP tools.

Full design note: [`docs/canvas-workflow.md`](docs/canvas-workflow.md) · plugin guide: [`docs/plugins.md`](docs/plugins.md).

<p align="center">
  <img src="./assets/screenshots/07-canvas.jpg" width="100%" alt="The Canvas workspace: an infinite node graph with a poster input, a text input, a display node and a workflow boundary, with the node inspector open">
</p>

### Episodes & branching — One project, many cuts

A project is not one cut. It holds many parts that share the same media library and canvases, and the series graph decides which part plays next. At the end of a branching part the preview holds on the last frame and turns the outgoing edges into buttons, so a choice is just another edit.

- **Parts share everything else** — media, canvases and settings are project-wide; each part keeps its own tracks and markers.
- **Two ways to see the story** — tile view for a storyboard grid, flow view for a free canvas with one card per part.
- **Real branches, real labels** — connect one part to two, name each edge, and the names become the choice buttons on screen.
- **Single part or series** — play one part and stop, or follow the graph through every branch until it ends.
- **Fast part management** — rename, duplicate, delete, multi-select, copy / paste and drag to reorder; drag a handle into empty space to create the next part already connected.
- **The timeline stays the timeline** — branches change what plays next, not how a part is edited, undone or exported.

<p align="center">
  <img src="./assets/screenshots/08-episodes.jpg" width="100%" alt="The Episodes workspace in flow view: four parts connected by labelled branches, each card showing its cover and duration">
</p>

### OFX plugins — Bring your own effects

AI Cut hosts **OpenFX (OFX) 1.5.1** plugins, so the finishing tools you already own come with you: colour correction, blurs, glows, keyers, warps, transitions. A plugin manager browses the [AI Cut OFX Registry](https://github.com/heshengtao/ai-cut-ofx-registry) with SHA-256 verification, and also picks up plugins installed elsewhere on disk.

- **All six OFX contexts** — filter, general, generator, paint and retimer attach to a clip's effect chain; transition attaches to a clip edge
- **Own UI or parameters** — open the plugin's own interface, or drive its parameters in the dedicated Parameters pane
- **Preview stays live** — mounting an effect starts a background pre-bake, so video and image previews keep the look during playback
- **Baked on export** — the render applies every effect at final size (paint is parameter-driven, retimer asks the plugin for `SourceTime`)
- **Registry + local import** — search, one-click install / update / remove, or point it at a local bundle

<p align="center">
  <img src="./assets/screenshots/03-ofx.jpg" width="100%" alt="The OFX download manager listing available OpenFX plugins with licenses, platform support and one-click install">
</p>

### AI & automation — Turn footage into material you can keep editing

The AI features are built for real sessions, not demos. Point them at a clip and they hand back something you can keep editing: a caption track you can correct, a voiceover aligned to its original timing, a cleaner vocal take, separated stems you can rebalance. Local tools run on your own hardware.

- **Captions** — local speech recognition into an editable caption track
- **Voiceover** — local TTS plus OpenAI, ElevenLabs, Azure, Google, Baidu, MiniMax, Volcengine, or custom HTTP
- **Smart cut** — word-level timestamps find filler words and long pauses and cut them in one pass; filter words, pause thresholds and cut-point padding live in one settings dialog, and cuts extend a little into the surrounding silence so no half-sound is left behind; the transcript strikes every removed word, one click restores it, and the timeline marks each cut
- **Audio AI** — loudness matching, denoise, vocal polish, source separation, audio translation
- **Video AI** — super resolution, frame interpolation, smart reframing, camera tracking
- **Media probe** — one call returns metadata, motion/cut samples, face/person boxes, and a local transcript
- **Review loop** — `film.json` import, structured review notes (`severity`, `sceneId`, `resolved`), dirty-segment detection, range re-rendering with a content-hash cache, take comparison (SSIM + side-by-side frames), and contact sheets
- **Offline by design** — the editor and its local models need no account and no upload

<p align="center">
  <img src="./assets/screenshots/04-ai.jpg" width="100%" alt="AI features: caption generation, AI voiceover and local image / video generation, with model download and setup actions">
</p>

### MCP server & clip agent — Let an AI agent work in your session

Flip one switch and your project becomes something an AI assistant can operate. The built-in **MCP (Model Context Protocol)** server exposes the session over HTTP bound to `127.0.0.1` — connect your agent, hand it a task, and watch it add tracks, place clips, or rewrite text while the UI updates in real time. The same tool definitions also power the built-in **clip agent**, an OpenAI-compatible chat panel with streaming, tool calls, and a branching session tree.

- **MCP over HTTP** — a loopback-only endpoint, JSON and SSE transports
- **Project lifecycle** — `new_project` / `open_project` / `save_project` read and write the project JSON directly, with no save/open dialogs
- **Live edits** — agent actions appear immediately as ordinary project changes
- **`aicut` CLI** — a thin client; new tools need no CLI changes
- **`aicut start`** — auto-discovers the installed app and detaches it from the launcher's job (Windows included)
- **Clip agent** — OpenAI-compatible endpoint, streaming answers, tool cards, session branches
- **Canvas tools** — create canvases, apply board ops, and list or run published workflows over the same endpoint
- **Skills** — editing and production docs loaded on demand by the agent

<p align="center">
  <img src="./assets/screenshots/05-mcp.jpg" width="100%" alt="The MCP server enabled with its loopback endpoint, the clip agent entry and the aicut CLI, next to the timeline">
</p>

### Export & updates — Finish and ship

When the cut is right, render it. Pick a delivery format and AI Cut writes a release-ready file in the background while you keep working. Installed apps check GitHub Releases for signed updates, so a new version is one click away.

- **Formats** — MP4 / H.264, ProRes 422, GIF
- **Output controls** — presets or custom width/height, contain/cover fit, frame rate, quality; GIF palette, dither, and loop
- **Background export** — live progress and cancellation
- **Signed auto-update** — startup check, manual check, download, install, restart
- **Verified bundles** — the updater public key is embedded; the private key lives only in the release environment

<p align="center">
  <img src="./assets/screenshots/06-export.jpg" width="100%" alt="The export dialog with MP4, ProRes and GIF presets, resolution, frame rate, fit, quality and audio settings">
</p>

## Installation

Pre-built binaries are published on the [GitHub Releases](https://github.com/heshengtao/ai-cut/releases) page.

### Requirements

- Rust (stable) with Cargo
- Node.js ≥ 20 and [pnpm](https://pnpm.io/) (pnpm 11 recommended)
- Tauri v2 system prerequisites — see <https://tauri.app/start/prerequisites/>

### Build from Source

```bash
git clone https://github.com/heshengtao/ai-cut.git
cd ai-cut

pnpm install
pnpm tauri dev        # run the app in development
pnpm tauri build      # produce a release build
```

Other useful commands:

```bash
pnpm build            # type-check the frontend and build it
pnpm test             # unit tests (Vitest)
pnpm fetch:sidecars   # prepare the ffmpeg / ffprobe sidecars
pnpm build:aicut      # build the aicut CLI
```

ffmpeg and ffprobe ship as static binaries, so users do not need ffmpeg installed. Model files live in `src-tauri/resources/models/`; larger models are downloaded on demand.

### Data folder

Models, ONNX Runtime, OFX plugins, project history and settings default to the user data folder (`%APPDATA%\com.aicut.editor` on Windows) and can add up to several gigabytes. There are two ways to keep them off the system drive:

- **Choose it at install time**: the Windows NSIS installer asks for a data folder on a **first install** (silent installs and auto-updates never prompt). The choice is stored in `HKCU\Software\AI Cut\DataDir`.
- **Move it later**: **Settings → Storage → Choose folder & migrate**. The app copies the current data to the new folder and writes a pointer file; it takes effect **after a restart**. The old folder is kept until you clean it up from the same page — migration never deletes anything.

Resolution order: `--data-dir <path>` > `AICUT_DATA_DIR` > the settings pointer (`data-dir.json`) > installer registry > system default. The first two are "portable mode"; the settings page disables migration for them.

A few files deliberately stay put: `cli-path` / `app-path` / `mcp-url` are discovery files that the `aicut` CLI and external AI harnesses find by bundle id (see [`skills/aicut/SKILL.md`](skills/aicut/SKILL.md)). They are a few dozen bytes and remain in the default folder.

### Platform Support

| Platform | Status |
| --- | --- |
| Windows (x86_64) |  Supported |
| macOS (Apple Silicon) |  Supported (see the “app is damaged” note below) |
| Linux (x86_64 / arm64) |  Supported |

> **macOS says “App is damaged”?** The app is ad-hoc signed (not notarized), so macOS
> quarantines downloads. Run this in Terminal, then open the app normally:
>
> ```bash
> xattr -cr "/Applications/AI Cut.app"
> ```

> **Intel Macs are not supported by the current release pipeline.** Release builds are
> produced for Apple Silicon (`aarch64-apple-darwin`) only.

## Browser access & headless

The desktop app embeds an HTTP server bound to loopback: **Settings → General → Web access**,
then open the address in a browser — it is the same editor. **No login, no token**: open the address and work. Access control is the deployment's job
(LAN, container network, or a reverse proxy).

It shares the live session with the desktop app: both sides are read-write, and edits merge into the same project. Enable "LAN access" and restart to open it from a tablet or a second machine on the same network.

### Docker

```bash
docker build -t ai-cut .
docker run -d --name ai-cut -p 28440:28440 -p 50563:50563 -v aicut-data:/data ai-cut
```

The image is Debian slim based (multi-stage, ~434 MB) and ships the same static ffmpeg/ffprobe as the desktop app, plus the 5 bundled models and ONNX Runtime (arch is checked against the ELF header at build time, and a `libonnxruntime.so` alias is created); open <http://localhost:28440>.

MCP binds `0.0.0.0` inside the container (the `--lan` semantics), so after publishing `50563` an MCP client on the host (Claude Desktop / IDE) can connect to `http://<host>:50563/mcp` and gets the same 62 tools as the desktop app.

**The container matches the desktop app** except where physics says otherwise:

| Capability | Desktop | Container / browser |
| --- | --- | --- |
| Editing / subtitles / export / fonts | ✅ | ✅ same daemon implementation |
| Local inference: ASR, TTS, denoise, stem separation, upscale, interpolation, voice change | ✅ | ✅ same daemon implementation (CPU, slower) |
| Model & runtime management, cloud image/TTS, loudness, video processing | ✅ | ✅ |
| Agent / MCP | ✅ 62 tools | ✅ the same 62 tools (editing macros, clip-level AI, export & render, project lifecycle, undo/redo, review notes, film manifests, background jobs) |
| OFX effects | ✅ including whole-clip bakes | ✅ frame / image / transition previews **and** whole-clip + transition baking (single-process sequential bake) |
| Plugin install / import / remove | ✅ | ✅ (`reveal in file manager` needs the desktop) |
| Native plugin GUIs, system dialogs / browser launch | ✅ | ⛔ no window system / desktop session |
| Local image / video generation (sd.cpp) | ✅ | ✅ same daemon implementation: engine and weights download on demand; containers use CPU / Vulkan / ROCm (upstream has no Linux CUDA build) |

**Plugin binaries must match the image architecture.** The image is built for the
build machine's architecture (arm64 on Apple Silicon), and OFX plugins are native
binaries: a plugin that only ships an x86_64 build (e.g. Flame LTX AlphaGen) cannot
load in an arm64 container. The editor now says "plugin binary architecture
mismatch" instead of the cryptic `cannot open shared object file`; run such plugins
in an amd64 image instead:

```bash
docker build --platform linux/amd64 -t ai-cut .
docker run -d --platform linux/amd64 -p 28440:28440 -v aicut-data:/data ai-cut
```

(On Apple Silicon this goes through Rosetta emulation and is slower; on an x86_64
Linux host nothing changes.)

Models are downloaded on first use (Settings → Models) through the configured proxy; the 5 bundled models work out of the box.

### Headless binary

```bash
cargo run --manifest-path crates/daemon/Cargo.toml --bin aicutd -- \
  --data-dir ./data --port 28440 --lan --dist dist
```

### Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `AICUT_DATA_DIR` | `./data` | projects, imported media, exports |
| `AICUT_NO_AUDIO` | unset | skip opening an audio device |

### HTTP API

| Method | Path | Purpose |
| --- | --- | --- |
| `POST` | `/rpc/{command}` | editing commands, same names as the app's IPC |
| `GET` | `/events` | Server-Sent Events: document + job progress |
| `GET` | `/session` | WebSocket: live session sync |
| `GET` | `/file` · `POST /upload` | media read / import |
| `GET` | `/health` | liveness |

## Architecture

```
src-tauri/          Tauri shell: windows, native dialogs, auto-updater
crates/daemon/      backend: document model, media, render engine, HTTP
crates/aicut/       the CLI
src/                Vue 3 frontend — identical for desktop and browser
```

`src/platform/` swaps the transport (`Tauri IPC` ↔ `HTTP + WebSocket`) behind one API, so
every screen works in both shells; the browser build is the same app talking to the same
backend over the network.

In headless mode projects, imported media and exports live in the data directory; ffmpeg
comes from the image.

Local AI (ASR / TTS / denoise / separation / upscale / voice change), model and runtime
management, plugins/OFX and the editing agent are **not wired into the headless backend
yet** — that is migration debt, not a product boundary. `GET /rpc/capabilities` declares,
per feature, whether it is available, missing a component, or not ported yet, and the UI
gates on that instead of guessing with `isTauri()`.

## FAQ

### Is AI Cut free?

Yes. AI Cut is open source under Apache 2.0. There are no paid tiers and no feature gates.

### Does it work offline?

Yes. Editing, export, and the local AI models run on your machine. Network access happens only when you start a model download, check for updates, or configure a cloud service such as an OpenAI-compatible agent endpoint or cloud TTS.

### Do I need a GPU?

No. The bundled AI models run on CPU; there is no CUDA or driver setup. Larger models take longer on slower machines, but they do not require a GPU. If you have an NVIDIA GPU, you can pick CUDA 12 or CUDA 13 under Settings → AI → ONNX Runtime backend: either one downloads a fully matched ONNX Runtime + CUDA set from the download manager on demand, with no system CUDA install required (restart to apply).

### Which AI models ship with the app?

Small models ship in the bundle so basic features work immediately. Larger models — speech recognition, TTS, source separation, super resolution, and frame interpolation — download on demand from the in-app model manager and are stored outside the source tree. Licenses — including the community-licensed video models and the non-commercial FLUX.1 [dev] weights — are listed in [MODELS.md](MODELS.md).

### Which effect plugin formats are supported?

**OpenFX (OFX) 1.5.1** — all six image-effect contexts (filter, general, generator, paint, retimer, transition). Plugins can come from the built-in registry or from your own disk. Audio-effect formats (VST3 / AU / CLAP) are not hosted: AI Cut's own audio tools cover gain, fades, pitch and mixing.

### Do I need the app running to let an agent drive it?

Yes. The Skill and the `aicut` CLI talk to a running AI Cut over MCP, so start the app first (`aicut status` will tell you if it is up).

### Can I make a branching video?

Yes. A project can hold several parts; the Episodes view connects them with labelled edges, and the preview's "Series" mode follows those edges. At the end of a part the outgoing labels appear as choice buttons, so the next part is picked on screen.

### Do I need a model to use the canvas?

No. Input, display, value, loop and workflow nodes work without any model. Model nodes need a local model or a configured cloud provider; until one is ready, the rest of the graph is still editable and saveable.

### Can an agent export the final video?

Yes. `export_video` renders the timeline over MCP — MP4, ProRes, or GIF. `outputPath` is optional: when omitted, AI Cut writes next to the project file (or to your Downloads folder for an unsaved project) and returns the final path. Captions, voiceover, audio / video AI, and export are all available as tools, so the agent can prepare the timeline, render it, and hand the file back for review.

## Support

### Please star us!
⭐ Your support is the driving force for us to move forward!

### Tips Welcome!
<div align="center" style="display: flex; gap: 20px; justify-content: center; flex-wrap: wrap;">

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/agentparty)
[![爱发电](https://img.shields.io/badge/爱发电-支持我们-946ce6?style=for-the-badge&logo=affine&logoColor=white)](https://afdian.com/a/agentparty)

</div>

### Follow us
<div align="center">
  <a href="https://space.bilibili.com/26978344">
    <img src="screenshots/B.png" width="100" height="100" style="border-radius: 80%; overflow: hidden;" alt="bilibili"/>
  </a>
  <a href="https://www.youtube.com/@agentParty">
    <img src="screenshots/YT.png" width="100" height="100" style="border-radius: 80%; overflow: hidden;" alt="youtube"/>
  </a>
</div>

### Join the Community
If you have any questions or issues with the project, you are welcome to join our community.

1. QQ Group: `931057213` (Full) / `902882342` (Group 2)

2. Discord: [Discord link](https://discord.gg/f2dsAKKr2V)

## Contributors

<a href="https://github.com/heshengtao/ai-cut/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=heshengtao/ai-cut" alt="Contributors to heshengtao/ai-cut" />
</a>

## License

The application **code** is Apache-2.0 — see [LICENSE](LICENSE).

Model **weights** are a separate layer: the repository and the installers only carry the
five small permissive models that ship with the app; everything else is downloaded on
demand from its publisher and verified against a pinned `sha256`. Each model keeps its
own license — see **[MODELS.md](MODELS.md)** for the full table, including the community
licenses (LTX-2, Hunyuan, MiniMax-H3), the CreativeML Open RAIL models, and the
non-commercial FLUX.1 [dev] weights.

## Third-Party Licenses

This project builds on third-party open source software. Dependency licenses are declared
in `package.json`, `src-tauri/Cargo.toml`, and the manifests under `crates/`. Bundled
FFmpeg binaries keep their own upstream licenses. Model weights — bundled and on-demand,
with their licenses, sources and restrictions — are listed in [MODELS.md](MODELS.md); the
verbatim texts for the bundled models are in `src-tauri/resources/models/LICENSES/`.
