# macOS spike: what to run and what to report

Needs Rust (https://rustup.rs) and the Xcode command line tools. Takes about 5 minutes to build.

```bash
git fetch origin claude/zen-franklin-izspjs && git checkout claude/zen-franklin-izspjs
cd poc/ui-spike-slint
cargo run --release
```

It opens a window (1280x800) with the Signal screen. Please try each item and note pass / fail / odd:

| # | Check | What good looks like |
| --- | --- | --- |
| 1 | Text on a Retina display | Geist is sharp, no blur or doubled edges, same weight as the design |
| 2 | Menu bar | "Datei" and "Ansicht" appear in the macOS menu bar at the top of the screen (not inside the window); "Beenden" quits |
| 3 | Zoom | Two-finger scroll or mouse wheel over the canvas zooms toward the pointer; the label in the lower-left shows the redraw time in ms |
| 4 | Pan | Click-drag on the canvas pans; stays smooth (note the ms value while dragging) |
| 5 | Resize | Drag the window corner: layout follows, canvas image re-renders sharp |
| 6 | Keyboard | Tab to the black button: a blue 2 px ring with a 2 px gap appears; Space or Return prints "generate clicked" in the terminal |
| 7 | Typing | Click a field and type `Fräsen äöüß`; also try a Japanese or emoji input via the macOS keyboard (IME) |
| 8 | VoiceOver (Cmd+F5) | Move through the window: buttons and fields are announced with their labels |
| 9 | Dark mode | The app stays light (only the light theme is implemented); nothing unreadable |
| 10 | CPU while idle | Activity Monitor: near 0% when you are not interacting |

Also send: macOS version, Mac model, a screenshot of the window, and the redraw time in ms at default zoom and at 20x zoom.

To check the headless render on the same machine: `cargo run --release -- --screenshot out.png`.
Known and intended: the canvas is a CPU-drawn image (see `docs/plans/alternative-app-plan.md`, section 19), so large zoom on huge jobs will slow down.
