pub mod command;
pub mod desktop;
pub mod icons;
pub mod net;
pub mod notes;
pub mod panel;
pub mod popup;
pub mod power;
pub mod remote;
pub mod session;
pub mod state;
pub mod strip;
pub mod system;
pub mod todo;
pub mod tray;

pub const CLIENT: &std::ffi::CStr = c"glass-shell bar";
