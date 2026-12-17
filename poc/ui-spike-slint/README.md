# UI toolkit spike: Signal design in Slint

One screen (top bar, toolpath canvas, inspector with segmented control, fields, primary button, badges) built with
[Slint](https://slint.dev) and the Signal design tokens (light theme, Geist fonts bundled, OFL licence in `fonts/`).
The canvas content is a real CNC pocket toolpath from `../toolpath-rs`, drawn with tiny-skia and shown as an image.

```bash
cargo run --release -- screenshot.png      # headless: Slint software renderer to a PNG, plus timings
```

Measured in this Linux container (single thread, release build): toolpath generation 0.5 ms (85 segments), canvas draw 1.5 ms, whole UI frame
(software renderer, 1280x800) 5 ms, redrawing 200,000 line segments on an 888x696 canvas 55-75 ms. The egui comparison
(`../ui-spike-egui`, CPU side only) took 63 ms to build and tessellate the same 200,000 segments, 3.8 ms for 20,000.

Not verified here: anything on macOS (native menu bar, HiDPI text, window chrome, accessibility, IME), GPU rendering, interaction
(pan/zoom/drag), Tauri. This container has no GPU and no Mac.
