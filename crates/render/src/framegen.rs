//! Frame generation: a picture made between each two the game draws, so the screen shows twice
//! as many. Two makers' on Vulkan:
//!
//! - AMD's FSR 3 (FidelityFX SDK 2.4.0): its swapchain takes the game's pictures, makes one
//!   between each two from the upscaler's depth and motion vectors and the pictures themselves,
//!   and presents both, paced, from a queue of its own (see [`crate::kits::ffx`]). Reflex is off
//!   with it, as its swapchain is not Vulkan's (its handle is a stand-in).
//! - NVIDIA's DLSS (DLSS-G, through Streamline with the DLSS upscaler): Streamline's hooks on the
//!   swapchain's functions present a picture of its own before each of the game's, made from
//!   what DLSS was given, with the card's optical flow (see [`crate::kits::dlss`]). Its Reflex
//!   is Streamline's, always on.
//!
//! Chosen in the settings with an upscaler of its maker's kit or one it takes (FSR's with FSR or
//! XeSS, DLSS's with DLSS), as it uses what that upscaler is given; at the next start, as its
//! swapchain and queues are part of how the graphics card is set up. FaceShip's own frame
//! interpolation is off with it (one or the other), and so is the wait for each picture to come
//! up (each maker paces what it shows itself). A picture the upscaler did not run for is shown
//! alone, nothing generated before it.

use crate::kits::dlss;
use crate::kits::ffx::{self, Context, Ffx, FgFrame, Generator};
use ash::vk;
use std::rc::Rc;
use std::sync::Arc;

/// Frame generation as `wanted` in the settings, where its kit is in `kits` (with the
/// validation layer, `debug`). None for Off, a kit missing or failing to load (said why).
pub(crate) fn wanted(wanted: sb4_settings::FrameGeneration, kits: Option<&std::path::Path>, debug: bool) -> Option<FrameGen> {
    use sb4_settings::FrameGeneration as F;
    match wanted {
        F::Off => None,
        F::Fsr => {
            let Some(loader) = kits.and_then(crate::kits::fsr_frame_generation) else {
                eprintln!("[render] FSR frame generation's kit is not there (`sb4 build --fsr` fetches it): shown without frame generation");
                return None;
            };
            Fsr::load(&loader, debug).map(FrameGen::Fsr).map_err(|e| eprintln!("[render] {e}: shown without frame generation")).ok()
        }
        // (DLSS's comes through Streamline, with the upscaler: see [`FrameGen::dlss`].)
        F::Dlss => None,
    }
}

/// Frame generation at work, of one maker or the other.
pub(crate) enum FrameGen {
    Fsr(Fsr),
    Dlss(DlssGen),
}

impl FrameGen {
    /// DLSS's, through `streamline` (the DLSS upscaler's), which readied it with the device.
    pub(crate) fn dlss(streamline: Rc<dlss::Dlss>) -> FrameGen {
        eprintln!("[render] frame generation: NVIDIA DLSS");
        FrameGen::Dlss(DlssGen { dlss: streamline, prepared: false, failed: false, passing: None, shown: 0, drawn: 0 })
    }

    /// FSR's loader, which its swapchain is made through.
    pub(crate) fn ffx(&self) -> Option<&Arc<Ffx>> {
        match self {
            FrameGen::Fsr(fsr) => Some(&fsr.ffx),
            FrameGen::Dlss(_) => None,
        }
    }

    /// Generating pictures (it has not failed), on `sc` (for FSR's, a swapchain of its own).
    pub(crate) fn working(&self, sc: Option<&crate::gpu::Swapchain>) -> bool {
        match self {
            FrameGen::Fsr(fsr) => !fsr.failed && sc.is_some_and(|sc| sc.fsr.is_some()),
            FrameGen::Dlss(nv) => !nv.failed,
        }
    }

    /// Readies the picture being drawn for frame generation, recorded into `cmd`: `depth` and
    /// `motion` (as the upscaler took them, in `SHADER_READ_ONLY_OPTIMAL`), drawn at `render`,
    /// and shown on `sc` at `rect` (left, top, width, height); `hudless` will be what `sc` shows
    /// but for the interface, if it is drawn apart. On a failure, frame generation stops for good.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare(
        &mut self,
        gpu: &crate::gpu::Gpu,
        sc: &crate::gpu::Swapchain,
        cmd: vk::CommandBuffer,
        depth: ffx::Image,
        motion: ffx::Image,
        hudless: Option<ffx::Image>,
        render: vk::Extent2D,
        job: &crate::upscale::Job,
        camera: crate::upscale::Camera,
        rect: (i32, i32, i32, i32),
    ) {
        match self {
            FrameGen::Fsr(fsr) => fsr.prepare(gpu, sc, cmd, depth, motion, hudless, render, job, camera, rect),
            FrameGen::Dlss(nv) => nv.prepare(cmd, rect),
        }
    }

    /// Before a picture is presented on `sc`: one not readied for frame generation (the
    /// upscaler did not run for it) is shown alone, with nothing generated from it. Whether a
    /// picture is generated before it.
    pub(crate) fn presenting(&mut self, sc: &crate::gpu::Swapchain) -> bool {
        match self {
            FrameGen::Fsr(fsr) => fsr.presenting(sc),
            FrameGen::Dlss(nv) => nv.presenting(),
        }
    }

    /// After the picture was presented on `sc`, with one `generated` before it or not: how many
    /// pictures the screen has been given since the last report. For FSR's that is what its
    /// swapchain counts (it can be none while the count runs behind, and more than two after);
    /// where it gives no count, what was asked for.
    pub(crate) fn presented(&mut self, sc: &crate::gpu::Swapchain, generated: bool) -> u32 {
        match self {
            FrameGen::Fsr(fsr) => fsr.presented(sc, generated),
            FrameGen::Dlss(nv) => nv.presented(generated),
        }
    }

    /// Whose frame generation it is.
    pub(crate) fn maker(&self) -> &'static str {
        match self {
            FrameGen::Fsr(_) => "FSR",
            FrameGen::Dlss(_) => "DLSS",
        }
    }

    /// Stops generating before the swapchain is made again or let go, and at the end (with
    /// `sc`, the swapchain, as it is); see [`Fsr::release`].
    pub(crate) fn release(&mut self, gpu: &crate::gpu::Gpu, sc: Option<&crate::gpu::Swapchain>) {
        match self {
            FrameGen::Fsr(fsr) => fsr.release(gpu, sc),
            FrameGen::Dlss(nv) => nv.release(),
        }
    }
}

/// DLSS frame generation at work (Streamline's DLSS-G).
pub(crate) struct DlssGen {
    dlss: Rc<dlss::Dlss>,
    /// The picture about to be presented was readied for frame generation.
    prepared: bool,
    /// It failed: only the game's pictures until the window's swapchain is made again.
    failed: bool,
    /// What DLSS-G last said kept it from making a picture, where that passes: said once.
    passing: Option<String>,
    /// Pictures the screen was given, and of them the game's, for the log at the end.
    shown: u64,
    drawn: u64,
}

impl DlssGen {
    fn prepare(&mut self, cmd: vk::CommandBuffer, rect: (i32, i32, i32, i32)) {
        if self.failed {
            return;
        }
        // (DLSS took the depth and motion vectors already, for the frame being drawn.)
        match self.dlss.tag_shown(cmd, rect) {
            Ok(()) => self.prepared = true,
            Err(e) => self.fail(&e),
        }
    }

    fn presenting(&mut self) -> bool {
        let on = std::mem::take(&mut self.prepared) && !self.failed;
        match self.dlss.set_generation(on) {
            Ok(()) => on,
            Err(e) => {
                self.fail(&e);
                false
            }
        }
    }

    fn presented(&mut self, generated: bool) -> u32 {
        let pictures = match generated {
            // What DLSS-G presented, or why it could not.
            true => match self.dlss.generation_state() {
                Ok(state) => {
                    if state.passing != self.passing {
                        if let Some(why) = &state.passing {
                            eprintln!("[render] DLSS frame generation makes no pictures for now: {why}");
                        }
                        self.passing = state.passing;
                    }
                    state.pictures.clamp(1, 4)
                }
                Err(e) => {
                    self.fail(&e);
                    1
                }
            },
            false => 1,
        };
        self.drawn += 1;
        self.shown += u64::from(pictures);
        pictures
    }

    fn fail(&mut self, why: &str) {
        eprintln!("[render] DLSS frame generation: {why}: shown without it");
        self.failed = true;
        let _ = self.dlss.set_generation(false);
    }

    /// Before the window's swapchain is made again or let go, as NVIDIA's guide asks: off until
    /// the next picture readied for it.
    /// It is tried again with the new swapchain after a failure.
    fn release(&mut self) {
        self.prepared = false;
        self.failed = false;
        let _ = self.dlss.set_generation(false);
    }
}

impl Drop for DlssGen {
    fn drop(&mut self) {
        if self.drawn > 0 {
            eprintln!("[render] DLSS frame generation: {} pictures shown, {} of them drawn by the game", self.shown, self.drawn);
        }
    }
}

/// The pictures a swapchain's count of those shown went up by since it was `last` read, with
/// `count` as now read: `asked` where there is no count, nothing to go by (the first reading, or
/// a count that went back, as when the swapchain was made again), or a jump past what a picture
/// can have brought (a pause in the thread that counts).
pub(crate) fn pictures_since(last: &mut Option<u64>, count: Option<u64>, asked: u32) -> u32 {
    let Some(count) = count else {
        *last = None;
        return asked;
    };
    match last.replace(count) {
        Some(before) if count >= before && count - before <= 8 => (count - before) as u32,
        _ => asked,
    }
}

/// The frame generation context, made for the window's size and kind of picture.
struct Made {
    context: Context,
    /// What it was made for: the swapchain's size and format, and an HDR signal.
    for_: (vk::Extent2D, vk::Format, bool),
}

/// FSR 3 frame generation at work.
pub(crate) struct Fsr {
    ffx: Arc<Ffx>,
    made: Option<Made>,
    /// What the swapchain calls to make a generated picture: kept where it is (the swapchain has
    /// its address) until frame generation is let go.
    generator: Option<Box<Generator>>,
    /// The picture's number, one more each time: a gap starts frame generation over.
    frame_id: u64,
    /// It failed: only the game's pictures from then on.
    failed: bool,
    debug: bool,
    /// The picture about to be presented was readied for frame generation.
    prepared: bool,
    /// The swapchain's count of pictures shown when last read, for the pictures since.
    last_shown: Option<u64>,
}

impl Fsr {
    /// Frame generation through the FidelityFX loader at `loader` (with the validation layer,
    /// `debug`: FidelityFX checks what it is given and says).
    fn load(loader: &std::path::Path, debug: bool) -> Result<Fsr, String> {
        let ffx = Arc::new(Ffx::load(loader, crate::kits::ffx::Generation::Three)?);
        eprintln!("[render] frame generation: AMD FSR 3");
        Ok(Fsr { ffx, made: None, generator: None, frame_id: 0, failed: false, debug, prepared: false, last_shown: None })
    }

    /// See [`FrameGen::prepare`]; the context is made where there is none for `sc`'s size and
    /// kind.
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        gpu: &crate::gpu::Gpu,
        sc: &crate::gpu::Swapchain,
        cmd: vk::CommandBuffer,
        depth: ffx::Image,
        motion: ffx::Image,
        hudless: Option<ffx::Image>,
        render: vk::Extent2D,
        job: &crate::upscale::Job,
        camera: crate::upscale::Camera,
        rect: (i32, i32, i32, i32),
    ) {
        if self.failed || sc.fsr.is_none() {
            return;
        }
        let hdr = sc.signal != crate::gpu::Signal::Sdr;
        let wanted = (sc.extent, sc.format, hdr);
        let mut reset = job.reset;
        if self.made.as_ref().is_none_or(|m| m.for_ != wanted) {
            self.release(gpu, Some(sc));
            match self.ffx.frame_generation(&gpu.instance, gpu.device.handle(), gpu.physical, sc.extent, sc.extent, sc.format, hdr, self.debug) {
                Ok(context) => {
                    self.generator = Some(Box::new(Generator::new(&self.ffx, &context)));
                    self.made = Some(Made { context, for_: wanted });
                    reset = true;
                }
                Err(e) => {
                    eprintln!("[render] {e}: shown without frame generation");
                    self.failed = true;
                    return;
                }
            }
        }
        let (Some(made), Some(generator)) = (&self.made, &self.generator) else { return };
        self.frame_id += 1;
        let frame = FgFrame {
            render,
            depth,
            motion,
            hudless,
            jitter: job.jitter,
            frame_time: job.frame_time,
            reset,
            camera,
            rect,
            enabled: true,
            frame_id: self.frame_id,
        };
        match self.ffx.prepare(&made.context, generator, sc.handle, cmd, &frame) {
            Ok(()) => self.prepared = true,
            Err(e) => {
                eprintln!("[render] {e}: shown without frame generation");
                self.failed = true;
                self.stop(sc);
            }
        }
    }

    fn presented(&mut self, sc: &crate::gpu::Swapchain, generated: bool) -> u32 {
        let asked = 1 + u32::from(generated);
        let count = sc.fsr.as_ref().and_then(|chain| chain.shown(sc.handle));
        let pictures = pictures_since(&mut self.last_shown, count, asked);
        pictures
    }

    fn presenting(&mut self, sc: &crate::gpu::Swapchain) -> bool {
        let prepared = std::mem::take(&mut self.prepared);
        if !prepared {
            self.stop(sc);
        }
        prepared
    }

    /// Tells `sc` to show only the game's pictures (before frame generation's context goes, or
    /// for a frame with nothing to generate from).
    fn stop(&mut self, sc: &crate::gpu::Swapchain) {
        if let Some(made) = &self.made {
            self.frame_id += 1;
            self.ffx.stop_generating(&made.context, sc.handle, self.frame_id);
        }
    }

    /// Lets go of the context (made again for the next picture), with `sc` told first and its
    /// presents waited for, and the GPU done with it: before the swapchain is made again or let
    /// go, and at the end.
    fn release(&mut self, gpu: &crate::gpu::Gpu, sc: Option<&crate::gpu::Swapchain>) {
        self.last_shown = None;
        if self.made.is_none() {
            return;
        }
        if let Some(sc) = sc.filter(|sc| sc.fsr.is_some()) {
            self.stop(sc);
            if let Some(chain) = &sc.fsr {
                chain.wait_for_presents();
            }
        }
        let _ = gpu.wait_idle();
        if let Some(made) = self.made.take() {
            self.ffx.destroy(made.context);
        }
        self.generator = None;
    }
}

#[cfg(test)]
mod tests {
    use super::pictures_since;

    #[test]
    fn the_screens_count_gives_the_pictures_since_it_was_read() {
        let mut last = None;
        // The first reading has nothing to go by: what was asked for.
        assert_eq!(pictures_since(&mut last, Some(10), 2), 2);
        // Two a frame while it generates, one when it does not, none while its count is late
        // and then three to catch up.
        assert_eq!(pictures_since(&mut last, Some(12), 2), 2);
        assert_eq!(pictures_since(&mut last, Some(13), 1), 1);
        assert_eq!(pictures_since(&mut last, Some(13), 2), 0);
        assert_eq!(pictures_since(&mut last, Some(16), 2), 3);
        // A count that went back (the swapchain was made again), or leapt: what was asked for,
        // and the next reading goes from there.
        assert_eq!(pictures_since(&mut last, Some(2), 2), 2);
        assert_eq!(pictures_since(&mut last, Some(4), 2), 2);
        assert_eq!(pictures_since(&mut last, Some(400), 2), 2);
        // No count at all (the swapchain gives none): what was asked for, and no memory of one.
        assert_eq!(pictures_since(&mut last, None, 1), 1);
        assert_eq!(last, None);
        assert_eq!(pictures_since(&mut last, Some(7), 2), 2);
    }
}
