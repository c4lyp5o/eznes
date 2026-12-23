//! The user interface: a lightweight, self-drawn front end (launcher, ROM
//! browser, pause menu, status bar) rendered into the same framebuffer the
//! emulator presents. No toolkit: the widgets and the 5x7 font are ours, so
//! the default build keeps zero GUI dependencies. Only `app` (the window
//! loop) needs the `window` feature; the rest is plain, testable code.

pub mod audio;
pub mod config;
pub mod draw;
pub mod font;
pub mod pad;
pub mod widgets;

#[cfg(feature = "window")]
pub mod app;
#[cfg(feature = "window")]
pub mod gamepad;
