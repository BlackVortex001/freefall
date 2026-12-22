//! The pill at the bottom of the screen: what it shows while Freefall
//! listens, works, asks or has just finished. Pure; `win/app.rs` draws it.

use crate::app::ToUi;

/// Longest reply or result shown; the window's history has all of it. A
/// question is never cut: the person must see the whole link.
const MAX_CHARS: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Phase {
    #[default]
    Hidden,
    /// Recording; `click`: started with the Talk button, so a button ends it.
    Listening {
        click: bool,
    },
    Working,
    /// A question with a countdown (its text is in the window state).
    Confirm,
    Done {
        ok: bool,
    },
}

#[derive(Debug, Default)]
pub struct Pill {
    pub phase: Phase,
    /// What the person asked; empty for a voice ask.
    task: String,
    /// The brain's last label.
    step: String,
    /// The last reply, and the last result or error, of this task.
    reply: Option<String>,
    line: Option<String>,
}

impl Pill {
    pub fn listen(&mut self, click: bool) {
        *self = Pill {
            phase: Phase::Listening { click },
            ..Pill::default()
        };
    }

    pub fn work(&mut self, task: &str, step: &str) {
        *self = Pill {
            phase: Phase::Working,
            task: task.into(),
            step: step.into(),
            ..Pill::default()
        };
    }

    pub fn ask(&mut self) {
        self.phase = Phase::Confirm;
    }

    pub fn answered(&mut self) {
        if self.phase == Phase::Confirm {
            self.phase = Phase::Working;
        }
    }

    /// It ended here, not in the brain (no microphone).
    pub fn fail(&mut self, why: &str) {
        self.line = Some(why.into());
        self.finish();
    }

    pub fn hide(&mut self) {
        *self = Pill::default();
    }

    /// Follow what the worker reports.
    pub fn on(&mut self, m: &ToUi) {
        // The person is talking: news of the last task is only for the history.
        if matches!(self.phase, Phase::Listening { .. }) {
            return;
        }
        match m {
            ToUi::Status(s) => {
                if matches!(s.as_str(), "Thinking" | "Working") && self.phase != Phase::Confirm {
                    self.phase = Phase::Working;
                }
                self.step = s.clone();
            }
            ToUi::Say(s) => self.reply = Some(s.clone()),
            ToUi::Line(l) if !l.is_empty() => {
                self.line = Some(l.clone());
                // An error can come with no end of task after it.
                if l.starts_with("Error: ") {
                    self.finish();
                }
            }
            ToUi::Idle => self.finish(),
            _ => {}
        }
    }

    fn finish(&mut self) {
        let done = matches!(self.phase, Phase::Done { .. });
        self.phase = match self.line.take() {
            // The answer says more than "Done: <what was asked>".
            Some(l) if l.starts_with("Done: ") => {
                if !done {
                    self.reply.get_or_insert(l);
                }
                Phase::Done { ok: true }
            }
            Some(l) => {
                self.reply = Some(l);
                Phase::Done { ok: false }
            }
            None if done => return,
            None if self.reply.is_some() => Phase::Done { ok: true },
            None => Phase::Hidden,
        };
    }

    /// The main text, and the quieter one after it.
    pub fn text(&self) -> (String, String) {
        let (main, hint) = match self.phase {
            Phase::Hidden | Phase::Confirm => ("", ""),
            Phase::Listening { click: false } => ("Listening…", "let go of the keys to send"),
            Phase::Listening { click: true } => ("Listening…", ""),
            Phase::Working if self.task.is_empty() => (self.step.as_str(), "Esc twice stops"),
            Phase::Working => return (cut(&self.task, 60), format!("{} · Esc twice stops", self.step)),
            Phase::Done { .. } => (self.reply.as_deref().unwrap_or_default(), ""),
        };
        (cut(main, MAX_CHARS), hint.into())
    }

    /// Seconds a finished pill stays: time to read it.
    pub fn linger(&self) -> Option<f64> {
        matches!(self.phase, Phase::Done { .. }).then(|| {
            let n = self.text().0.chars().count() as f64;
            (3.0 + n / 20.0).min(12.0)
        })
    }
}

fn cut(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        return s;
    }
    s.chars().take(max - 1).chain(['…']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str) -> ToUi {
        ToUi::Line(s.into())
    }

    #[test]
    fn a_task_shows_its_step_then_its_answer() {
        let mut p = Pill::default();
        p.work("what is 2+2", "Sending");
        p.on(&ToUi::Status("Thinking".into()));
        assert_eq!(p.text(), ("what is 2+2".into(), "Thinking · Esc twice stops".into()));
        p.on(&ToUi::Say("4".into()));
        assert_eq!(p.phase, Phase::Working, "a reply does not end the task");
        p.on(&line("Done: what is 2+2"));
        p.on(&ToUi::Idle);
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Done { ok: true }, "4"));
        // The brain then goes back to listening: the answer stays.
        p.on(&ToUi::Status("Listening".into()));
        p.on(&ToUi::Idle);
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Done { ok: true }, "4"));
        assert!(p.linger().is_some_and(|s| s >= 3.0));
    }

    #[test]
    fn a_stop_shows_why_even_after_a_reply_or_the_end() {
        let mut p = Pill::default();
        p.work("x", "");
        p.on(&ToUi::Say("On it".into()));
        p.on(&ToUi::Idle);
        p.on(&line("Stopped: command failed or denied: click"));
        p.on(&ToUi::Idle);
        assert_eq!(p.phase, Phase::Done { ok: false });
        assert!(p.text().0.starts_with("Stopped: "));
        p.work("y", "");
        p.on(&line("Error: No speech heard"));
        assert_eq!(p.phase, Phase::Done { ok: false }, "no end of task needed");
    }

    #[test]
    fn nothing_to_show_hides_it_and_a_question_returns_to_work() {
        let mut p = Pill::default();
        p.work("x", "");
        p.ask();
        p.on(&ToUi::Status("Working".into()));
        assert_eq!(p.phase, Phase::Confirm, "a label never replaces a question");
        p.answered();
        assert_eq!(p.phase, Phase::Working);
        p.on(&ToUi::Idle);
        assert_eq!(p.phase, Phase::Hidden);
        p.answered();
        assert_eq!(p.phase, Phase::Hidden);
    }

    #[test]
    fn talking_is_not_interrupted_by_the_last_task() {
        let mut p = Pill::default();
        p.listen(false);
        p.on(&line("Stopped: x"));
        p.on(&ToUi::Idle);
        assert_eq!(p.phase, Phase::Listening { click: false });
        p.fail("microphone: read");
        assert_eq!(p.phase, Phase::Done { ok: false });
        p.work("", "Transcribing");
        assert_eq!(p.text().0, "Transcribing");
    }

    #[test]
    fn long_text_is_cut_on_a_character() {
        let mut p = Pill::default();
        p.work("é".repeat(100).as_str(), "");
        assert_eq!(p.text().0.chars().count(), 60);
    }
}
