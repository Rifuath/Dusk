//! Shared pieces for every dusk component.

pub mod calendars;
pub mod config;
pub mod ctx;
pub mod day;
pub mod display;
pub mod dnd;
pub mod filekind;
pub mod gamma;
pub mod glyphs;
pub mod gpu;
pub mod monitor;
pub mod msi;
pub mod groups;
pub mod i3;
pub mod icons;
pub mod input;
pub mod keyboard;
pub mod light;
pub mod mime;
pub mod notebook;
pub mod notes;
pub mod now;
pub mod pulse;
pub mod shelf;
pub mod root;
pub mod storage;
pub mod sys;
pub mod theme;
pub mod tone;
pub mod trash;
pub mod ui;
pub mod updates;
pub mod volume;
pub mod x;

pub use config::Config;
pub use theme::{Palette, Rgb};
