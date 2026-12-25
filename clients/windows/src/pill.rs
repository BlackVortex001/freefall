//! The pill at the bottom of the screen: what it shows while Freefall
//! listens, works, asks or has just finished. Pure; `win/app.rs` draws it.

use crate::app::{Live, ToUi};
use crate::lang::tr;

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
    /// The task waits for the person: a field to correct it, and Resume.
    Held,
    /// Live voice is on and nothing else shows.
    Live,
    /// The finished task gets a name, to be saved.
    Naming,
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
    /// The task is on hold (`ToUi::Held`), whatever shows now.
    held: Option<bool>,
    /// Live voice, from the click that starts it: the last words, dollars,
    /// and whether the microphone is off for now.
    live: Option<(String, f64, bool)>,
    /// How many times the brain still has to answer that the microphone is
    /// closed: until then, sound can be on its way.
    closing: usize,
    /// The question came from a step of Live itself, not from a task.
    asked_live: bool,
    /// Windows is still opening the microphone: words said now are lost.
    opening: bool,
}

impl Pill {
    /// Live voice starts, or ended.
    pub fn set_live(&mut self, on: bool) {
        self.live = on.then(|| (tr("Live: connecting…").into(), 0.0, false));
        self.opening = on;
        self.closing = 0;
        if matches!(self.phase, Phase::Hidden | Phase::Live | Phase::Done { .. }) {
            self.phase = self.rest();
        }
    }

    /// What Live has cost so far, while it is on.
    pub fn live(&self) -> Option<f64> {
        self.live.as_ref().map(|l| l.1)
    }

    pub fn muted(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.2)
    }

    /// `asked`: the brain was told, and will answer (`Live::Muted`).
    pub fn mute(&mut self, off: bool, asked: bool) {
        self.closing += usize::from(off && asked);
        if let Some(l) = self.live.as_mut() {
            l.2 = off;
        }
    }

    /// A last word that is no task's result.
    pub fn say(&mut self, text: &str) {
        self.phase = Phase::Done { ok: true };
        self.reply = Some(tr(text).into());
        self.line = None;
    }

    /// Ask for the name of the task to save, or again when `why` it cannot be.
    pub fn name(&mut self, why: &str) {
        self.phase = Phase::Naming;
        self.line = (!why.is_empty()).then(|| why.into());
    }

    /// The field is for typing: a correction or a name.
    pub fn types(&self) -> bool {
        self.waits() || self.phase == Phase::Naming
    }

    fn rest(&self) -> Phase {
        if self.live.is_some() {
            Phase::Live
        } else {
            Phase::Hidden
        }
    }

    pub fn listen(&mut self, click: bool) {
        *self = Pill {
            phase: Phase::Listening { click },
            opening: true,
            task: std::mem::take(&mut self.task),
            held: self.held,
            live: self.live.take(),
            ..Pill::default()
        };
    }

    /// A task, or what corrects the one on hold (empty when it was spoken).
    pub fn work(&mut self, task: &str, step: &str) {
        let same = task.is_empty() && self.held.is_some();
        *self = Pill {
            phase: Phase::Working,
            task: if same {
                std::mem::take(&mut self.task)
            } else {
                task.into()
            },
            step: step.into(),
            held: self.held,
            live: self.live.take(),
            ..Pill::default()
        };
    }

    /// On hold until the person says: a field and Resume. After a mere mouse
    /// move the task goes on by itself, so Correct stays where it was.
    pub fn waits(&self) -> bool {
        self.phase == Phase::Held && self.held != Some(true)
    }

    /// A task runs or waits: what the person says now corrects it.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Working | Phase::Held | Phase::Confirm)
    }

    pub fn ask(&mut self) {
        if self.phase != Phase::Confirm {
            self.asked_live = self.phase == Phase::Live;
        }
        self.phase = Phase::Confirm;
    }

    pub fn answered(&mut self) {
        if self.phase == Phase::Confirm {
            self.phase = if self.asked_live { self.rest() } else { Phase::Working };
        }
    }

    /// It ended here, not in the brain (no microphone).
    pub fn fail(&mut self, why: &str) {
        self.line = Some(why.into());
        self.finish();
    }

    pub fn hide(&mut self) {
        *self = Pill {
            phase: self.rest(),
            live: self.live.take(),
            ..Pill::default()
        };
    }

    /// Follow what the worker reports.
    pub fn on(&mut self, m: &ToUi) {
        if let ToUi::Held(held) = m {
            self.held = *held;
            self.phase = match (self.phase, held) {
                (Phase::Working, Some(_)) => Phase::Held,
                (Phase::Held, None) => {
                    self.line = None; // why the last correction failed
                    Phase::Working
                }
                (p, _) => p,
            };
        }
        if let (ToUi::MicOn, true, Some((words, ..))) = (m, self.opening, self.live.as_mut()) {
            // Even before the model listens: what is said now is kept for it.
            *words = tr("Live: speak when you want").into();
        }
        if let (ToUi::Live(news), Some((words, usd, muted))) = (m, self.live.as_mut()) {
            match news {
                Live::On if self.opening && !*muted => *words = tr("Wait: opening the microphone…").into(),
                Live::On => *words = tr("Live: speak when you want").into(),
                Live::Text { text, .. } if !text.trim().is_empty() => *words = text.clone(),
                Live::Cost(now, _) => *usd = *now,
                Live::Muted(true) => self.closing = self.closing.saturating_sub(1),
                _ => {}
            }
        }
        if matches!(m, ToUi::MicOn) {
            self.opening = false;
        }
        // The person is talking: news of the last task is only for the history.
        if matches!(self.phase, Phase::Listening { .. }) {
            return;
        }
        match m {
            ToUi::Status(s) => {
                // A step of Live takes a tenth of a second: shown, it would only
                // blink. What Live hands to the planner starts with "Thinking".
                let step = s == "Working" && self.phase == Phase::Live;
                if matches!(s.as_str(), "Thinking" | "Working")
                    && !step
                    && self.phase != Phase::Confirm
                    && self.held.is_none()
                {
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
            ToUi::Idle => {
                self.held = None;
                self.finish();
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        if self.phase == Phase::Naming {
            return; // the brain only went back to listening
        }
        if self.held.is_some() {
            self.phase = Phase::Held; // only the correction failed (nothing heard)
            return;
        }
        let done = matches!(self.phase, Phase::Done { .. });
        self.phase = match self.line.take() {
            // The answer says more than "Done: <what was asked>".
            Some(l) if l.starts_with("Done: ") => {
                if !done {
                    self.reply.get_or_insert_with(|| tr(&l).into());
                }
                Phase::Done { ok: true }
            }
            Some(l) => {
                self.reply = Some(tr(&l).into());
                Phase::Done { ok: false }
            }
            None if done => return,
            None if self.reply.is_some() => Phase::Done { ok: true },
            None => self.rest(),
        };
    }

    /// The main text, and the quieter one after it.
    pub fn text(&self) -> (String, String) {
        let mic = match self.live {
            // The screen is still sent when the microphone is closed.
            Some((.., true)) if self.closing > 0 => "mic closing · screen shared",
            Some((.., true)) => "mic off · screen shared",
            Some(_) => "mic on · screen shared",
            None => "",
        };
        let (main, hint) = match self.phase {
            Phase::Hidden => ("", ""),
            Phase::Confirm => ("", mic),
            Phase::Live => {
                let (words, usd) = self.live.as_ref().map_or(("", 0.0), |(w, u, _)| (w.as_str(), *u));
                return (cut(words, MAX_CHARS), tr(&format!("{mic} · ${usd:.2}")).into());
            }
            Phase::Listening { .. } if self.opening => ("Wait: opening the microphone…", ""),
            Phase::Listening { click: false } => ("Listening…", "let go of the keys to send"),
            Phase::Listening { click: true } => ("Listening…", ""),
            Phase::Working if self.live.is_some() => {
                return (
                    cut(&tr(&self.step), MAX_CHARS),
                    tr(&format!("{mic} · Esc twice stops")).into(),
                );
            }
            Phase::Working if self.task.is_empty() => (self.step.as_str(), "Esc twice stops"),
            Phase::Working => {
                let hint = format!("{} · Esc twice stops", self.step);
                return (cut(&self.task, 60), tr(&hint).into());
            }
            Phase::Held => match &self.line {
                Some(l) => (l.as_str(), mic),
                None if self.held == Some(true) => ("On hold until the mouse rests", mic),
                None => ("On hold", mic),
            },
            Phase::Naming => (self.line.as_deref().unwrap_or("Name this task to run it again"), ""),
            // What the model answered is shown as it is.
            Phase::Done { .. } => {
                let reply = self.reply.as_deref().unwrap_or_default();
                return (cut(reply, MAX_CHARS), tr(mic).into());
            }
        };
        (cut(&tr(main), MAX_CHARS), tr(hint).into())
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
    fn live_says_speak_only_once_the_microphone_hears() {
        for mic_first in [true, false] {
            let mut p = Pill::default();
            p.set_live(true);
            assert_eq!(p.text().0, "Live: connecting…");
            if !mic_first {
                p.on(&ToUi::Live(Live::On));
                assert_eq!(p.text().0, "Wait: opening the microphone…");
            }
            p.on(&ToUi::MicOn);
            assert_eq!(p.text().0, "Live: speak when you want");
            p.on(&ToUi::Live(Live::On));
            assert_eq!(p.text().0, "Live: speak when you want");
        }
    }

    #[test]
    fn a_step_of_live_does_not_blink() {
        let mut p = Pill::default();
        p.set_live(true);
        p.on(&ToUi::Status("Working".into()));
        assert_eq!(p.phase, Phase::Live);
        p.ask();
        p.answered();
        assert_eq!(p.phase, Phase::Live, "nor after its question");
        p.on(&ToUi::Status("Thinking".into()));
        p.on(&ToUi::Status("Working".into()));
        assert_eq!(p.phase, Phase::Working, "a task shows");
        p.ask();
        p.answered();
        assert_eq!(p.phase, Phase::Working);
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
    fn a_name_is_asked_until_it_is_saved() {
        let mut p = Pill::default();
        p.work("open youtube", "");
        p.on(&line("Done: open youtube"));
        p.on(&ToUi::Idle);
        p.name("");
        p.on(&ToUi::Status("Listening".into()));
        p.on(&ToUi::Idle);
        assert!(p.phase == Phase::Naming && p.types() && !p.busy() && p.linger().is_none());
        p.name("Give it a name.");
        assert_eq!(p.text().0, "Give it a name.");
        p.say("Saved.");
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Done { ok: true }, "Saved."));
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
    fn live_stays_on_screen_until_it_ends() {
        let mut p = Pill::default();
        p.set_live(true);
        p.on(&ToUi::Live(Live::On));
        assert_eq!(p.phase, Phase::Live);
        p.on(&ToUi::Live(Live::Cost(0.123, None)));
        assert_eq!(p.text().1, "mic on · screen shared · $0.12");
        p.on(&ToUi::Status("Thinking".into()));
        assert_eq!(p.phase, Phase::Working);
        assert!(p.text().1.contains("mic on"), "never hidden that it listens");
        p.mute(true, true);
        assert!(p.text().1.contains("mic closing"), "sound can still be on its way");
        p.mute(false, true);
        p.mute(true, true);
        p.on(&ToUi::Live(Live::Muted(true)));
        assert!(p.text().1.contains("mic closing"), "that answered the first time");
        p.on(&ToUi::Live(Live::Muted(false)));
        p.on(&ToUi::Live(Live::Muted(true)));
        p.work("", "Working");
        assert!(
            p.muted() && p.text().1.contains("mic off · screen shared"),
            "a new step keeps it muted"
        );
        p.mute(false, true);
        p.ask();
        assert_eq!(p.text().1, "mic on · screen shared");
        p.answered();
        p.on(&ToUi::Idle);
        assert_eq!((p.phase, p.live()), (Phase::Live, Some(0.123)));
        p.work("x", "");
        p.on(&line("Done: x"));
        p.on(&ToUi::Idle);
        p.hide();
        assert_eq!(p.phase, Phase::Live);
        p.set_live(false);
        assert_eq!((p.phase, p.live()), (Phase::Hidden, None));
    }

    #[test]
    fn talking_is_not_interrupted_by_the_last_task() {
        let mut p = Pill::default();
        p.listen(false);
        assert_eq!(p.text().0, "Wait: opening the microphone…");
        p.on(&line("Stopped: x"));
        p.on(&ToUi::MicOn);
        assert_eq!(p.text().0, "Listening…");
        p.on(&ToUi::Idle);
        assert_eq!(p.phase, Phase::Listening { click: false });
        p.fail("microphone: read");
        assert_eq!(p.phase, Phase::Done { ok: false });
        p.work("", "Transcribing");
        assert_eq!(p.text().0, "Transcribing");
    }

    #[test]
    fn a_held_task_keeps_its_name_and_outlives_a_failed_correction() {
        let mut p = Pill::default();
        p.work("open youtube", "Working");
        p.on(&ToUi::Held(Some(false)));
        assert!(p.waits() && p.busy());
        p.on(&ToUi::Status("Thinking".into())); // sent before the brain knew
        assert_eq!(p.phase, Phase::Held);
        p.listen(false);
        p.on(&ToUi::Status("On hold".into()));
        p.work("", "Transcribing");
        assert_eq!(p.text().0, "open youtube");
        p.on(&line("Error: No speech heard"));
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Held, "Error: No speech heard"));
        p.listen(false);
        p.fail("No microphone");
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Held, "No microphone"));
        p.on(&ToUi::Held(None));
        assert_eq!((p.phase, p.text().0.as_str()), (Phase::Working, "open youtube"));
        // The end of the task ends the hold.
        p.on(&ToUi::Held(Some(true)));
        assert!(p.phase == Phase::Held && !p.waits());
        p.on(&line("Stopped: open youtube"));
        p.on(&ToUi::Idle);
        assert_eq!(p.phase, Phase::Done { ok: false });
    }

    #[test]
    fn long_text_is_cut_on_a_character() {
        let mut p = Pill::default();
        p.work("é".repeat(100).as_str(), "");
        assert_eq!(p.text().0.chars().count(), 60);
    }
}
