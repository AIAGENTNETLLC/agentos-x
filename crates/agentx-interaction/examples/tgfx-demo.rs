//! tgfx-demo — agentx-interaction crate-level render smoke test (Linux-only)
//!
//! Phase3: validates VelloRenderer (wgpu 29.0.3 + vello 0.9.0) inside the crate.
//! Uses the crate public API (VelloRenderer) — does NOT directly import wgpu/vello.
//! Runs headless on llvmpipe (Mesa software renderer).
//! Outputs /tmp/agentx-tgfx-frame.png with pixel verification.
//!
//! Run:
//!   cargo run --example tgfx-demo -p agentx-interaction

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("tgfx-demo is Linux-only");
}

#[cfg(target_os = "linux")]
fn main() {
    use agentx_interaction::gui::render::VelloRenderer;

    eprintln!("[tgfx-demo] agentx-interaction crate example starting...");
    eprintln!("[tgfx-demo] VelloRenderer (wgpu 29.0.3 + vello 0.9.0) headless on llvmpipe");

    let width = 800u32;
    let height = 600u32;

    let mut renderer = VelloRenderer::new(width, height)
        .expect("[tgfx-demo] VelloRenderer::new failed");

    eprintln!("[tgfx-demo] VelloRenderer ready, rendering frame...");

    let pixels = renderer.render_to_png()
        .expect("[tgfx-demo] render_to_png failed");

    eprintln!(
        "[tgfx-demo] rendered {} pixels ({}x{})",
        pixels.len() / 4, width, height
    );

    // Pixel verification — prove non-black frame
    let center_idx = ((height / 2) as usize * width as usize + (width / 2) as usize) * 4;
    let bg_idx = (10 * width as usize + 10) * 4;
    eprintln!(
        "[tgfx-demo] pixel check center({},{}) RGBA=({},{},{},{})",
        width / 2, height / 2,
        pixels[center_idx], pixels[center_idx + 1],
        pixels[center_idx + 2], pixels[center_idx + 3]
    );
    eprintln!(
        "[tgfx-demo] pixel check bg(10,10)    RGBA=({},{},{},{})",
        pixels[bg_idx], pixels[bg_idx + 1],
        pixels[bg_idx + 2], pixels[bg_idx + 3]
    );

    // Assert non-black: background should be deep purple (40,14,96)
    assert_ne!(
        (pixels[bg_idx], pixels[bg_idx + 1], pixels[bg_idx + 2]),
        (0u8, 0u8, 0u8),
        "frame is pure black — render failed"
    );

    // Write PNG using png crate (dev-dependency)
    let output_path = "/tmp/agentx-tgfx-frame.png";
    let file = std::fs::File::create(output_path)
        .expect("[tgfx-demo] cannot create PNG file");
    let mut enc = png::Encoder::new(file, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().expect("[tgfx-demo] PNG header failed");
    writer.write_image_data(&pixels).expect("[tgfx-demo] PNG write failed");

    eprintln!(
        "[tgfx-demo] PNG saved -> {} ({}x{}) — crate-example VelloRenderer verified OK",
        output_path, width, height
    );
}
