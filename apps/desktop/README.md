# OpenCut Desktop

The OpenCut video editor as a native app, built with [GPUI](https://www.gpui.rs).
It ports the web editor in `apps/web` (see [PORTING.md](PORTING.md) for what's
done) on top of the shared Rust crates in `crates/`.

## Running

Rust is pinned in `.prototools` at the repo root (`proto use` installs it).
FFmpeg comes from `crates/media/setup`:

```sh
bun run crates/media/setup/setup.ts                 # the pinned prebuilt for this machine
bun run crates/media/setup/setup.ts --from-source   # or build the pinned source (what CI does)

moon run desktop:dev     # cargo run
moon run desktop:check   # cargo check
moon run desktop:build   # cargo build --release
```

`opencut-desktop [project.opencut | media files…]` opens a project, or starts a
new one importing the given files. Projects autosave to
`~/.local/share/opencut/projects` (or wherever you **Save as…**).

The first build compiles GPUI, wgpu, OpenH264 and rav1e from source and takes a
while. The root `Cargo.lock` is committed.

## Claude Code

**Settings → Connect to Claude Code** lets Claude drive the open editor over
MCP: it registers a local server (127.0.0.1, bearer token) with
`claude mcp add`. Ask Claude to import clips, cut them, add text or
transitions, look at frames and export.

## Environment variables

| Variable | Effect |
| --- | --- |
| `OPENCUT_DATA_DIR` | Where projects, recents and settings live |
| `OPENCUT_NO_FILE_PICKER` | Always type paths instead of using the system picker |
| `OPENCUT_THEME` | `dark` (default), `light` or `system` |
| `OPENCUT_AUDIO_CAPTURE` | Also write what playback plays to this file (raw f32 stereo 48 kHz) |
| `OPENCUT_FFMPEG_LOG` | Verbose FFmpeg logging |

## Platform requirements

- **macOS**: Xcode command line tools (Metal renderer).
- **Windows**: no extra dependencies (Win32 + DirectWrite).
- **Linux**: Vulkan (Blade for the UI, wgpu for rendering), Wayland or X11. Packages (Debian/Ubuntu): `libvulkan1` + working Vulkan drivers, `libwayland-dev`, `libx11-xcb-dev`, `libxkbcommon-x11-dev`, `libfontconfig-dev`, `libasound2-dev`, `pkg-config`, `libclang-dev` (FFmpeg bindings), `nasm`, a C/C++ toolchain and `cmake`.
- **WSL2/WSLg**: uses XWayland automatically when available. GPUI 0.2.2 requires `xdg_wm_base` v2–5, while WSLg advertises v1.
