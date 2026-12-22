//! Shared vocabulary for every tmuxcanvas crate. No logic beyond tiny helpers.

pub mod geom;
pub mod input;
pub mod model;
pub mod scene;
pub mod status;
pub mod theme;

pub use geom::*;
pub use input::*;
pub use model::*;
pub use scene::*;
pub use status::*;
pub use theme::*;
