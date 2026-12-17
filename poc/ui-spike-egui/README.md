# egui spike (CPU side only)

`cargo run --release` builds and tessellates N line segments the way an egui canvas would, without drawing pixels (no GPU here):
1,000 segments 0.1 ms, 20,000 segments 3.8 ms, 200,000 segments 63 ms (2 million triangles). See `../ui-spike-slint/README.md`.
