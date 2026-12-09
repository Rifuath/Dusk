//! `zenity`, the Dusk way: apps that ask zenity for a file or folder picker or a message box
//! (Rust and Tauri apps fall back to it when there's no portal) get Dusk's own.
//!
//!   dusk-pick zenity --file-selection [--directory] [--multiple] [--save] [--confirm-overwrite]
//!                    [--filename PATH] [--file-filter "Name | *.a *.b"]… [--separator S] [--title T]
//!   dusk-pick zenity --question|--info|--warning|--error --text T [--title T]
//!                    [--ok-label L] [--cancel-label L] [--extra-button L]
//!
//! Like zenity: what was chosen goes to stdout, exit 0 for OK, 1 for cancel (an extra button
//! prints its label and exits 1), 5 is never used (no timeouts), 255 for an error.
//! The installer puts a tiny `zenity` in /usr/local/bin that runs this when the real one
//! isn't installed.

use crate::files::{self, Filter, Mode, Opts};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::Config;
use std::path::PathBuf;

#[derive(Default, Debug, PartialEq)]
struct Zargs {
    kind: String,
    directory: bool,
    multiple: bool,
    save: bool,
    confirm: bool,
    filename: Option<String>,
    filters: Vec<String>,
    separator: Option<String>,
    title: Option<String>,
    text: Option<String>,
    ok: Option<String>,
    cancel: Option<String>,
    extra: Vec<String>,
}

/// `--opt value` and `--opt=value` both; unknown options are skipped (with their value when
/// they take one: `--width 400`).
fn parse(args: &[String]) -> Zargs {
    let mut z = Zargs::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let (key, inline) = match a.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let mut value = || -> Option<String> {
            if inline.is_some() {
                return inline.clone();
            }
            i += 1;
            args.get(i).cloned()
        };
        match key.as_str() {
            "--file-selection" | "--question" | "--info" | "--warning" | "--error" => z.kind = key[2..].to_string(),
            "--directory" => z.directory = true,
            "--multiple" => z.multiple = true,
            "--save" => z.save = true,
            "--confirm-overwrite" => z.confirm = true,
            "--filename" => z.filename = value(),
            "--file-filter" => z.filters.extend(value()),
            "--separator" => z.separator = value(),
            "--title" => z.title = value(),
            "--text" => z.text = value(),
            "--ok-label" => z.ok = value(),
            "--cancel-label" => z.cancel = value(),
            "--extra-button" => z.extra.extend(value()),
            // options with a value we don't use
            "--width" | "--height" | "--timeout" | "--icon-name" | "--icon" | "--window-icon" | "--attach" | "--display" | "--class" | "--name" => {
                let _ = value();
            }
            _ => {}
        }
        i += 1;
    }
    z
}

/// Run as zenity; the exit code.
pub fn run(args: &[String]) -> i32 {
    let z = parse(args);
    let cfg = Config::load();
    let xc = match Xc::connect() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("zenity (dusk): {e}");
            return 255;
        }
    };
    match z.kind.as_str() {
        "file-selection" => {
            let mode = if z.save {
                Mode::Save
            } else if z.directory {
                Mode::Folder
            } else {
                Mode::Open
            };
            let opts = Opts {
                mode,
                multiple: z.multiple && mode != Mode::Save,
                // zenity 4 always asks before replacing; so do we when saving
                confirm_overwrite: true,
                title: z.title.clone(),
                start: z.filename.as_ref().filter(|f| !f.is_empty()).map(PathBuf::from),
                filters: z.filters.iter().map(|f| Filter::parse(f)).collect(),
            };
            match files::pick(xc, &cfg, opts) {
                Ok(Some(paths)) => {
                    let sep = z.separator.clone().unwrap_or_else(|| "|".into());
                    println!("{}", paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(&sep));
                    0
                }
                Ok(None) => 1,
                Err(e) => {
                    eprintln!("zenity (dusk): {e}");
                    255
                }
            }
        }
        "question" | "info" | "warning" | "error" => match message(xc, &cfg, &z) {
            Ok(Answer::Ok) => 0,
            Ok(Answer::Cancel) => 1,
            Ok(Answer::Extra(l)) => {
                println!("{l}");
                1
            }
            Err(e) => {
                eprintln!("zenity (dusk): {e}");
                255
            }
        },
        "" => {
            eprintln!("zenity (dusk): only --file-selection, --question, --info, --warning and --error are here");
            255
        }
        k => {
            eprintln!("zenity (dusk): --{k} isn't here, only file pickers and message boxes");
            255
        }
    }
}

enum Answer {
    Ok,
    Cancel,
    Extra(String),
}

const W: f64 = 420.0;
const PAD: f64 = 20.0;
const BTN_H: f64 = 32.0;

/// A message box: an icon in a soft circle of what it is (info sky, warning peach, error
/// red, question accent), the title, the text, and the buttons (Cancel … Extra … OK).
fn message(xc: Xc, cfg: &Config, z: &Zargs) -> Res<Answer> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.88);
    let icon_f = font.sized(1.6);
    let (glyph, colour, title) = match z.kind.as_str() {
        "question" => ("\u{f02d7}", p.accent, "A question"),
        "warning" => ("\u{f0026}", p.peach, "Warning"),
        "error" => ("\u{f0159}", p.red, "Something went wrong"),
        _ => ("\u{f02fc}", p.sky, "Information"),
    };
    let title = z.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| title.into());
    let text = z.text.clone().unwrap_or_default().replace("\\n", "\n");
    // buttons, left to right: Cancel, the extra ones, OK
    let question = z.kind == "question";
    let mut buttons: Vec<(String, Answer)> = vec![];
    if question {
        buttons.push((z.cancel.clone().unwrap_or_else(|| "No".into()), Answer::Cancel));
    }
    for e in &z.extra {
        buttons.push((e.clone(), Answer::Extra(e.clone())));
    }
    buttons.push((z.ok.clone().unwrap_or_else(|| if question { "Yes".into() } else { "OK".into() }), Answer::Ok));

    // size to the text
    let probe = x::new_surface(10, 10);
    let pcr = cairo::Context::new(&probe)?;
    let text_h = if text.is_empty() { 0.0 } else { font.draw_wrapped(&pcr, &text, (0.0, 0.0), (W - PAD * 2.0, 400.0), p.text) };
    let widths: Vec<f64> = buttons.iter().map(|(l, _)| bold.measure(&pcr, l).0.max(60.0) + 32.0).collect();
    drop(pcr);
    let body_y = PAD + 52.0;
    let h = body_y + text_h + 18.0 + BTN_H + PAD + 20.0;
    let btn = |i: usize| -> (f64, f64, f64, f64) {
        let right: f64 = widths[i + 1..].iter().map(|w| w + 8.0).sum();
        (W - PAD - right - widths[i], h - PAD - 20.0 - BTN_H, widths[i], BTN_H)
    };
    let inside = |r: (f64, f64, f64, f64), x: f64, y: f64| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
    let mon = xc.primary_monitor();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.4) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk message")?;
    let keymap = Keymap::load(&xc)?;
    let n = buttons.len();
    let mut sel = n - 1;
    let mut hover: Option<usize> = None;
    let draw = |sel: usize, hover: Option<usize>| -> Res<()> {
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, h, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
            let (ix, iy) = (PAD + 20.0, PAD + 20.0);
            x::set(&cr, colour.mix(p.base, 0.8));
            cr.arc(ix, iy, 20.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            icon_f.draw_centered(&cr, glyph, ix, iy, colour);
            bold.draw_clipped(&cr, &title, ix + 32.0, iy, W - ix - 32.0 - PAD, p.text);
            if !text.is_empty() {
                font.draw_wrapped(&cr, &text, (PAD, body_y), (W - PAD * 2.0, 400.0), p.subtext1);
            }
            for (i, (label, _)) in buttons.iter().enumerate() {
                let r = btn(i);
                let primary = i == n - 1;
                let lit = i == sel || hover == Some(i);
                let (bg, fg) = match (primary, lit) {
                    (true, true) => (if hover == Some(i) { colour.mix(p.text, 0.15) } else { colour }, p.crust),
                    (true, false) => (p.surface0, p.text),
                    (false, true) => (p.surface1, p.text),
                    (false, false) => (p.surface0, p.subtext1),
                };
                fill_rounded(&cr, r.0, r.1, r.2, r.3, 9.0, bg);
                (if primary || lit { &bold } else { &font }).draw_centered(&cr, label, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, fg);
            }
            let keys = if question { "y yes · n no · h l move · ⏎ choose · Esc no" } else { "⏎ ok · h l move · Esc close" };
            small.draw_centered(&cr, keys, W / 2.0, h - PAD - 4.0, p.overlay0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(sel, hover)?;
    let answer = loop {
        let ev = xc.conn.wait_for_event()?;
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                match k {
                    Key::Escape | Key::Char('q') => break Answer::Cancel,
                    Key::Char('c' | '[') if ctrl => break Answer::Cancel,
                    Key::Char('y') if question => break Answer::Ok,
                    Key::Char('n') if question => break Answer::Cancel,
                    Key::Left | Key::Char('h') => sel = sel.saturating_sub(1),
                    Key::Right | Key::Char('l') | Key::Tab => sel = (sel + 1) % n,
                    Key::Char(d @ '1'..='9') if (d as usize - '1' as usize) < n => sel = d as usize - '1' as usize,
                    Key::Enter | Key::Char(' ') => break std::mem::replace(&mut buttons[sel].1, Answer::Cancel),
                    _ => continue,
                }
            }
            Event::MotionNotify(e) => {
                let h2 = (0..n).find(|&i| inside(btn(i), e.event_x as f64, e.event_y as f64));
                if h2 == hover {
                    continue;
                }
                hover = h2;
            }
            Event::ButtonPress(e) if e.detail == 1 => {
                if let Some(i) = (0..n).find(|&i| inside(btn(i), e.event_x as f64, e.event_y as f64)) {
                    break std::mem::replace(&mut buttons[i].1, Answer::Cancel);
                }
                // a click outside doesn't close it: the app is waiting on an answer
                continue;
            }
            _ => continue,
        }
        draw(sel, hover)?;
    };
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn reads_what_apps_send() {
        // what rfd (Craft Anything) sends for "choose a folder"
        let z = parse(&v(&["--file-selection", "--directory", "--title", "Choose a project", "--filename", "/home/x/"]));
        assert_eq!(z.kind, "file-selection");
        assert!(z.directory && !z.save);
        assert_eq!(z.title.as_deref(), Some("Choose a project"));
        assert_eq!(z.filename.as_deref(), Some("/home/x/"));
        // the = form, filters, unknown options with values
        let z = parse(&v(&["--file-selection", "--save", "--confirm-overwrite", "--width", "600", "--file-filter=Images | *.png *.jpg", "--file-filter", "All | *", "--filename=out.png"]));
        assert!(z.save && z.confirm);
        assert_eq!(z.filters, vec!["Images | *.png *.jpg".to_string(), "All | *".to_string()]);
        assert_eq!(z.filename.as_deref(), Some("out.png"));
        let z = parse(&v(&["--question", "--title", "Quit?", "--text", "Unsaved work", "--ok-label", "Quit", "--cancel-label", "Stay", "--extra-button", "Save first", "--no-markup"]));
        assert_eq!((z.kind.as_str(), z.ok.as_deref(), z.cancel.as_deref()), ("question", Some("Quit"), Some("Stay")));
        assert_eq!(z.extra, vec!["Save first".to_string()]);
    }
}
