# Porting the web editor to the desktop app

Source of truth: `origin/fix/even-export-dimensions` (`origin/deploy` plus the
even-export-dimensions fix `50bc02b7` and animated image playback `2b3bb21c`).
This file inventories `apps/web/src` on that branch and tracks what the GPUI
app in `apps/desktop` does.

Legend: `[x]` done and verified · `[~]` partly done (see note) · `[ ]` not done ·
`[-]` deliberately not ported (reason given).

"Verified" means a unit/integration test (`cargo test --workspace`) or a recorded
run of the real app (Xorg dummy display, driven with `xdotool` or over MCP;
see "How it was verified" at the end).

## Architecture

| Web (`apps/web/src`, `rust/`) | Desktop |
| --- | --- |
| `rust/crates/{time,gpu,effects,masks,compositor,bridge}` | `crates/` — the same code, reused directly (small desktop changes noted below) |
| `timeline/`, `project/`, `animation/`, `commands/`, `ripple/`, `retime/`, `subtitles/`, `params/` | `crates/editor` — model (same JSON as `TProject`) and edit operations, no GPU |
| Canvas 2D: `text/`, `graphics/`, `masks/`, `stickers/`, `gradients/` | `crates/raster` — tiny-skia, rustybuzz, resvg |
| `media/`, mediabunny, WebCodecs | `crates/media` — FFmpeg libraries (built by `setup/setup.ts`, the CI recipe), `image` for GIF/WebP/PNG |
| `services/renderer/`, `renderer-manager.ts`, audio manager | `crates/engine` — scene → frame descriptor, GPU compositor, readback, mixer, export |
| React panels | `apps/desktop` — GPUI |

## Inventory

### Project & storage (`project/`, `services/storage/`, `project-manager.ts`, `save-manager.ts`)
- [x] Create a project (header **New**, canvas/fps/background in project settings)
- [x] Save to disk as JSON in the web `TProject` shape plus the media list; media inside the project folder is stored relative (`storage.rs` test)
- [x] Open from disk (**Open…**, **Recent**, or `opencut-desktop file.opencut`); verified by reopening an autosaved project
- [x] Autosave (2s after each change) and a dirty marker in the header
- [x] Recent projects menu
- [x] Rename project (header field)
- [x] Canvas presets 1920×1080, 1080×1920, 1080×1080, 1440×1080 and custom size
- [x] FPS presets 24/25/30/60/120
- [-] Storage migrations v0→v20 — IndexedDB/OPFS specific; desktop files start at the current schema
- [x] Scenes: create, switch, rename, delete (main scene protected)
- [x] Bookmarks: toggle at playhead (B / ⚑), shown on the ruler, snap targets

### Media library (`media/`, `media-manager.ts`)
- [x] Import video (H.264, MPEG-4, … whatever the FFmpeg build decodes)
- [x] Import audio (incl. mono WAV with unspecified channel layout)
- [x] Import still images (PNG, JPEG, WebP, BMP)
- [x] Import animated GIF / WebP / PNG (APNG), sniffed from magic bytes (test uses a `.bin` file)
- [x] Probe duration, size, fps, audio presence, animation
- [x] Thumbnails
- [x] Remove media (and its elements)
- [x] Add to timeline: + button, double-click, or drag onto a track
- [x] Drag and drop files from the OS onto the window
- [x] Import folders (picker, drag-and-drop, command line, MCP): walked recursively for media and subtitle files, hidden entries skipped; media already in the library is skipped; files are probed in parallel and added as one undo step, with progress and a summary of failures (`media_library.rs` tests)
- [x] Sort by date added, name (natural: "clip 2" before "clip 10"), type, duration or file size, ascending or descending; filter by type with counts; search by name (`media_library.rs` tests)
- [x] List and grid views (`views/assets.tsx`); view, sort and filter are remembered between runs
- [x] Right-click menu on media: add at playhead, show in Finder / file manager, remove
- [x] Waveforms on audio clips
- [-] Paste media from the system clipboard — browser API; file import and drag-and-drop cover it

### Timeline (`timeline/`, `commands/timeline/`, `ripple/`, `selection/`, `clipboard/`)
- [x] Premiere-style tracks (desktop change): V1 (the main track) and up above a divider, A1 and down below; every scene keeps at least V1–V3 and A1–A3 and empty tracks stay; any visual clip (video, image, text, graphic, adjustment) goes on any video track; clips can start anywhere on V1 (the web's "main track starts at zero" rule is dropped). Placement fills V1 up for footage, V2 up for titles and graphics, A1 down for sound (`timeline.rs` tests)
- [x] Track headers: V/A labels, lock, eye (video) or mute/solo (audio); right-click to add tracks above/below or delete one; + Video / + Audio track buttons; S/M/L track heights
- [x] Linked clips: a video with sound goes on the timeline as picture on a video track and sound on an audio track, linked. Selecting, moving (sound stays on its audio track while the picture changes video track), trimming, splitting, duplicating, pasting and deleting act on the pair; Alt+click selects one side; Linked selection toggle; Ctrl+L links/unlinks; "Extract audio" makes a linked clip and "Recover" removes it. Stored as `linkId` on elements (`timeline.rs` tests, and over MCP in the running app)
- [x] Tools: Selection (V) and Razor (C, snaps to the playhead and edges)
- [x] Locked tracks can't be selected, edited, split or placed on
- [x] Track mute / hide
- [x] Drag elements in time and between tracks, group move, new track when dropped between tracks or on an incompatible one
- [x] Trim both edges (limited by source and neighbours)
- [x] Split, split-left, split-right (selection or everything under the playhead)
- [x] Ripple editing (delete, trim, move, split-left close gaps)
- [x] Snapping to edges, playhead and bookmarks, with indicator and toggle
- [x] Zoom (Ctrl+wheel around the cursor, buttons, Fit) and scrolling
- [x] Selection: click, shift/ctrl-click, box select, select all, deselect
- [x] Copy / paste at playhead, duplicate
- [x] Delete
- [x] Undo / redo of every edit (snapshot history; drags record one step)
- [x] Ruler with timecode, scrubbing
- [x] Mute / hide selected elements
- [x] Extract / recover source audio
- [~] Keyframes on the timeline: shown on selected clips, click to select and seek, Delete removes; dragging keyframes to retime and the graph editor aren't ported

### Icons
- [x] SVG icons from Hugeicons (the web editor's set) plus the web's own ripple icon, embedded in the binary (`assets/icons/`, `src/ui/icons.rs`) and tinted with the theme; no Unicode glyphs as icons

### Keyboard shortcuts (`actions/definitions.ts`)
- [x] space/k, j/l, ←/→, shift+←/→, home/enter, end
- [x] s, q, w
- [x] backspace/delete, ctrl+c, ctrl+v, ctrl+d
- [x] ctrl+a, escape, n
- [x] ctrl+z, ctrl+shift+z / ctrl+y
- [x] Desktop extras: ctrl+s / ctrl+shift+s / ctrl+o / ctrl+n / ctrl+i / ctrl+e, b (bookmark), ctrl+= / ctrl+-
- [-] Rebinding shortcuts (`keybindings-store.ts`) — fixed bindings, listed in **Shortcuts**

### Preview & playback (`preview/`, `playback-manager.ts`, `audio-manager.ts`)
- [x] Composed frame at the playhead, rendered on a background GPU thread
- [x] Play / pause at the project fps
- [x] Audio mixed from all sources; the audio clock drives the playhead, so picture follows sound (verified: 3.04s of wall time → playhead 3.067s, showing the frame stamped 3.067; captured output is real-time and matches the edit)
- [x] Seek / scrub
- [x] Transform handles: move (snaps to centre lines), corner scale, rotate (shift snaps 15°), click to select the topmost element
- [~] Guides: rule-of-thirds grid; platform safe-area overlays (`guides/definitions/platforms.tsx`, TikTok layout) not ported
- [~] Text editing on canvas (`text-edit-overlay.tsx`) — edit text in the properties panel instead (`\n` for new lines)

### Properties panel (`components/editor/panels/properties/`)
- [x] Transform: position, scale (locked or per axis), rotation, flip, reset
- [x] Opacity
- [x] All 17 blend modes (render test for multiply/normal)
- [x] Effects on elements: add, toggle, remove, params (Gaussian blur)
- [x] Masks: all nine types (split, cinematic bars, rectangle, ellipse, heart, diamond, star, text, custom path) with feather, invert, stroke; params from the definitions (custom path points are created by the definition's defaults; on-canvas point editing isn't ported)
- [x] Keyframes: diamond per property adds/removes a key at the playhead, editing an animated property keys it, easing (linear/hold/bezier) per key, clear per property; animated values play back and export
- [x] Speed: presets, custom rate, maintain pitch (overlap-add time stretch)
- [x] Audio: volume in dB (keyframable), mute
- [x] Text: content, font, size, colour (keyframable), alignment, bold/italic/underline/strike, letter spacing, line height, background box (colour and paddings/offsets/radius keyframable)
- [x] Graphic params: fill, stroke (alignment), corner radius, sides, points, …
- [x] Adjustment layer params

### Content (`text/`, `stickers/`, `graphics/`, `effects/`, `background/`, `fonts/`, `gradients/`)
- [x] Text layout and rendering like the canvas (size relative to canvas height, line height, letter spacing, decorations, background box)
- [x] System fonts with fallbacks (Arial → Liberation Sans/DejaVu, …)
- [-] Google Fonts download — network service; system fonts only
- [x] Shapes (rectangle, ellipse, polygon, star) with stroke alignment
- [x] Country flag stickers (the web's SVGs, rendered with resvg) with search
- [-] Logo/icon stickers fetched from Iconify at runtime — network service
- [x] Adjustment layers (effect elements)
- [x] Background: solid colour, CSS gradients and the Pattern Craft presets, blur of the main track

### Subtitles / captions (`subtitles/`, `transcription/`)
- [x] Import .srt
- [x] Import .ass / .ssa with styles (fonts, colours, alignment, margins, background boxes)
- [x] Captions become text elements on a new top track
- [-] Speech-to-text transcription (in-browser Whisper) — out of scope

### Export (`export/`, `scene-exporter.ts`, `renderer-manager.ts`)
- [x] MP4: H.264 (OpenH264) + AAC — ffprobe: `h264 720x406 30/1`, `aac`
- [x] WebM: AV1 (rav1e) + Opus — ffprobe: `av1`, `opus` (test)
- [x] Quality presets low / medium / high / very high
- [x] Include-audio toggle
- [x] Progress bar
- [x] Cancel (the partial file is removed; test)
- [x] Even dimensions: 720×405 exports at 720×406, like `50bc02b7` (test + manual run)

### Animated images (`2b3bb21c`)
- [x] Decode all frames of GIF / WebP / APNG with their delays; ≤10ms → 100ms
- [x] Frame for (trimStart + clip-local time) mod loop length, looping for the whole clip (tests: loop, trimStart offset)
- [x] Same in preview and export (export frames at 0.5/1.2/1.6/2.8/4.6s show GIF frames 0,1,0,1,0)

### Added on request (not in the web editor)
- [x] **Transitions** between adjacent clips on a track: cross-dissolve, dip to black, wipe left/right, slide left/right; centred on the cut, with audio crossfade; Transitions tab, properties section, timeline markers; dropped when the clips separate (render test for every kind, mixer test)
- [x] **Connect to Claude Code** (Settings tab): starts an MCP server inside the app (streamable HTTP on 127.0.0.1, bearer token in `mcp.json` with mode 600, browser `Origin` requests refused) and runs `claude mcp add --scope user --transport http opencut … --header "Authorization: Bearer …"`. 19 tools: project summary, import, add media/text, update element, keyframes, trim, split, delete, transitions, settings, seek/play/pause, undo/redo, save, render a frame as an image, export (optionally waiting) and export status. Verified with a stand-in `claude` on PATH (records the exact command) and by building, rendering and exporting a project over HTTP.
- [x] **Performance**: see below.
- [~] **Simple / Advanced editing** (header switch, remembered in `edit-mode.json`). Simple hides the razor tool, split-left/right, duplicate, bookmarks, ripple, linked selection, track adding and heights, track lock/solo (unless in use), frame stepping, the grid, the Effects/Adjust/Settings tabs, and the blending, masks, effects and keyframe sections. Keyframe diamonds show only on properties that are already animated. Builds, passes clippy and tests, and launches; not yet checked by eye.
- [~] **Motion and a calmer layout** (`ui/motion.rs`): menus, dialogs, tooltips, tab contents and the properties panel fade and rise in; the mode switch's thumb slides; toolbar zoom and Fit animate; the status bar is now a toast that rises in and fades out after a few seconds. File commands moved into a File menu, toolbars use ghost icon buttons with tooltips, and the panels are rounded cards. GPUI only animates an element as it appears, so hover states still change instantly.

### Not ported (web-only)
- [-] Auth, blog, changelog, landing, roadmap, sponsors, feedback, sitemap
- [-] Mobile gate, onboarding dialog, storage persistence dialog
- [-] Sound library search (`sounds/`, `app/api/sounds`) — server API with a Freesound key
- [-] Diagnostics overlay (`diagnostics/`)

## Performance

`cargo run --release -p opencut-engine --example bench -- clip.mp4 anim.gif`
(1280×720 H.264 clip, GIF overlay, text). Measured on the development VM, which
has no GPU: Vulkan is lavapipe on 4 CPU cores, so "GPU" work competes with
decoding and encoding for the same cores.

| | before | after | |
| --- | --- | --- | --- |
| Preview render 960×540 | 27.6 ms | 7.5 ms | 3.7× |
| Full render 1920×1080 | 64.7 ms | 14.9 ms | 4.3× |
| Scrubbing (back and forth) | 11.1 ms | 6.1 ms | 1.8× |
| Export 1080p MP4 | 11.3 fps | 48.5 fps | 4.3× |
| H.264 encode alone (`encode_bench`) | 34.3 ms | 12.4 ms | 2.8× |

The 10× target was not reached on this machine. What's left is mostly the
composite itself running on the CPU through lavapipe (one full-frame pass for
the video layer plus the 8 MB readback) and H.264 encoding sharing the same
four cores; on a machine with a real GPU the composite takes about a
millisecond. Not measured on real GPU hardware.

### All of the later changes together

Commit `37491b39` against everything below it, both built and run in one
session on an M1 (8 cores, screen locked), two runs each:

| | before | after |
| --- | --- | --- |
| Longest wait at a cut, 4K | 1754-1835 ms | 32-34 ms |
| Longest wait at a cut, 1080p | 385-402 ms | 15-16 ms |
| App CPU playing 4K, window not drawn | 304% | 19% |
| App memory, 4K over five cuts | 2408 MB | 1010 MB |
| The same plus an imported hour of sound | 3837 MB | 1103 MB |
| UI thread per playback frame, 300 clips | 17.5 ms | 1.8 ms |
| UI thread per playback frame, 1 clip | 3.2 ms | 0.7 ms |
| Export 1080p from 4K | 42-47 fps | 61-62 fps |
| Export 1080p from 1080p | 88-131 fps | 146 fps |
| Tight-loop 4K preview renders (worse) | 12 ms | 19-20 ms |
| Keeps the Mac awake when idle | yes | no |

### Decoding ahead, and the Mac's video engine

The figures above come from a machine without a GPU, which hid two problems
that show on a real Mac: each frame was decoded only once the preview asked
for it, and FFmpeg was built without VideoToolbox. Now:

- Each clip decodes a few frames ahead on its own thread, and clips are opened
  1.5s before they start (`crates/engine/src/streams.rs`).
- Decoders of clips off screen are closed, all but the last three, and the
  frame cache of each is limited to 192 MB.
- macOS decodes video and encodes H.264 in hardware, and falls back to
  software. `OPENCUT_NO_HWACCEL=1` turns it off. Needs the FFmpeg build from
  `bun run crates/media/setup/setup.ts` (rerun it after updating).

Same bench on an M1 (8 cores), 6s clips at 30fps:

| | 1080p H.264 before | after | 4K HEVC before | after |
| --- | --- | --- | --- | --- |
| Playback, average wait per frame | 15 ms | 4 ms | 45 ms | 3-6 ms |
| Playback, longest wait (at a cut) | 390-430 ms | 12-18 ms | 1746 ms | 20-33 ms |
| Export 1080p MP4 | 130-134 fps | 148-151 fps | 46 fps | 59-63 fps |
| Peak memory of the bench | 1.2 GB | 0.8 GB | 3.2 GB | 1.1 GB |

Preview renders in a tight loop got slower for 4K (12 to 16-20 ms), since the
video engine decodes one frame at a time; that still keeps up with 60fps
only just. The app itself, playing 4K over five cuts, went from 307% to
11-16% CPU, measured with the screen locked, so without drawing the window.

### Drawing only what changed

The whole window was one GPUI view, so every playback frame, hover and
animation step rebuilt every panel and every clip. The panels are now cached
views (`apps/desktop/src/ui/panels.rs`): `notify` still redraws them all, and
frequent changes are `EditorEvent`s that redraw only what they affect. The
playhead is its own view over the timeline. Clips narrower than 12px draw as
plain blocks, since GPUI's cost grows quickly with the number of shapes.

Time on the UI thread, drawn offscreen in GPUI's test window (layout and
drawing, without text shaping or the GPU), release build on an M1:

| | before | after |
| --- | --- | --- |
| A playback frame, 1 clip | 3.2 ms | 0.7 ms |
| A playback frame, 300 clips in view | 18.9 ms | 1.8 ms |

`cargo test --release -p opencut-desktop draw_times -- --ignored --nocapture`

### Sound kept on disk

Every imported file's sound is decoded whole, which held 1.4 GB in memory per
hour. Anything over about 20s now goes to an unnamed temporary file that is
memory-mapped (`crates/media/src/audio.rs`); the samples are the same. It
takes that much free disk space while the project is open, and falls back to
memory without it. One hour of AAC (`audio_bench`, M1): peak memory 1498 MB
before, 124 MB after; decoding 1.8s before, 1.9s after.

Pressing play no longer works out every waveform again, and two loads at once
no longer decode a file twice.

### Audio output only while playing

The output used to run from launch to quit, which keeps the audio hardware on
and stops a Mac from going to sleep (`pmset -g assertions`). It now starts with
playback and stops 3s after a pause.

### Tried without a gain

Full link-time optimisation with one codegen unit: same speed within noise in
`bench` and `draw_times`, a 30% smaller binary, 5 minutes to build.

## Desktop changes to the shared crates

- `gpu`: no wgpu debug/validation flags on native builds — the Vulkan loader
  crashes naming objects when two devices exist at once (preview + export).
- `compositor`: re-exports `EffectUniformValueDescriptor`; `LayerDescriptor`
  gains `opaque`; fast path for plain layers, occlusion culling, rotation
  cos/sin passed as uniforms.
- `time`: package renamed `opencut-time` (clashed with crates.io `time`).

## Blockers and workarounds

- **FFmpeg prebuilt link 404s.** The BtbN autobuild pinned in
  `crates/media/setup/ffmpeg.json` has expired and the fork has no release from
  `media-deps.yml` yet. Workaround: `bun run crates/media/setup/setup.ts
  --from-source` (the CI recipe). To fix properly: run the *Media dependencies*
  workflow and `pin.ts` the release.
- **No H.264 / VP9 / AV1 encoder in the LGPL FFmpeg build** (`--disable-autodetect`,
  no external libraries). Exports encode H.264 with OpenH264 (BSD, built from
  source by the `openh264` crate) and AV1 with rav1e (pure Rust); FFmpeg muxes
  and encodes AAC/Opus. WebM therefore uses AV1 rather than VP9.
- **FFmpeg location.** `setup.ts` now links `.cache/media/host` to the build for
  the current machine; `.cargo/config.toml` points `FFMPEG_DIR` there. Binaries
  get an rpath to it at build time; shipping needs the libraries bundled (not
  done).
- **No xdg-desktop-portal ⇒ no file picker** on some Linux setups: the app falls
  back to a typed-path dialog (`OPENCUT_NO_FILE_PICKER=1` forces it).
- **GPUI on a display without a window manager** only redraws on input events;
  normal desktops are unaffected.
- **No audio device** (e.g. headless): playback runs on a timer clock and is
  silent. `OPENCUT_AUDIO_CAPTURE=<file>` writes what playback plays (raw f32
  stereo, 48 kHz), which is how sync was verified here.

## How it was verified

- `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D
  warnings`, `cargo test --workspace` (167 tests) pass.
- The app was run on an Xorg dummy display (lavapipe Vulkan) and driven with
  `xdotool`: import clip.mp4 (H.264 + AAC), spinner.gif (animated), still.png
  and music.wav → add to the timeline → scale/move the GIF in the inspector
  and with preview handles → drag the music clip, trim the video → split with
  S, undo/redo → play 3s with audio (captured, real-time, matches the edit)
  → canvas 720×405 → Export → `ffprobe`: `h264,720,406,30/1,270` + `aac`; GIF
  counter in the exported frames loops 0,1,0,1,0.
- Repeated over MCP after the performance changes with the same result.
