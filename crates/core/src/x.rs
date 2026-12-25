//! X11 plumbing shared by the bar, pickers and wallpaper.
//!
//! Drawing is done with cairo into a client-side image and pushed with PutImage
//! only when something changed — no GPU, no compositor, no redraw loop.

use crate::{Config, Rgb};
use cairo::{Context, Format, ImageSurface};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use x11rb::wrapper::ConnectionExt as _;

pub use x11rb;

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_DOCK,
        _NET_WM_STRUT,
        _NET_WM_STRUT_PARTIAL,
        _NET_WM_STATE,
        _NET_WM_STATE_STICKY,
        _NET_WM_STATE_ABOVE,
        _NET_WM_DESKTOP,
        _NET_WM_NAME,
        _NET_WM_PID,
        UTF8_STRING,
        _XROOTPMAP_ID,
        ESETROOT_PMAP_ID,
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_WM_CM_S0,
        _DUSK_POPUP,
        _DUSK_GROUP,
        _DUSK_BAR,
    }
}

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
}

// ---------------------------------------------------------------- Settings › Comfort

/// How many pixels a unit is (an f64's bits). Popups and the bar are drawn, placed and clicked in
/// units; one is a pixel until `comfort` says otherwise.
static SCALE: AtomicU64 = AtomicU64::new(1f64.to_bits());
static STILL: AtomicBool = AtomicBool::new(false);
/// Popups stay open: how high the bar is, in pixels, below 0 when it's at the bottom. 0: they don't.
static KEEP: AtomicI32 = AtomicI32::new(0);
/// What a popup is filled with until it's drawn (0xRRGGBB).
static FILL: AtomicU32 = AtomicU32::new(0);

/// Follow Settings › Comfort from here on: the size, the motion, what a click outside does.
/// Programs that don't ask for it (Settings, the lock screen, the apps) stay as they are.
pub fn comfort(cfg: &Config) {
    set_scale(cfg.comfort.scale());
    STILL.store(cfg.comfort.less_motion, Relaxed);
    let bar = if cfg.bar.position == "bottom" { -cfg.bar_px() } else { cfg.bar_px() };
    KEEP.store(if cfg.comfort.keep_open { bar } else { 0 }, Relaxed);
    let Rgb(r, g, b) = cfg.palette().base;
    FILL.store(u32::from_be_bytes([0, r, g, b]), Relaxed);
}

pub fn scale() -> f64 {
    f64::from_bits(SCALE.load(Relaxed))
}

pub fn set_scale(s: f64) {
    SCALE.store(s.to_bits(), Relaxed);
}

/// Less motion: nothing glides or scrolls by itself.
pub fn still() -> bool {
    STILL.load(Relaxed)
}

/// Units → pixels.
pub fn px(units: f64) -> i32 {
    (units * scale()).round() as i32
}

/// Pixels → units.
pub fn units(px: i32) -> f64 {
    px as f64 / scale()
}

/// A unit is one pixel while this lives: for what covers the whole screen.
pub struct Exact(f64);

pub fn exact() -> Exact {
    let was = scale();
    set_scale(1.0);
    Exact(was)
}

impl Drop for Exact {
    fn drop(&mut self) {
        set_scale(self.0);
    }
}

/// Bring the size down as far as it takes for w×h units to fit on a screen of `m` (never under a
/// pixel a unit): a popup taller than the screen would lose its key line. It stays so for this
/// program, so ask for the monitor again after it.
pub fn fit(m: Rect, w: f64, h: f64) {
    let s = scale();
    set_scale((s * (m.w as f64 / w).min(m.h as f64 / h)).max(1.0).min(s));
}

/// A monitor of so many pixels, in units.
fn in_units(m: Rect) -> Rect {
    Rect { x: units(m.x as i32).round() as i16, y: units(m.y as i32).round() as i16, w: units(m.w as i32) as u16, h: units(m.h as i32) as u16 }
}

/// Where the pointer is in the window, in units.
fn point(mut ev: Event) -> Event {
    let at = |x: &mut i16, y: &mut i16| (*x, *y) = (units(*x as i32).floor() as i16, units(*y as i32).floor() as i16);
    match &mut ev {
        Event::MotionNotify(e) => at(&mut e.event_x, &mut e.event_y),
        Event::ButtonPress(e) | Event::ButtonRelease(e) => at(&mut e.event_x, &mut e.event_y),
        _ => {}
    }
    ev
}

/// Is screen row `y` on the bar of monitor `m`? `bar` as in KEEP.
fn on_bar(bar: i32, m: Rect, y: i32) -> bool {
    let y = y - m.y as i32;
    if bar > 0 { y < bar } else { y >= m.h as i32 + bar }
}

thread_local! {
    /// The popup another one takes the place of: it stays, with the keyboard, until that's drawn.
    static BEFORE: RefCell<Option<(Arc<RustConnection>, Window)>> = const { RefCell::new(None) };
}

pub struct Xc {
    pub conn: Arc<RustConnection>,
    pub root: Window,
    pub depth: u8,
    pub visual: Visualid,
    pub atoms: Atoms,
    pub screen_w: u16,
    pub screen_h: u16,
    /// The popup window that holds the keyboard (NONE before one opens), to take it back.
    pub grabbed: std::sync::atomic::AtomicU32,
}

impl Xc {
    pub fn connect() -> Res<Xc> {
        // the fonts load on their own from here on, while the rest gets ready
        pangocairo::FontMap::default();
        let (conn, n) = x11rb::connect(None)?;
        let s = &conn.setup().roots[n];
        let (root, depth, visual, sw, sh) =
            (s.root, s.root_depth, s.root_visual, s.width_in_pixels, s.height_in_pixels);
        let atoms = Atoms::new(&conn)?.reply()?;
        Ok(Xc { conn: Arc::new(conn), root, depth, visual, atoms, screen_w: sw, screen_h: sh, grabbed: std::sync::atomic::AtomicU32::new(x11rb::NONE) })
    }

    /// A 32-bit TrueColor visual (RGB + alpha), for windows that can be see-through when a
    /// compositor runs. None on servers without one.
    pub fn argb_visual(&self) -> Option<Visualid> {
        let screen = self.conn.setup().roots.iter().find(|s| s.root == self.root)?;
        let d = screen.allowed_depths.iter().find(|d| d.depth == 32)?;
        d.visuals.iter().find(|v| v.class == VisualClass::TRUE_COLOR).map(|v| v.visual_id)
    }

    /// Is a compositing manager (picom) running? Without one, alpha is ignored.
    pub fn compositor_running(&self) -> bool {
        self.conn
            .get_selection_owner(self.atoms._NET_WM_CM_S0)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.owner != x11rb::NONE)
            .unwrap_or(false)
    }

    /// Geometry of the primary monitor (or the first one / whole screen), in units.
    pub fn primary_monitor(&self) -> Rect {
        in_units(self.primary_px())
    }

    /// The primary monitor, with the size brought down so that a w×h popup fits on it.
    pub fn room(&self, w: f64, h: f64) -> Rect {
        fit(self.primary_monitor(), w + 12.0, h + 12.0);
        self.primary_monitor()
    }

    fn primary_px(&self) -> Rect {
        let full = Rect { x: 0, y: 0, w: self.screen_w, h: self.screen_h };
        let Ok(c) = self.conn.randr_get_monitors(self.root, true) else { return full };
        let Ok(r) = c.reply() else { return full };
        let m = r.monitors.iter().find(|m| m.primary).or_else(|| r.monitors.first());
        m.map(|m| Rect { x: m.x, y: m.y, w: m.width, h: m.height }).unwrap_or(full)
    }

    /// Monitors with their RandR names (as i3 calls the outputs) and which one is primary, in pixels.
    pub fn monitors_named(&self) -> Vec<(String, Rect, bool)> {
        let full = vec![(String::new(), Rect { x: 0, y: 0, w: self.screen_w, h: self.screen_h }, true)];
        let Ok(c) = self.conn.randr_get_monitors(self.root, true) else { return full };
        let Ok(r) = c.reply() else { return full };
        if r.monitors.is_empty() {
            return full;
        }
        r.monitors
            .iter()
            .map(|m| {
                let name = self.conn.get_atom_name(m.name).ok().and_then(|c| c.reply().ok()).map(|n| String::from_utf8_lossy(&n.name).to_string()).unwrap_or_default();
                (name, Rect { x: m.x, y: m.y, w: m.width, h: m.height }, m.primary)
            })
            .collect()
    }

    /// All monitors (falls back to the whole screen), in pixels.
    pub fn monitors(&self) -> Vec<Rect> {
        let full = vec![Rect { x: 0, y: 0, w: self.screen_w, h: self.screen_h }];
        let Ok(c) = self.conn.randr_get_monitors(self.root, true) else { return full };
        let Ok(r) = c.reply() else { return full };
        if r.monitors.is_empty() {
            return full;
        }
        r.monitors.iter().map(|m| Rect { x: m.x, y: m.y, w: m.width, h: m.height }).collect()
    }

    /// The monitor the pointer is on, in units.
    pub fn pointer_monitor(&self) -> Rect {
        let at = self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok());
        in_units(at.map_or_else(|| self.primary_px(), |q| self.monitor_at(q.root_x as i32, q.root_y as i32)))
    }

    fn monitor_at(&self, px: i32, py: i32) -> Rect {
        let on = |m: &Rect| px >= m.x as i32 && py >= m.y as i32 && px < m.x as i32 + m.w as i32 && py < m.y as i32 + m.h as i32;
        self.monitors().into_iter().find(on).unwrap_or_else(|| self.primary_px())
    }

    /// The next event. A window that has to be drawn again says so once: X does for every piece of it,
    /// and the round corners make twenty of them.
    pub fn wait(&self) -> Result<Event, x11rb::errors::ConnectionError> {
        loop {
            match self.conn.wait_for_event()? {
                Event::Expose(e) if e.count > 0 => {}
                e => return Ok(e),
            }
        }
    }

    /// An event of a popup, the pointer in units. None: a click outside it that's to leave it open
    /// (Settings › Comfort). One on the bar closes it all the same, so the mouse alone can.
    pub fn mine(&self, ev: Event) -> Option<Event> {
        let bar = KEEP.load(Relaxed);
        if let (true, Event::ButtonPress(b)) = (bar != 0, &ev) {
            let size = self.conn.get_geometry(b.event).ok().and_then(|c| c.reply().ok()).map_or((0, 0), |g| (g.width as i32, g.height as i32));
            let inside = (0..size.0).contains(&(b.event_x as i32)) && (0..size.1).contains(&(b.event_y as i32));
            let (x, y) = (b.root_x as i32, b.root_y as i32);
            if !inside && !on_bar(bar, self.monitor_at(x, y), y) {
                return None;
            }
        }
        Some(point(ev))
    }

    /// Where the bar has each group (`groups::GROUPS`): the middle of its pill, on the screen, in units.
    pub fn bar_groups(&self) -> [Option<i32>; 5] {
        let r = self.conn.get_property(false, self.root, self.atoms._DUSK_BAR, AtomEnum::CARDINAL, 0, 5).ok().and_then(|c| c.reply().ok());
        let mut v = r.iter().flat_map(|r| r.value32()).flatten();
        // (one more than it is, so 0 is "not on the bar")
        std::array::from_fn(|_| v.next().filter(|x| *x > 0).map(|x| units(x as i32 - 1) as i32))
    }

    /// The group whose popup is open, from the window that holds `_DUSK_POPUP`.
    pub fn popup_group(&self, owner: Window) -> Option<usize> {
        self.conn.get_property(false, owner, self.atoms._DUSK_GROUP, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?.value32()?.next().map(|g| g as usize)
    }

    pub fn set_title(&self, win: Window, title: &str, class: &str) -> Res<()> {
        self.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes())?;
        self.conn.change_property8(PropMode::REPLACE, win, self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING, title.as_bytes())?;
        let wm_class = format!("{class}\0{class}\0");
        self.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, wm_class.as_bytes())?;
        self.conn.change_property32(PropMode::REPLACE, win, self.atoms._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
        Ok(())
    }

    /// The process a window says it belongs to.
    pub fn window_pid(&self, win: Window) -> Option<u32> {
        self.conn.get_property(false, win, self.atoms._NET_WM_PID, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?.value32()?.next()
    }

    /// Upload a cairo RGB24 image into a drawable, split into chunks that fit the request size.
    /// `dx`, `dy` in units; in a popup, 0, 0 is where its own picture starts (under its line).
    pub fn put_surface(&self, dst: Drawable, gc: Gcontext, surf: &ImageSurface, dx: i16, dy: i16) -> Res<()> {
        self.put_surface_depth(dst, gc, surf, px(dx as f64) as i16, (px(dy as f64) + px(self.line(dst) as f64)) as i16, self.depth)
    }

    /// `put_surface` for a drawable of another depth (32 for an ARGB32 surface on an ARGB window), at
    /// a pixel.
    pub fn put_surface_depth(&self, dst: Drawable, gc: Gcontext, surf: &ImageSurface, dx: i16, dy: i16, depth: u8) -> Res<()> {
        let w = surf.width() as usize;
        let h = surf.height() as usize;
        let stride = surf.stride() as usize;
        let max = self.conn.maximum_request_bytes().saturating_sub(64).max(stride);
        let rows_per = (max / stride).max(1);
        surf.flush();
        let mut err = None;
        surf.with_data(|data| {
            let mut y = 0;
            while y < h {
                let n = rows_per.min(h - y);
                let chunk = &data[y * stride..(y + n) * stride];
                if let Err(e) = self.conn.put_image(
                    ImageFormat::Z_PIXMAP,
                    dst,
                    gc,
                    w as u16,
                    n as u16,
                    dx,
                    dy + y as i16,
                    0,
                    depth,
                    chunk,
                ) {
                    err = Some(e);
                    break;
                }
                y += n;
            }
        })?;
        if let Some(e) = err {
            return Err(e.into());
        }
        Ok(())
    }

    /// Cut the window to a rounded rectangle with the X SHAPE extension. Works without a
    /// compositor (edges are hard, not anti-aliased); with picom running it rounds them too. In pixels.
    pub fn round_corners(&self, win: Window, w: u16, h: u16, r: u16) -> Res<()> {
        if r == 0 {
            return Ok(());
        }
        let r = r.min(w / 2).min(h / 2) as i32;
        let mut rects = Vec::with_capacity(r as usize * 2 + 1);
        for i in 0..r {
            // horizontal inset for this scanline of the corner circle
            let dy = r as f64 - i as f64 - 0.5;
            let inset = (r as f64 - (r as f64 * r as f64 - dy * dy).max(0.0).sqrt()).round() as i32;
            let width = (w as i32 - 2 * inset).max(0) as u16;
            rects.push(Rectangle { x: inset as i16, y: i as i16, width, height: 1 });
            rects.push(Rectangle { x: inset as i16, y: (h as i32 - 1 - i) as i16, width, height: 1 });
        }
        rects.push(Rectangle { x: 0, y: r as i16, width: w, height: (h as i32 - 2 * r).max(0) as u16 });
        self.conn.shape_rectangles(shape::SO::SET, shape::SK::BOUNDING, ClipOrdering::UNSORTED, win, 0, 0, &rects)?;
        Ok(())
    }

    /// How much of popup `win` is above its own picture: the line that names its group.
    pub fn line(&self, win: Window) -> i16 {
        let group = crate::groups::open().filter(|_| win == self.grabbed.load(Relaxed));
        group.map_or(0, |(g, _)| crate::groups::line(g) as i16)
    }

    /// Move and size a popup; `r` is for its own picture, as `popup` took it.
    pub fn resize(&self, win: Window, r: Rect) -> Res<()> {
        let r = with_line(r, self.line(win));
        self.conn.configure_window(win, &ConfigureWindowAux::new().x(r.x as i32).y(r.y as i32).width(r.w as u32).height(r.h as u32))?;
        // the rounded-corner mask was made for the old size
        self.round_corners(win, r.w, r.h, px(12.0) as u16)
    }

    /// Override-redirect popup at a fixed position; grabs keyboard + pointer like dmenu. A grouped
    /// one (`groups::open`) gets room for its line above `r`.
    pub fn popup(&self, r: Rect, title: &str) -> Res<(Window, Gcontext)> {
        let first = self.grabbed.load(Relaxed) == x11rb::NONE;
        let group = crate::groups::open().filter(|_| first);
        let line = group.map_or(0, |(g, _)| crate::groups::line(g) as i16);
        let r = with_line(r, line);
        // over the popup it was opened from: no black while it's drawn
        let look = CreateWindowAux::new();
        let stepping = BEFORE.with_borrow(|b| b.is_some());
        let look = if stepping { look.background_pixmap(x11rb::NONE) } else { look.background_pixel(FILL.load(Relaxed)) };
        let win = self.conn.generate_id()?;
        self.conn.create_window(
            self.depth,
            win,
            self.root,
            r.x,
            r.y,
            r.w,
            r.h,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual,
            &look
                .override_redirect(1)
                .bit_gravity(Gravity::NORTH_WEST)
                .event_mask(
                    EventMask::EXPOSURE
                        | EventMask::KEY_PRESS
                        | EventMask::BUTTON_PRESS
                        | EventMask::POINTER_MOTION
                        | EventMask::STRUCTURE_NOTIFY,
                ),
        )?;
        self.set_title(win, title, "dusk-pick")?;
        let _ = self.round_corners(win, r.w, r.h, px(12.0) as u16);
        let gc = self.conn.generate_id()?;
        self.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
        // the first one: a `?` popup over it closes again
        if first {
            self.grabbed.store(win, Relaxed);
            // the bar keeps the pill lit that it belongs to, for as long as this window lives
            if let Some((g, _)) = group {
                self.conn.change_property32(PropMode::REPLACE, win, self.atoms._DUSK_GROUP, AtomEnum::CARDINAL, &[g as u32])?;
                self.conn.set_selection_owner(win, self.atoms._DUSK_POPUP, x11rb::CURRENT_TIME)?;
            }
        }
        self.conn.map_window(win)?;
        self.conn.flush()?;
        // opened from another popup: that one keeps the keyboard until this one is drawn
        if !stepping {
            self.grab(win)?;
        }
        Ok((win, gc))
    }

    /// Close a popup. When another comes in its place (`groups::go`) it stays until that one has
    /// drawn itself (`arrived`).
    pub fn close(&self, win: Window) {
        if crate::groups::leaving() {
            BEFORE.set(Some((self.conn.clone(), win)));
        } else {
            let _ = self.conn.destroy_window(win);
            let _ = self.conn.flush();
        }
    }

    /// This popup is drawn (or needs the screen before it is): the one it was opened from goes, and
    /// the keyboard and pointer are this one's.
    pub fn arrived(&self) {
        let Some((conn, before)) = BEFORE.take() else { return };
        let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
        let _ = conn.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = conn.destroy_window(before);
        // the answer comes after all that is done, so the grab below doesn't have to wait
        let _ = conn.get_input_focus().map(|c| c.reply());
        let win = self.grabbed.load(Relaxed);
        if win != x11rb::NONE {
            let _ = self.grab(win);
        }
        // SAFETY: gives the last popup's freed memory back to the system; no arguments that matter.
        unsafe { libc::malloc_trim(0) };
    }

    /// Take the keyboard and pointer for a popup.
    pub fn grab(&self, win: Window) -> Res<()> {
        // Keyboard may be held by i3 for a moment after a keybinding fired — retry.
        for _ in 0..100 {
            let k = self
                .conn
                .grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?
                .reply()?;
            if k.status == GrabStatus::SUCCESS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // The pointer grab is what lets a click outside close the popup. When we're launched
        // from a bar click, the bar still holds the implicit grab until the button is released,
        // so the first attempts fail with AlreadyGrabbed — keep retrying (up to ~2 s).
        for _ in 0..200 {
            let p = self
                .conn
                .grab_pointer(
                    true,
                    win,
                    EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    x11rb::NONE,
                    x11rb::NONE,
                    x11rb::CURRENT_TIME,
                )?
                .reply();
            if matches!(p, Ok(ref r) if r.status == GrabStatus::SUCCESS) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(())
    }

    /// One try at taking the keyboard and pointer for a popup (true: it has both).
    pub fn try_grab(&self, win: Window) -> Res<bool> {
        let k = self.conn.grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
        let p = self
            .conn
            .grab_pointer(true, win, EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?
            .reply()?;
        Ok(k.status == GrabStatus::SUCCESS && p.status == GrabStatus::SUCCESS)
    }

    /// Is Caps Lock on right now? Asked of the server, because a key event only carries the
    /// state from before that key: pressing Caps Lock itself would read the wrong way round.
    pub fn caps_lock(&self) -> bool {
        let Ok(c) = self.conn.query_pointer(self.root) else { return false };
        c.reply().is_ok_and(|r| r.mask.contains(KeyButMask::LOCK))
    }

    /// Any other shortcut of the i3 config pressed in a dusk-pick popup: i3 runs it and this popup
    /// goes. A new picker closes this one itself (the same key: closes it and opens nothing).
    fn run_binding(&self, sym: u32, state: KeyButMask) -> bool {
        let mods = u16::from(state) & u16::from(KeyButMask::SHIFT | KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::MOD4);
        // only pickers: the lock screen, login and password prompts must never run commands
        let pick = std::env::current_exe().ok().is_some_and(|p| p.file_name().is_some_and(|n| n == "dusk-pick"));
        if !pick || mods & u16::from(KeyButMask::MOD1 | KeyButMask::MOD4) == 0 {
            return false;
        }
        let Ok(mut i3) = crate::i3::I3::connect() else { return false };
        let Some(cmd) = i3.config().ok().and_then(|c| crate::i3::exec_bound(&c, sym, mods)) else { return false };
        let _ = self.ungrab();
        let _ = i3.command(&cmd);
        if cmd.contains("dusk-pick") {
            // it kills this one as it starts; go anyway if it doesn't
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        std::process::exit(0);
    }

    /// Super+G and Print are i3's, but a popup holding the keyboard swallows them: do what
    /// templates/i3.conf does with them, then take the keyboard back. True: it was one of them.
    // shortcut: $mod is taken as Super (Mod4); with modkey = "alt" Super+G still does it here.
    pub fn global_key(&self, keymap: &Keymap, code: u8, state: KeyButMask) -> bool {
        let win = self.grabbed.load(Relaxed);
        if win == x11rb::NONE {
            return false;
        }
        // the screenshot's own menu: Print there isn't a second screenshot
        let shooting = std::env::args().nth(1).as_deref() == Some("screenshot");
        let args: &[&str] = match keymap.sym(code) {
            0xff61 if shooting => return false,
            0x67 if state.contains(KeyButMask::MOD4) => &["dusk-notify", "focus"],
            0xff61 if state.contains(KeyButMask::SHIFT) => &["dusk-pick", "screenshot", "--mode", "area"],
            0xff61 if state.contains(KeyButMask::CONTROL) => &["dusk-pick", "screenshot", "--mode", "screen"],
            0xff61 => &["dusk-pick", "screenshot"],
            sym => return self.run_binding(sym, state),
        };
        let _ = self.ungrab();
        // a screenshot is done when it exits; `dusk-notify focus` only asks the notifications to
        // take the keys, so wait for them to take the keyboard (up to 1 s) and let it go again
        let ran = std::process::Command::new(args[0]).args(&args[1..]).status().is_ok_and(|s| s.success());
        let grab = || self.try_grab(win).unwrap_or(false);
        if ran && args[0] == "dusk-notify" {
            for _ in 0..40 {
                let k = self.conn.grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC).ok().and_then(|c| c.reply().ok());
                if !k.is_some_and(|k| k.status == GrabStatus::SUCCESS) {
                    break;
                }
                let _ = self.conn.ungrab_keyboard(x11rb::CURRENT_TIME);
                let _ = self.conn.flush();
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        // shortcut: the popup stands still while the other has the keys (5 min at most)
        for _ in 0..12_000 {
            if grab() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        true
    }

    /// Let go of the keyboard and pointer (another popup needs them for a while).
    pub fn ungrab(&self) -> Res<()> {
        self.conn.ungrab_keyboard(x11rb::CURRENT_TIME)?;
        self.conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
        self.conn.flush()?;
        Ok(())
    }
}

// ---------------------------------------------------------------- drawing

/// A popup of `r` units with `line` units more on top, in pixels: the picture of each part has a
/// whole number of them.
fn with_line(r: Rect, line: i16) -> Rect {
    let p = |v: i16| px(v as f64);
    Rect { x: p(r.x) as i16, y: (p(r.y) - p(line)) as i16, w: px(r.w as f64).max(1) as u16, h: (px(r.h as f64) + p(line)).max(1) as u16 }
}

/// A picture to draw a w×h popup on, in units.
pub fn new_surface(w: u16, h: u16) -> ImageSurface {
    surface(Format::Rgb24, px(w as f64), px(h as f64))
}

/// A picture of w×h pixels, drawn on in units.
pub fn surface(f: Format, w: i32, h: i32) -> ImageSurface {
    let s = ImageSurface::create(f, w.max(1), h.max(1)).expect("cairo surface");
    s.set_device_scale(scale(), scale());
    s
}

pub fn set(cr: &Context, c: Rgb) {
    let (r, g, b) = c.f();
    cr.set_source_rgb(r, g, b);
}

pub fn rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(h / 2.0).min(w / 2.0);
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

pub fn fill_rounded(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, c: Rgb) {
    set(cr, c);
    rounded(cr, x, y, w, h, r);
    let _ = cr.fill();
}

/// Popup background: fill + 1px rounded border matching `round_corners(…, 12)`.
pub fn panel_bg(cr: &Context, w: f64, h: f64, bg: Rgb, border: Rgb) {
    set(cr, bg);
    let _ = cr.paint();
    set(cr, border);
    cr.set_line_width(1.0);
    rounded(cr, 0.5, 0.5, w - 1.0, h - 1.0, 12.0);
    let _ = cr.stroke();
}

/// Text rendering through Pango (system fonts, Nerd Font glyph fallback).
/// How many texts are kept, at most.
const TEXTS: usize = 400;

thread_local! {
    /// Texts set out before, by what they say, their font and their room (a hash): most of a popup
    /// reads the same the next time it's drawn, and setting a text out takes longer than drawing it.
    static SET: RefCell<Option<Set>> = const { RefCell::new(None) };
}

struct Set {
    ctx: pango::Context,
    /// What it's drawn on: a text is set out for that.
    on: ([f64; 4], cairo::SurfaceType),
    kept: HashMap<u64, pango::Layout>,
}

pub struct Font {
    pub desc: pango::FontDescription,
    /// The same for the same font, whoever made it.
    id: u64,
}

impl Font {
    pub fn new(spec: &str) -> Font {
        Font::of(pango::FontDescription::from_string(spec))
    }
    fn of(desc: pango::FontDescription) -> Font {
        let mut id = DefaultHasher::new();
        desc.to_str().hash(&mut id);
        Font { id: id.finish(), desc }
    }
    pub fn sized(&self, scale: f64) -> Font {
        let mut d = self.desc.clone();
        d.set_size(((d.size() as f64) * scale) as i32);
        Font::of(d)
    }
    pub fn bold(&self) -> Font {
        let mut d = self.desc.clone();
        d.set_weight(pango::Weight::Bold);
        Font::of(d)
    }
    fn layout(&self, cr: &Context, text: &str) -> pango::Layout {
        self.set_out(cr, text, None, None)
    }
    /// `text` in one line, or with an ellipsis after `w` units, or in lines of that up to `h`.
    fn set_out(&self, cr: &Context, text: &str, w: Option<f64>, h: Option<f64>) -> pango::Layout {
        let [w, h] = [w, h].map(|v| v.map(|v| (v * pango::SCALE as f64) as i32));
        let mut key = DefaultHasher::new();
        (self.id, w, h, text).hash(&mut key);
        let m = cr.matrix();
        let on = ([m.xx(), m.xy(), m.yx(), m.yy()], cr.target().type_());
        SET.with_borrow_mut(|set| {
            let set = set.get_or_insert_with(|| Set { ctx: pangocairo::functions::create_context(cr), on, kept: HashMap::new() });
            // (only then: it makes every kept one set itself out again)
            if set.on != on {
                pangocairo::functions::update_context(cr, &set.ctx);
                set.on = on;
            }
            if set.kept.len() >= TEXTS {
                set.kept.clear();
            }
            let new = || {
                let l = pango::Layout::new(&set.ctx);
                l.set_font_description(Some(&self.desc));
                l.set_text(text);
                if let Some(w) = w {
                    l.set_width(w);
                    l.set_ellipsize(pango::EllipsizeMode::End);
                }
                if let Some(h) = h {
                    l.set_wrap(pango::WrapMode::WordChar);
                    l.set_height(h);
                }
                l
            };
            set.kept.entry(key.finish()).or_insert_with(new).clone()
        })
    }
    /// Pixel size of `text`.
    pub fn measure(&self, cr: &Context, text: &str) -> (f64, f64) {
        let (w, h) = self.layout(cr, text).pixel_size();
        (w as f64, h as f64)
    }
    /// Draw `text` with its left edge at `x`, vertically centred on `cy`. Returns width.
    pub fn draw(&self, cr: &Context, text: &str, x: f64, cy: f64, c: Rgb) -> f64 {
        let l = self.layout(cr, text);
        let (w, h) = l.pixel_size();
        set(cr, c);
        cr.move_to(x.round(), (cy - h as f64 / 2.0).round());
        pangocairo::functions::show_layout(cr, &l);
        w as f64
    }
    /// Draw a glyph centred on (cx, cy) by its *ink* box, not the font's advance/line box.
    /// Nerd Font icons have uneven side bearings, so this is what looks centred.
    pub fn draw_centered(&self, cr: &Context, text: &str, cx: f64, cy: f64, c: Rgb) {
        let l = self.layout(cr, text);
        let (ink, _) = l.pixel_extents();
        set(cr, c);
        let x = cx - ink.x() as f64 - ink.width() as f64 / 2.0;
        let y = cy - ink.y() as f64 - ink.height() as f64 / 2.0;
        cr.move_to(x.round(), y.round());
        pangocairo::functions::show_layout(cr, &l);
    }
    /// Draw text wrapped to `max_w` from the top-left corner (x, y), cut off with an ellipsis
    /// once it would pass `max_h`. Returns the height used.
    pub fn draw_wrapped(&self, cr: &Context, text: &str, (x, y): (f64, f64), (max_w, max_h): (f64, f64), c: Rgb) -> f64 {
        let l = self.set_out(cr, text, Some(max_w), Some(max_h));
        let (_, h) = l.pixel_size();
        set(cr, c);
        cr.move_to(x.round(), y.round());
        pangocairo::functions::show_layout(cr, &l);
        h as f64
    }
    /// Draw text truncated with an ellipsis to `max_w`.
    pub fn draw_clipped(&self, cr: &Context, text: &str, x: f64, cy: f64, max_w: f64, c: Rgb) -> f64 {
        let l = self.set_out(cr, text, Some(max_w), None);
        let (w, h) = l.pixel_size();
        set(cr, c);
        cr.move_to(x.round(), (cy - h as f64 / 2.0).round());
        pangocairo::functions::show_layout(cr, &l);
        w as f64
    }
}

// ---------------------------------------------------------------- keyboard

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    /// F1 … F12
    F(u8),
    /// A volume or brightness key, as `dusk-osd` takes it: ("volume", "up").
    Media(&'static str, &'static str),
    Other,
}

/// A keypad keysym (KP_Space ..= KP_Equal).
fn is_keypad(sym: u32) -> bool {
    (0xff80..=0xffbd).contains(&sym)
}

pub struct Keymap {
    min: u8,
    per: u8,
    syms: Vec<u32>,
}

impl Keymap {
    pub fn load(xc: &Xc) -> Res<Keymap> {
        let setup = xc.conn.setup();
        let min = setup.min_keycode;
        let count = setup.max_keycode - min + 1;
        let r = xc.conn.get_keyboard_mapping(min, count)?.reply()?;
        Ok(Keymap { min, per: r.keysyms_per_keycode, syms: r.keysyms })
    }

    /// The key code and modifiers that type what a key chip says ("⏎", "x", "?", "Ctrl+D").
    pub fn code_of(&self, name: &str) -> Option<(u8, KeyButMask)> {
        let (name, mut state) = match name.strip_prefix("Ctrl+") {
            Some(n) => (n.to_lowercase(), KeyButMask::CONTROL),
            None => (name.to_string(), KeyButMask::default()),
        };
        let sym = match name.as_str() {
            "⏎" => 0xff0d,
            "Esc" => 0xff1b,
            "Tab" => 0xff09,
            "Space" => 0x20,
            n if n.chars().count() == 1 => n.chars().next()? as u32,
            _ => return None,
        };
        let i = self.syms.chunks(self.per as usize).enumerate().find_map(|(i, c)| c.iter().take(2).position(|s| *s == sym).map(|level| (i, level)))?;
        if i.1 == 1 {
            state |= KeyButMask::SHIFT;
        }
        Some((self.min + i.0 as u8, state))
    }

    /// The key's plain keysym (no Shift).
    pub fn sym(&self, code: u8) -> u32 {
        self.syms.get(code.saturating_sub(self.min) as usize * self.per as usize).copied().unwrap_or(0)
    }

    /// Returns (key, ctrl held).
    pub fn lookup(&self, code: u8, state: KeyButMask) -> (Key, bool) {
        let shift = state.contains(KeyButMask::SHIFT);
        let ctrl = state.contains(KeyButMask::CONTROL);
        let base = (code.saturating_sub(self.min)) as usize * self.per as usize;
        let get = |i: usize| self.syms.get(base + i).copied().unwrap_or(0);
        // Num Lock (Mod2) flips Shift on keypad keys, so the keypad types digits.
        let numlock = state.contains(KeyButMask::MOD2);
        let level1 = if numlock && is_keypad(get(1)) { !shift } else { shift };
        let mut sym = if level1 { get(1) } else { get(0) };
        if sym == 0 {
            sym = get(0);
        }
        // Caps lock: upper-case plain letters.
        let caps = state.contains(KeyButMask::LOCK);
        let key = match sym {
            0xff0d | 0xff8d => Key::Enter,
            0xff1b => Key::Escape,
            0xffbe..=0xffc9 => Key::F((sym - 0xffbe + 1) as u8),
            0x1008ff13 => Key::Media("volume", "up"),
            0x1008ff11 => Key::Media("volume", "down"),
            0x1008ff12 => Key::Media("volume", "mute"),
            0x1008ff02 => Key::Media("brightness", "up"),
            0x1008ff03 => Key::Media("brightness", "down"),
            0xff08 => Key::Backspace,
            0xffff => Key::Delete,
            0xff09 | 0xfe20 => Key::Tab,
            0xff52 => Key::Up,
            0xff54 => Key::Down,
            0xff51 => Key::Left,
            0xff53 => Key::Right,
            0xff55 => Key::PageUp,
            0xff56 => Key::PageDown,
            0xff50 => Key::Home,
            0xff57 => Key::End,
            // keypad: KP_Space, KP_Equal and KP_Multiply..KP_9 are ASCII + 0xff80
            0xff80 | 0xffbd | 0xffaa..=0xffb9 => Key::Char((sym - 0xff80) as u8 as char),
            0xff95 => Key::Home,
            0xff96 => Key::Left,
            0xff97 => Key::Up,
            0xff98 => Key::Right,
            0xff99 => Key::Down,
            0xff9a => Key::PageUp,
            0xff9b => Key::PageDown,
            0xff9c => Key::End,
            0xff9f => Key::Delete,
            0x20..=0x7e | 0xa0..=0xff => {
                let mut c = char::from_u32(sym).unwrap_or('?');
                if caps && !shift {
                    c = c.to_ascii_uppercase();
                }
                Key::Char(c)
            }
            s if s & 0xff00_0000 == 0x0100_0000 => {
                char::from_u32(s & 0x00ff_ffff).map(Key::Char).unwrap_or(Key::Other)
            }
            _ => Key::Other,
        };
        (key, ctrl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a process of its own: the size is for the whole program.
    #[test]
    fn units_and_pixels() {
        if std::env::var_os("DUSK_LARGER").is_none() {
            let me = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "x::tests::units_and_pixels"]).env("DUSK_LARGER", "1").output().unwrap();
            assert!(me.status.success(), "{}", String::from_utf8_lossy(&me.stdout));
            return;
        }
        let screen = |w, h| in_units(Rect { x: 1920, y: 0, w, h });
        for size in [100, 115, 130, 150] {
            set_scale(size as f64 / 100.0);
            // a popup's window is as high as the pictures of its line and of itself
            for h in [264, 400, 621, 879] {
                let r = with_line(Rect { x: 700, y: 252, w: 521, h }, 36);
                let (line, own) = (new_surface(521, 36), new_surface(521, h));
                assert_eq!((r.w as i32, r.h as i32), (own.width(), own.height() + line.height()));
                assert_eq!(r.y as i32, px(252.0) - line.height());
            }
            // the second monitor starts where the first ends
            assert_eq!(px(screen(1920, 1080).x as f64), 1920);
            // what fits keeps its size, what doesn't gets what there is
            fit(screen(1920, 1080), 520.0, 440.0);
            assert_eq!(scale(), size as f64 / 100.0);
            fit(screen(1920, 1080), 384.0, 930.0);
            assert!(scale() >= 1.0 && px(930.0) <= 1080, "{}", scale());
            // (a small screen: never smaller than it is today)
            fit(screen(1366, 768), 384.0, 930.0);
            assert_eq!(scale(), 1.0);
        }
        set_scale(1.3);
        {
            let _exact = exact();
            assert_eq!(px(100.0), 100);
        }
        assert_eq!(px(100.0), 130);
    }

    #[test]
    fn a_click_on_the_bar() {
        let second = Rect { x: 1920, y: 100, w: 1920, h: 1080 };
        assert!(on_bar(46, second, 100) && on_bar(46, second, 145) && !on_bar(46, second, 146));
        assert!(on_bar(-46, second, 1179) && on_bar(-46, second, 1134) && !on_bar(-46, second, 1133));
    }
}
