//! `dusk gpu [on|off]`: turn the NVIDIA card of a hybrid laptop off for good, or back on.
//! The work is done by the root helper in `dusk_core::gpu` (shared with quick settings);
//! this installs it when needed, then runs it through sudo.

use crate::steps::Ctx;
use dusk_core::gpu::HELPER;

type Res = Result<(), Box<dyn std::error::Error>>;

pub fn set(ctx: &Ctx, on: bool) -> Res {
    if !HELPER.current() {
        let (dir, sh, [a, b]) = HELPER.stage()?;
        let r = ctx.sudo(&["sh", "-c", &sh, "sh", &a, &b]);
        let _ = std::fs::remove_dir_all(&dir);
        r?;
    }
    if !on {
        println!("    rebuilding the boot image takes about half a minute…");
    }
    ctx.sudo(&[&HELPER.path(), if on { "on" } else { "off" }])
}
