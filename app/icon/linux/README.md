# Linux icon exports

These committed PNGs flatten the light SVG artwork in `../AppIcon.icon/Assets/`,
back to front: background, sleepers, inner-y, y. Apple-only glass and shadow
settings are not applied. Sizes: 16, 24, 32, 48, 64, 128, 256, 512 pixels.

Exported once with `rsvg-convert` 2.62.1: combine the four SVG bodies under one
`<svg viewBox="0 0 1024 1024">`, giving each layer's `g` gradient a unique id
(and changing its `url(#g)` reference), then run
`rsvg-convert -w SIZE -h SIZE -o SIZE.png combined.svg` for each size.
Packaging needs no SVG renderer or Apple tools.
