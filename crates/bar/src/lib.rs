pub mod command;
pub mod desktop;
pub mod icons;
pub mod net;
pub mod panel;
pub mod popup;
pub mod power;
pub mod state;
pub mod strip;
pub mod tray;

pub const CLIENT: &std::ffi::CStr = c"glass-shell bar";
