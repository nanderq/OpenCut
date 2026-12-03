# Porting the web editor to the desktop app

Source of truth: `origin/fix/even-export-dimensions` (`origin/deploy` plus the
even-export-dimensions fix and animated image playback). This file inventories
`apps/web/src` on that branch and tracks what the GPUI app in `apps/desktop`
does today. Tick an item only when it works in the desktop app and is covered by
a test or a recorded manual run.

Legend: `[x]` done and verified · `[ ]` not done · `[~]` partly done (see note) ·
`[-]` deliberately not ported (reason given).

## Architecture

| Web (`apps/web/src`, `rust/`)                 | Desktop                                     |
| --------------------------------------------- | ------------------------------------------- |
| `rust/crates/{time,gpu,effects,masks,compositor,bridge}` | `crates/` (same code, reused directly)      |
| `timeline/`, `project/`, `animation/`, `commands/`, `ripple/`, `retime/`, `subtitles/`, ... | `crates/editor` (model + edit operations, no GPU) |
| `media/`, mediabunny, WebCodecs               | `crates/media` (FFmpeg libraries via FFI)   |
| `services/renderer/`, `core/managers/renderer-manager.ts`, audio manager | `crates/engine` (scene → frame descriptor, CPU rasterising, wgpu compositor, audio mix, export) |
| React panels                                  | `apps/desktop` (GPUI)                       |

## Inventory

### Project & storage (`project/`, `services/storage/`, `core/managers/project-manager.ts`, `save-manager.ts`)
- [ ] Create a project (name, canvas size preset/custom, fps, background)
- [ ] Save project to disk (JSON, same shape as the web `TProject`)
- [ ] Open project from disk
- [ ] Autosave / dirty indicator
- [ ] Recent projects list
- [ ] Rename project
- [ ] Project settings: canvas size presets (1920x1080, 1080x1920, 1080x1080, 1440x1080) and custom
- [ ] Project settings: fps presets (24/25/30/60/120)
- [-] Storage migrations v0→v20 (IndexedDB/OPFS specific; desktop starts at the current schema)
- [ ] Scenes (create / rename / delete / switch) and bookmarks

### Media library (`media/`, `core/managers/media-manager.ts`)
- [ ] Import video
- [ ] Import audio
- [ ] Import still images (PNG, JPEG, WebP, ...)
- [ ] Import animated GIF / WebP / PNG (APNG); format sniffed from magic bytes
- [ ] Probe duration, dimensions, fps, audio presence
- [ ] Thumbnails
- [ ] Remove media asset (and its elements)
- [ ] Drag from library onto the timeline / add at playhead
- [ ] Audio waveforms on the timeline
- [-] Paste media from the system clipboard (`use-paste-media.ts`) — browser-only API; file import covers it

### Timeline (`timeline/`, `commands/timeline/`, `ripple/`, `selection/`, `clipboard/`)
- [ ] Tracks: main video track, overlay tracks (video/text/graphic/effect), audio tracks
- [ ] Track mute / hide
- [ ] Element placement rules (track compatibility, auto-create track)
- [ ] Drag elements (move in time and between tracks, group move)
- [ ] Trim (left / right edge resize)
- [ ] Split at playhead, split-left, split-right
- [ ] Ripple editing toggle (delete/move closes gaps)
- [ ] Snapping (element edges, playhead, bookmarks) with toggle
- [ ] Zoom (ctrl+wheel, slider) and horizontal scroll
- [ ] Selection: click, shift/ctrl-click, box select, select all, deselect
- [ ] Copy / paste at playhead, duplicate
- [ ] Delete selected
- [ ] Undo / redo (command history)
- [ ] Ruler with timecode, playhead scrubbing
- [ ] Bookmarks (toggle at playhead)
- [ ] Mute / hide selected elements
- [ ] Extract / recover source audio (`toggle-source-audio`)
- [ ] Keyframe display on elements

### Keyboard shortcuts (`actions/definitions.ts`)
- [ ] space/k play-pause, j/l seek ±1s, left/right frame step, shift+left/right ±5s
- [ ] home/enter go to start, end go to end
- [ ] s split, q split-left, w split-right
- [ ] backspace/delete delete, ctrl+c copy, ctrl+v paste, ctrl+d duplicate
- [ ] ctrl+a select all, escape cancel/deselect, n toggle snapping
- [ ] ctrl+z undo, ctrl+shift+z / ctrl+y redo

### Preview & playback (`preview/`, `core/managers/playback-manager.ts`, `audio-manager.ts`)
- [ ] Render the composed frame at the playhead
- [ ] Play / pause at project fps
- [ ] Audio playback mixed from all audio sources, in sync with video
- [ ] Seek / scrub
- [ ] Transform handles on canvas (move / scale / rotate)
- [ ] Guides overlay (grid, platform safe areas)
- [ ] Text edit overlay

### Inspector (`components/editor/panels/properties/`, `rendering/components/`, ...)
- [ ] Transform: position, scale, rotation
- [ ] Opacity
- [ ] Blend modes (all 17)
- [ ] Effects on elements (add / remove / toggle / params): Gaussian blur
- [ ] Masks: rectangle, ellipse, diamond, heart, star, split, cinematic bars, text, custom path; feather, invert, stroke
- [ ] Keyframe animation: toggle keyframe per property, interpolation (linear / hold / bezier), playback of animated values
- [ ] Speed / retime (rate presets, maintain pitch)
- [ ] Audio: volume, mute
- [ ] Text properties (content, font, size, colour, alignment, weight, style, decoration, letter spacing, line height, background box)
- [ ] Graphic params (fill, stroke, corner radius, sides, points, ...)

### Content (`text/`, `stickers/`, `graphics/`, `effects/`, `background/`, `fonts/`)
- [ ] Text elements with layout (wrapping, alignment, background box)
- [ ] Fonts: system fonts
- [-] Google Fonts download (`fonts/google-fonts.ts`) — needs network + API; system fonts only for now
- [ ] Stickers: shapes provider
- [ ] Stickers: flags provider
- [-] Stickers: logos/icon providers that fetch from Iconify at runtime — network service
- [ ] Graphics: rectangle, ellipse, polygon, star (fill + stroke)
- [ ] Adjustment layers (effect elements on an effect track)
- [ ] Background: solid colour
- [ ] Background: blur (blurred cover copy of the main track)
- [ ] Background: gradients (`gradients/`)

### Subtitles / captions (`subtitles/`, `transcription/`)
- [ ] Import .srt
- [ ] Import .ass / .ssa (styles → text element properties)
- [ ] Insert captions as text elements on a new track
- [-] Speech-to-text transcription (in-browser Whisper) — out of scope for this port

### Export (`export/`, `services/renderer/scene-exporter.ts`, `renderer-manager.ts`)
- [ ] MP4 (H.264 + AAC)
- [ ] WebM
- [ ] Quality presets (low / medium / high / very high)
- [ ] Include audio toggle
- [ ] Progress reporting
- [ ] Cancel
- [ ] Canvas size rounded to even dimensions (`50bc02b7`)

### Animated images (`2b3bb21c`)
- [ ] Decode all frames of GIF / animated WebP / APNG with delays (≤10ms → 100ms)
- [ ] Frame for (trimStart + clip-local time) mod loop length, looping for the whole clip
- [ ] Same in preview and export

### Not ported (web-only)
- [-] Auth, blog, changelog, landing, roadmap, sponsors, feedback, sitemap (`app/`, `auth/`, `blog/`, ...)
- [-] Mobile gate, onboarding dialog, storage persistence dialog
- [-] Sound library search (`sounds/`, `app/api/sounds`) — server API with a Freesound key
- [-] Transitions tab — "coming soon" in the web editor too

## Blockers and workarounds

(Recorded as they come up.)
