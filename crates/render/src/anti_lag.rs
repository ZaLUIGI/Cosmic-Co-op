//! AMD Anti-Lag (`VK_AMD_anti_lag`): the driver holds each frame back until just before the
//! graphics card can take it, so what the player does shows sooner. Low latency on Linux with an
//! AMD card, where Mesa's RADV has it (Mesa 26.3 and newer).
//!
//! ash 0.38 predates the extension (Vulkan 1.3.291), so its types and its one function are
//! declared here, as the Vulkan headers have them.

use ash::vk;
use std::ffi::{CStr, c_void};

pub const NAME: &CStr = c"VK_AMD_anti_lag";

const PHYSICAL_DEVICE_ANTI_LAG_FEATURES: vk::StructureType = vk::StructureType::from_raw(1_000_476_000);
const ANTI_LAG_DATA: vk::StructureType = vk::StructureType::from_raw(1_000_476_001);
const ANTI_LAG_PRESENTATION_INFO: vk::StructureType = vk::StructureType::from_raw(1_000_476_002);

/// `VkAntiLagModeAMD`.
const MODE_ON: i32 = 1;
const MODE_OFF: i32 = 2;

/// `VkAntiLagStageAMD`: where in the frame the call is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Stage {
    /// Before the frame reads what the player does: the driver sleeps here as long as it sees fit.
    Input = 0,
    /// Just before the frame is presented.
    Present = 1,
}

/// `VkPhysicalDeviceAntiLagFeaturesAMD`.
#[repr(C)]
pub struct Features {
    s_type: vk::StructureType,
    p_next: *mut c_void,
    pub anti_lag: vk::Bool32,
}

impl Default for Features {
    fn default() -> Self {
        Features { s_type: PHYSICAL_DEVICE_ANTI_LAG_FEATURES, p_next: std::ptr::null_mut(), anti_lag: vk::FALSE }
    }
}

impl Features {
    /// The feature turned on, for making the device with.
    pub fn on() -> Self {
        Features { anti_lag: vk::TRUE, ..Features::default() }
    }
}

unsafe impl vk::ExtendsPhysicalDeviceFeatures2 for Features {}
unsafe impl vk::ExtendsDeviceCreateInfo for Features {}

/// `VkAntiLagPresentationInfoAMD`.
#[repr(C)]
struct PresentationInfo {
    s_type: vk::StructureType,
    p_next: *mut c_void,
    stage: Stage,
    frame_index: u64,
}

/// `VkAntiLagDataAMD`.
#[repr(C)]
struct Data {
    s_type: vk::StructureType,
    p_next: *const c_void,
    mode: i32,
    max_fps: u32,
    presentation_info: *const PresentationInfo,
}

type UpdateFn = unsafe extern "system" fn(device: vk::Device, data: *const Data);

/// The device's `vkAntiLagUpdateAMD`.
#[derive(Clone, Copy)]
pub struct AntiLag {
    device: vk::Device,
    update: UpdateFn,
}

impl AntiLag {
    /// The function, from a device made with the extension and its feature on.
    pub fn new(instance: &ash::Instance, device: &ash::Device) -> Option<AntiLag> {
        let handle = device.handle();
        let found = unsafe { instance.get_device_proc_addr(handle, c"vkAntiLagUpdateAMD".as_ptr()) }?;
        // SAFETY: the function the driver gives for this name has this signature.
        let update = unsafe { std::mem::transmute::<unsafe extern "system" fn(), UpdateFn>(found) };
        Some(AntiLag { device: handle, update })
    }

    /// Anti-Lag on, at `stage` of frame `frame` (the same number for both stages of one frame).
    /// At [`Stage::Input`] it may sleep. No frame-rate cap: the game's own does that.
    pub fn mark(&self, stage: Stage, frame: u64) {
        let info = PresentationInfo { s_type: ANTI_LAG_PRESENTATION_INFO, p_next: std::ptr::null_mut(), stage, frame_index: frame };
        let data = Data { s_type: ANTI_LAG_DATA, p_next: std::ptr::null(), mode: MODE_ON, max_fps: 0, presentation_info: &info };
        unsafe { (self.update)(self.device, &data) };
    }

    /// Anti-Lag off, from now on (until the next [`AntiLag::mark`]).
    pub fn off(&self) {
        let data = Data { s_type: ANTI_LAG_DATA, p_next: std::ptr::null(), mode: MODE_OFF, max_fps: 0, presentation_info: std::ptr::null() };
        unsafe { (self.update)(self.device, &data) };
    }
}

/// A long driver sleep can feed back into the next frame's estimate after Linux suspend.
/// Switching the setting off and back on does not clear that history (#98). Keep the
/// fallback local to this device, leaving the player's preference alone.
#[derive(Default)]
pub struct PacingGuard {
    #[cfg(any(target_os = "linux", test))]
    last: Option<(std::time::Instant, std::time::Duration)>,
    blocked: bool,
}

// BOOTTIME includes suspend and is immune to wall clock changes. Instant on
// Linux uses CLOCK_MONOTONIC, which only advances while the machine is awake.
#[cfg(target_os = "linux")]
fn boot_time() -> Option<std::time::Duration> {
    let mut stamp = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the kernel writes into a live, correctly aligned timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut stamp) } != 0 {
        return None;
    }
    Some(std::time::Duration::new(stamp.tv_sec.try_into().ok()?, stamp.tv_nsec.try_into().ok()?))
}

impl PacingGuard {
    pub fn blocked(&self) -> bool {
        self.blocked
    }

    pub fn ready(&mut self) -> bool {
        if self.blocked {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Some(boot) = boot_time() {
            return self.observe(std::time::Instant::now(), boot);
        }
        !self.blocked
    }

    #[cfg(any(target_os = "linux", test))]
    fn observe(&mut self, now: std::time::Instant, boot: std::time::Duration) -> bool {
        if let Some((then, before)) = self.last.replace((now, boot)) {
            let awake = now.saturating_duration_since(then);
            let elapsed = boot.saturating_sub(before);
            self.blocked |= elapsed.saturating_sub(awake) >= std::time::Duration::from_secs(1);
        }
        !self.blocked
    }

    /// Also cover drivers that stall without a detectable clock change.
    pub fn stalled(&mut self, waited: std::time::Duration) -> bool {
        self.blocked |= waited >= std::time::Duration::from_millis(500);
        self.blocked
    }
}

#[cfg(test)]
mod tests {
    use super::PacingGuard;
    use std::time::{Duration, Instant};

    #[test]
    fn anti_lag_survives_a_pause_but_stays_off_after_suspend() {
        let (now, boot) = (Instant::now(), Duration::from_secs(123));
        let sec = Duration::from_secs(1);
        let mut guard = PacingGuard::default();
        assert!(guard.observe(now, boot));
        assert!(guard.observe(now + 20 * sec, boot + 20 * sec));
        assert!(guard.observe(now + 21 * sec, boot + 19 * sec));
        assert!(!guard.observe(now + 22 * sec, boot + 30 * sec));
        assert!(!guard.observe(now + 23 * sec, boot + 31 * sec));
        assert!(guard.blocked());
        assert!(PacingGuard::default().observe(now, boot));
    }

    #[test]
    fn anti_lag_does_not_repeat_a_long_driver_wait() {
        let mut guard = PacingGuard::default();
        assert!(!guard.stalled(Duration::from_millis(33)));
        assert!(guard.stalled(Duration::from_millis(500)));
        assert!(!guard.ready());
    }
}
