//! The OS seams. Each client implements these for its platform; `fakes`
//! implements them for tests on any OS.

use std::sync::mpsc::Receiver;

use crate::plan::PlannedEvent;
use crate::privacy::{AxNode, CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use crate::protocol::{AxElement, DisplayInfo, Mode, Point};

/// One encoded frame.
#[derive(Debug, Clone)]
pub struct Frame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The process the pixels came from: Some(binding) for a Private-mode
    /// frame built only from that process's windows, None for full screen.
    pub owner: Option<TargetBinding>,
}

pub trait Capture {
    /// Re-read the display layout before bounds are used for a frame
    /// (#748). Default: no-op for backends that already read live
    /// coordinates (X11) or cannot change (portal snapshots). The session
    /// calls this at the top of every capture cycle.
    fn refresh(&mut self) {}
    fn displays(&self) -> Vec<DisplayInfo>;
    /// `[x, y, w, h]` of a display in global points.
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]>;
    /// Top-level windows with their owning process (for Private mode).
    fn windows(&self) -> Vec<WindowInfo>;
    /// Capture what `plan` allows: its region, masked to `plan.keep` when set.
    /// Windows: Windows.Graphics.Capture (per window in Private mode).
    /// Linux: X11 per-window capture, or the ScreenCast portal on Wayland.
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum AxAction {
    Press,
    Focus,
    Insert(String),
}

pub trait Accessibility {
    /// The bound target's accessibility tree, rects in pixels of the frame
    /// that shows `region` at `frame` size. Reads only that process.
    /// Windows: UI Automation. Linux: AT-SPI.
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String>;
    /// Act on an element without the pointer (invoke, focus, set value).
    /// Returns the `observed.via` value: ax-press, ax-focus, ax-insert, ax-value.
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String>;
}

/// The role of the focused text field, once read; None: not one.
pub type FocusRead = Receiver<Option<String>>;

pub trait Input {
    /// `input_backend` in session.create.
    fn name(&self) -> &'static str;
    /// Post events. Background mode delivers to `target` only (no pointer
    /// takeover); drive mode posts system input. Returns `observed.via`.
    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String>;
    /// Start reading the role of what has keyboard focus, away from this
    /// thread: a hung app must not delay a stop. The answer is None for
    /// anything but a text field one can write in, and for a password.
    /// None here: this backend cannot tell.
    fn read_focus(&mut self) -> Option<FocusRead> {
        None
    }
    /// Where the pointer is on screen.
    fn pointer(&self) -> Point {
        Point { x: 0.0, y: 0.0 }
    }
    /// Keys and buttons the agent holds down now (`plan::Held::names`). A
    /// backend that posts system input tracks them, leaves them out of its
    /// "user holds a modifier" check, and lets go of them in `release_all`.
    fn held(&self) -> Vec<String> {
        Vec::new()
    }
    /// Let go of everything the agent holds; returns what was released. The
    /// session calls it on Esc twice, user takeover, a failed post, `release
    /// all` and exit. A backend whose post fails part way through also
    /// releases before returning the error.
    fn release_all(&mut self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// What text typed now would land in. `Secret::No` here: a backend that
    /// never looks types as before; one that looks says when it cannot tell.
    fn field(&mut self, _mode: Mode, _target: Option<TargetBinding>) -> Field {
        Field::default()
    }
    /// The field under a point, as `field` says it; its window is the one a
    /// click there brings to the front.
    fn field_at(&mut self, _mode: Mode, _target: Option<TargetBinding>, _at: Point) -> Field {
        Field::default()
    }
    /// What a click at `at`, or Return on what has focus, would run. `menu`:
    /// a context menu is open, so what cannot be read may be its Paste.
    fn command(&mut self, _at: Option<Point>, _menu: bool) -> Command {
        Command::Other
    }
    /// Which spreadsheet cell text typed now would start in: an opaque name,
    /// the same for the same workbook, sheet and cell. None: no spreadsheet
    /// in front, or it cannot tell (busy, a cell being edited).
    fn cell(&mut self, _mode: Mode, _target: Option<TargetBinding>) -> Option<String> {
        None
    }
    /// `open` in Drive, after the person agreed to a link: a Start menu app
    /// or a checked link (`open::parse`). Returns the name of what opened.
    /// A client without a launcher keeps this refusal.
    fn open(&mut self, _target: &crate::open::OpenTarget) -> Result<String, String> {
        Err("bad_command: this client cannot open apps or links".into())
    }
    /// Let go as a stop does (Esc twice, takeover, a failed post, exit): a
    /// held mouse button first goes back to where it went down
    /// (`Held::let_go_events`), so the control it was dragged onto does not
    /// fire. Backends that hold a button override it.
    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release_all()
    }
}

/// What a click or Return on something would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Command {
    #[default]
    Other,
    Paste,
    /// A menu is open and the system did not say what is there.
    Unknown,
}

/// Whether a command with this name pastes, in English or French. "Paste
/// Ctrl+V", "Coller en texte brut", and Office's paste options.
pub fn is_paste(name: &str) -> bool {
    let name = name.replace('&', "").to_lowercase();
    let first = name.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty());
    matches!(first, Some("paste" | "coller" | "collage"))
        || [
            "keep text only",
            "keep source formatting",
            "merge formatting",
            "conserver uniquement le texte",
            "conserver la mise en forme source",
            "fusionner la mise en forme",
        ]
        .iter()
        .any(|p| name.trim_start().starts_with(p))
}

/// Whether a field hides what is typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Secret {
    #[default]
    No,
    Yes,
    /// The system did not answer: never taken for an ordinary field.
    Unknown,
}

/// The field with keyboard focus.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Field {
    pub secret: Secret,
    /// Its window.
    pub window: isize,
    /// Which one in that window; empty when it has no identity.
    pub id: Vec<i32>,
}

#[cfg(test)]
mod tests {
    use super::is_paste;

    #[test]
    fn paste_commands_are_known_by_name() {
        for name in [
            "Paste",
            "&Paste",
            "Coller",
            "C&oller\tCtrl+V",
            "Paste Ctrl+V",
            "Paste as plain text",
            "Coller (P)",
            "Collage spécial…",
            "Paste…",
            "  Coller",
            "Conserver uniquement le texte (T)",
            "Keep Text Only (T)",
        ] {
            assert!(is_paste(name), "{name}");
        }
        for name in [
            "",
            "Copy",
            "Copier",
            "Pasted items",
            "Copy and paste help",
            "Décoller",
            "Cut",
        ] {
            assert!(!is_paste(name), "{name}");
        }
    }
}

/// Every OS seam a client needs, boxed so the session is OS-neutral.
pub struct Backends {
    pub capture: Box<dyn Capture>,
    pub ax: Box<dyn Accessibility>,
    pub input: Box<dyn Input>,
    pub probe: Box<dyn ProcessProbe>,
}
