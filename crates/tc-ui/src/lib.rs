//! Scene building, hit testing, overlays, interaction.

pub mod card;
pub mod chrome;
pub mod dialog;
pub mod dock;
pub mod empty;
pub mod fmt;
pub mod frames;
pub mod fullscreen;
pub mod help;
pub mod input;
pub mod interact;
pub mod jump;
pub mod links;
pub mod login;
pub mod menu;
pub mod overlay;
mod polyline;
pub mod route;
pub mod subs;
pub mod toasts;
pub mod world;

use input::{Hit, UiInput};
use tc_types::{Scene, Vec2};

pub fn build_scene(i: &UiInput) -> Scene {
    let mut world = Vec::new();
    let mut screen = Vec::new();
    if i.fullscreen.is_some() {
        // Only the terminal, plus what must stay reachable: toasts and modals.
        fullscreen::build(i, &mut screen);
        overlay::build_fullscreen_overlays(i, &mut screen);
        return Scene {
            camera: i.camera,
            viewport: i.viewport,
            world,
            screen,
        };
    }
    world::build_world(i, &mut world);
    world::build_screen(i, &mut screen); // empty state
    overlay::build_overlays(i, &mut screen);
    Scene {
        camera: i.camera,
        viewport: i.viewport,
        world,
        screen,
    }
}

pub fn hit_test(i: &UiInput, screen_pt: Vec2) -> Hit {
    if i.fullscreen.is_some() {
        return overlay::hit_fullscreen_overlays(i, screen_pt)
            .or_else(|| fullscreen::hit(i, screen_pt))
            .unwrap_or(Hit::None);
    }
    overlay::hit_overlays(i, screen_pt).unwrap_or_else(|| world::hit_world(i, screen_pt))
}
