//! egui spike, headless: measures what the CPU side of an immediate-mode canvas costs (building and tessellating the shapes for
//! a toolpath). Pixels are not rendered here (that needs a GPU backend, which this container does not have).
use egui::{epaint::PathStroke, pos2, Color32, Context, RawInput, Rect, Shape, Stroke};
use std::time::Instant;
fn main() {
    let ctx = Context::default();
    for n in [1_000usize, 20_000, 200_000] {
        let mut best = f64::MAX; let mut tris = 0;
        for _ in 0..5 {
            let t = Instant::now();
            let mut input = RawInput::default(); input.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1280.0, 800.0)));
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let p = ui.painter();
                    let shapes: Vec<Shape> = (0..n).map(|i| { let a = i as f32 * 0.001;
                        Shape::line_segment([pos2(500.0 + a.cos() * 400.0, 400.0 + a.sin() * 300.0), pos2(500.0 + (a + 0.001).cos() * 400.0 + (i % 7) as f32, 400.0 + (a + 0.001).sin() * 300.0)], Stroke::new(1.0, Color32::BLACK)) }).collect();
                    p.extend(shapes);
                });
            });
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            tris = prims.iter().map(|p| match &p.primitive { egui::epaint::Primitive::Mesh(m) => m.indices.len() / 3, _ => 0 }).sum::<usize>();
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{n} segments: build+tessellate {best:.1} ms, {tris} triangles");
    }
    let _ = PathStroke::NONE;
}
