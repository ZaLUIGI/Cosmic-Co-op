//! Makes the game's Vulkan renderer for a layer that belongs to no window, and says what it got.
//! For checking a Mac's Vulkan setup (MoltenVK) without opening the game: `cargo run -p
//! sb4-render --example gpu_probe`. It also makes the swapchain again with low latency off and on,
//! with vsync on and off, and says each one's images, the layer's drawable count and the present
//! the next frame waits for. Nothing is presented.

#[cfg(target_os = "macos")]
fn main() {
    use objc2_foundation::{CGPoint, CGRect, CGSize};
    use objc2_quartz_core::CAMetalLayer;

    let layer = unsafe { CAMetalLayer::new() };
    unsafe {
        // (Vulkan reads a surface's size from the layer's bounds, which a layer with no view has none of.)
        layer.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 1280.0, height: 720.0 } });
        layer.setDrawableSize(CGSize { width: 1280.0, height: 720.0 });
        layer.setContentsScale(1.0);
    }
    let pointer = objc2::rc::Retained::as_ptr(&layer).cast_mut().cast();
    match sb4_render::probe_vulkan(pointer, (1280, 720)) {
        Ok(lines) => lines.iter().for_each(|line| println!("{line}")),
        Err(e) => {
            eprintln!("gpu_probe: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("gpu_probe is for macOS: it makes the renderer for a CAMetalLayer.");
}
