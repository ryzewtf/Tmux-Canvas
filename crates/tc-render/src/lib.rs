//! wgpu renderer for `Scene`, offscreen PNG.

pub mod atlas;
pub mod background;
pub mod cells;
pub mod composite;
pub mod gpu;
pub mod renderer;
pub mod shapes;
pub mod snapshot;
pub mod text;

pub use cells::TermCache;
pub use gpu::Gpu;
pub use renderer::*;

#[derive(Clone)]
pub struct Fonts {
    pub ui_regular: &'static [u8],
    pub ui_medium: &'static [u8],
    pub ui_semibold: &'static [u8],
    pub terminal_family: String,
}

impl Fonts {
    pub fn bundled(terminal_family: &str) -> Fonts {
        Fonts {
            ui_regular: include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
            ui_medium: include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
            ui_semibold: include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
            terminal_family: terminal_family.to_string(),
        }
    }
}

#[derive(Debug, PartialEq)]
enum SkipDecision {
    Run,
    Skip,
    Panic,
}

fn gpu_skip_decision(have_adapter: bool, env: Option<&str>) -> SkipDecision {
    match (have_adapter, env) {
        (true, _) => SkipDecision::Run,
        (false, Some("1")) => SkipDecision::Panic,
        (false, _) => SkipDecision::Skip,
    }
}

/// Headless GPU for tests: `None` (with a SKIP line) without an adapter, a panic if `TC_REQUIRE_GPU=1`.
#[doc(hidden)]
pub fn test_gpu_or_skip() -> Option<Gpu> {
    let gpu = Gpu::offscreen();
    let env = std::env::var("TC_REQUIRE_GPU").ok();
    match gpu_skip_decision(gpu.is_some(), env.as_deref()) {
        SkipDecision::Run => gpu,
        SkipDecision::Panic => panic!("no GPU adapter and TC_REQUIRE_GPU=1"),
        SkipDecision::Skip => {
            let t = std::thread::current();
            eprintln!("SKIP (no GPU): {}", t.name().unwrap_or("?"));
            None
        }
    }
}

#[cfg(test)]
mod gpu_skip_tests {
    use super::*;

    #[test]
    fn require_gpu_env_turns_skip_into_failure() {
        assert_eq!(gpu_skip_decision(false, Some("1")), SkipDecision::Panic);
        assert_eq!(gpu_skip_decision(false, None), SkipDecision::Skip);
        assert_eq!(gpu_skip_decision(true, Some("1")), SkipDecision::Run);
    }
}
