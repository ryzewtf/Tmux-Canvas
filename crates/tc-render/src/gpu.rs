use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Latches once the device is lost; shared with wgpu's callbacks.
#[derive(Clone, Default)]
struct LostFlag(Arc<AtomicBool>);

impl LostFlag {
    fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Backends to try in order: Vulkan alone first, since `Backends::all()` also loads the GL
/// stack (≈110 MB with Mesa); everything else only when no Vulkan adapter is found.
pub fn backend_attempts() -> [wgpu::Backends; 2] {
    [wgpu::Backends::VULKAN, wgpu::Backends::all()]
}

/// False for a software (CPU) adapter on an attempt that isn't the last resort: a hardware
/// GL driver beats lavapipe.
fn usable(backends: wgpu::Backends, kind: wgpu::DeviceType) -> bool {
    kind != wgpu::DeviceType::Cpu || backends == wgpu::Backends::all()
}

/// Runs `open` for each of `backend_attempts` until one gives a usable `Gpu`; logs each
/// failure and the fallback. Err: the last attempt's error.
pub fn first_backend(
    mut open: impl FnMut(wgpu::Backends) -> Result<Gpu, String>,
) -> Result<Gpu, String> {
    let mut err = String::new();
    for (i, backends) in backend_attempts().into_iter().enumerate() {
        if i > 0 {
            log::warn!("{err}; trying every backend (uses more memory)");
        }
        match open(backends) {
            Ok(g) if usable(backends, g.adapter.get_info().device_type) => return Ok(g),
            Ok(g) => err = format!("only a software adapter ({})", g.adapter.get_info().name),
            Err(e) => err = e,
        }
    }
    Err(err)
}

#[derive(Clone)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    lost: LostFlag,
}

impl Gpu {
    /// `backend_attempts`, HighPerformance, no surface; None if no adapter.
    /// One device per process, shared by clones: the NVIDIA Vulkan driver deadlocked when
    /// parallel tests created and dropped their own devices.
    pub fn offscreen() -> Option<Gpu> {
        static SHARED: OnceLock<Option<Gpu>> = OnceLock::new();
        SHARED.get_or_init(Gpu::create_offscreen).clone()
    }

    fn create_offscreen() -> Option<Gpu> {
        first_backend(|backends| {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            Gpu::open(instance, None, wgpu::PowerPreference::HighPerformance)
                .ok_or_else(|| format!("no {backends:?} adapter"))
        })
        .ok()
    }

    /// True once the device is lost (e.g. after suspend) or out of memory; the caller must
    /// rebuild the `Gpu`, its `Renderer` and the surface.
    pub fn is_lost(&self) -> bool {
        self.lost.get()
    }

    /// `power`: LowPower picks the integrated GPU on a laptop (config `[gpu] prefer`).
    pub fn for_surface(
        instance: wgpu::Instance,
        surface: &wgpu::Surface<'static>,
        power: wgpu::PowerPreference,
    ) -> Option<Gpu> {
        let gpu = Gpu::open(instance, Some(surface), power)?;
        // Only for the window: offscreen (test) devices keep wgpu's panic on validation errors.
        let lost = gpu.lost.clone();
        gpu.device
            .on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
                log::error!("wgpu: {e}");
                // Device-lost errors arrive through the lost callback, not here.
                if matches!(e, wgpu::Error::OutOfMemory { .. }) {
                    lost.set();
                }
            }));
        Some(gpu)
    }

    fn open(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface<'static>>,
        power: wgpu::PowerPreference,
    ) -> Option<Gpu> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: power,
            compatible_surface: surface,
            ..Default::default()
        }))
        .map_err(|e| log::warn!("no GPU adapter: {e}"))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tc-render"),
            ..Default::default()
        }))
        .map_err(|e| log::warn!("GPU device request failed: {e}"))
        .ok()?;
        let lost = LostFlag::default();
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, msg| {
            log::error!("wgpu: device lost ({reason:?}): {msg}");
            flag.set();
        });
        Some(Gpu {
            instance,
            adapter,
            device,
            queue,
            lost,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_vulkan_attempt_falls_back_to_every_backend() {
        let Some(gpu) = crate::test_gpu_or_skip() else {
            return;
        };
        let mut seen = Vec::new();
        let got = first_backend(|b| {
            seen.push(b);
            if b == wgpu::Backends::VULKAN {
                Err("no Vulkan loader".to_string())
            } else {
                Ok(gpu.clone())
            }
        });
        assert!(got.is_ok());
        assert_eq!(seen, backend_attempts());
    }

    #[test]
    fn every_attempt_failing_returns_the_last_error() {
        let got = first_backend(|b| Err(format!("{b:?} failed")));
        assert_eq!(
            got.err(),
            Some(format!("{:?} failed", wgpu::Backends::all()))
        );
    }

    #[test]
    fn software_vulkan_is_skipped_but_software_last_resort_is_kept() {
        use wgpu::DeviceType::*;
        assert!(!usable(wgpu::Backends::VULKAN, Cpu));
        assert!(usable(wgpu::Backends::VULKAN, IntegratedGpu));
        assert!(usable(wgpu::Backends::all(), Cpu));
    }

    #[test]
    fn backend_attempts_are_vulkan_then_all() {
        assert_eq!(
            backend_attempts(),
            [wgpu::Backends::VULKAN, wgpu::Backends::all()]
        );
    }

    #[test]
    fn lost_flag_starts_false_and_latches() {
        let f = LostFlag::default();
        assert!(!f.get());
        f.clone().set();
        assert!(f.get(), "clones share the flag");
        f.set();
        assert!(f.get());
    }
}
