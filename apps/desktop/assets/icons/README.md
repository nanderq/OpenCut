# Icons

SVGs from [Hugeicons](https://hugeicons.com) free (`@hugeicons/core-free-icons` 4.4.0, MIT, see `LICENSE-hugeicons.md`), the set the web editor uses. `ripple.svg` is the web editor's own `OcRippleIcon` (`apps/web/src/components/icons/ui.tsx`).

Colours are `#000`: GPUI draws an SVG as a mask and tints it with the element's text colour. Each file is embedded in the binary by `src/ui/icons.rs`; add new icons there too.
