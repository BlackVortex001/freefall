//! A whole client session against a scripted brain in memory, with the fake
//! OS backends. Nothing on this machine is captured or touched.

use std::time::{Duration, Instant};

use freefall_client_core::backend::{AxAction, Command, Field, Input, Secret};
use freefall_client_core::fakes::{self, FakeHandles};
use freefall_client_core::media;
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{AxNode, CaptureScope, TargetBinding};
use freefall_client_core::protocol::*;
use freefall_client_core::safety::{ConfirmPolicy, Decision, UserEvent, UserEventKind};
use freefall_client_core::transport::{Incoming, MemTransport, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use serde_json::{Value, json};

const APP: TargetBinding = TargetBinding {
    pid: 4242,
    start_time: 1,
};
const T: Duration = Duration::from_millis(200);

struct Brain(MemTransport);

impl Brain {
    fn say(&mut self, kind: &str, data: Value) {
        let env = json!({"type": kind, "id": "evt_b", "session": "s_1", "ts": 1.0, "data": data});
        self.0.send_text(env.to_string()).unwrap();
    }
    /// The next text event from the client (binary frames are returned as `media`).
    fn next(&mut self) -> (String, Value) {
        match self.0.recv(T).unwrap().expect("client sent nothing") {
            Incoming::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                (v["type"].as_str().unwrap().to_string(), v["data"].clone())
            }
            Incoming::Binary(b) => {
                let (kind, ts, seq, _) = media::decode(&b).unwrap();
                ("media".into(), json!({"kind": kind as u8, "ts": ts, "seq": seq}))
            }
            Incoming::Closed => panic!("closed"),
        }
    }
    fn expect(&mut self, kind: &str) -> Value {
        let (k, d) = self.next();
        assert_eq!(k, kind, "{d}");
        d
    }
    fn idle(&mut self) -> bool {
        self.0.recv(Duration::from_millis(20)).unwrap().is_none()
    }
}

fn session(mode: Mode, private: bool) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(private.then_some(APP));
    let mut cfg = ClientConfig::new("freefall-test/0.1");
    cfg.mode = mode;
    if private {
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
    }
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    let create = brain.expect("session.create");
    assert_eq!(create["mode"], json!(mode.as_str()));
    (c, brain, handles)
}

fn command(brain: &mut Brain, c: &mut Client<MemTransport>, cmds: Value) -> Vec<Value> {
    brain.say("computer.commands", json!({ "cmds": cmds }));
    c.pump(T).unwrap();
    brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone()
}

fn button(title: &str, rect: [i64; 4], enabled: bool) -> AxNode {
    AxNode {
        role: "button".into(),
        title: Some(title.into()),
        enabled,
        owner: Some(APP),
        rect,
        ..Default::default()
    }
}

#[test]
fn frames_say_they_were_captured_after_the_inputs_before_them() {
    // The brain's settle counts a frame captured after a command's `at` as
    // showing that command, even when the frame beats the acknowledgement.
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let first = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"}]),
    );
    let at = r[0]["at"].as_f64().unwrap();
    assert!(first <= at);
    std::thread::sleep(Duration::from_millis(2));
    assert!(c.capture_once().unwrap());
    let ts = brain.expect("media")["ts"].as_f64().unwrap();
    let captured = brain.expect("media.frame.meta")["captured"].as_f64().unwrap();
    assert!(at < captured && captured <= ts, "{at} < {captured} <= {ts}");
}

#[test]
fn commands_inherit_the_batch_frame_unless_they_name_their_own() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], 1);
    brain.expect(ev::FRAME_META);
    let mut send = |batch| {
        brain.say(ev::COMMANDS, batch);
        c.pump(T).unwrap();
        brain.expect(ev::COMMAND_RESULTS)["results"].take()
    };

    let results = send(json!({"frame_seq": 1, "cmds": [
        {"cmd_id": "batch", "line": "click 10 20"},
        {"cmd_id": "legacy", "line": "click 10 20", "seq": 99},
        {"cmd_id": "own", "line": "click 10 20", "frame_seq": 0, "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true, "{results}");
    assert_eq!(results[0]["observed"]["planned"][0], "mouse_move 10.5 20.5");
    assert_eq!(results[1]["ok"], true);
    assert_eq!(results[2]["error"], "no_frame_mapping");

    let results = send(json!({"frame_seq": 99, "cmds": [
        {"cmd_id": "override", "line": "click 10 20", "frame_seq": 1},
        {"cmd_id": "unavailable", "line": "click 10 20", "seq": 1}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");

    let results = send(json!({"cmds": [
        {"cmd_id": "legacy", "line": "click 10 20", "seq": 1},
        {"cmd_id": "missing", "line": "click 10 20"}
    ]}));
    assert_eq!(results[0]["ok"], true);
    assert_eq!(results[1]["error"], "no_frame_mapping");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn full_screen_dry_run_plans_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    assert_eq!(brain.expect("media")["seq"], json!(1));
    let meta = brain.expect("media.frame.meta");
    assert_eq!((meta["width"].clone(), meta.get("region")), (json!(1280), None));
    assert!(brain.idle(), "no element table without a bound target");
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 640 360", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c2", "line": "type \"hello\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c3", "line": "say \"hi\"", "frame_seq": 1, "mode": "dry-run"},
            {"cmd_id": "c4", "line": "click 640 360", "frame_seq": 99, "mode": "dry-run"},
            {"cmd_id": "c5", "line": "click 640 360", "frame_seq": 1, "mode": "drive"},
            {"cmd_id": "c6", "line": "press #1", "frame_seq": 1, "mode": "dry-run", "element": {"table": "t1", "n": 1}},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("dry-run"));
    assert_eq!(
        r[0]["observed"]["planned"],
        json!(["mouse_move 640.5 360.5", "mouse_down left", "mouse_up left"])
    );
    assert_eq!(r[1]["observed"]["planned"], json!(["unicode 5 chars"]));
    assert_eq!(r[2]["observed"]["via"], json!("noop"));
    assert_eq!(r[3]["error"], json!("no_frame_mapping"));
    assert!(r[4]["error"].as_str().unwrap().starts_with("bad_command: mode drive"));
    assert_eq!(r[5]["error"], json!("no_target_app"));
    assert!(h.posted.borrow().is_empty(), "dry-run never posts");
    assert!(h.ax_reads.borrow().is_empty(), "no app is read without a target");
}

#[test]
fn confirmations_are_denied_and_queries_never_read_other_apps() {
    let (mut c, mut brain, h) = session(Mode::DryRun, false);
    assert_eq!(c.cfg.confirm, ConfirmPolicy::Deny);
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "cmd_id": "c1", "summary": "press return (send)", "countdown_s": 60}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("confirm.reply"),
        json!({"confirm_id": "k1", "approved": false})
    );
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("ax.result"),
        json!({"query_id": "q1", "app": null, "elements": []})
    );
    assert!(h.ax_reads.borrow().is_empty());
}

#[test]
fn private_background_session_acts_on_the_target_without_the_pointer() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    h.tree.borrow_mut().extend([
        button("Search", [600, 300, 80, 30], true),
        button("Later", [100, 100, 80, 30], false),
    ]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["region"], json!([92.0, 92.0, 816.0, 516.0]));
    assert_eq!(meta["windows"], json!(1));
    let table = brain.expect("ax.elements");
    assert_eq!(table["table"], json!("t1"));
    assert_eq!(table["elements"][0]["title"], json!("Search"));
    assert_eq!(table["elements"][1]["enabled"], json!(false));
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    assert_eq!(brain.expect("ax.elements")["unchanged"], json!(true));

    let el = |n| json!({"table": "t1", "n": n});
    let points = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = points.clone();
    c.set_command_observer(Box::new(move |_, at, _| log.borrow_mut().push(at)));
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c2", "line": "type #1 \"Jev\"", "frame_seq": 2, "mode": "background", "element": el(1)},
            {"cmd_id": "c3", "line": "press #2", "frame_seq": 2, "mode": "background", "element": el(2)},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 2, "mode": "background", "element": {"table": "t9", "n": 1}},
            {"cmd_id": "c5", "line": "click 10 10", "frame_seq": 2, "mode": "background"},
        ]),
    );
    assert_eq!(r[0]["observed"]["via"], json!("ax-press"));
    assert_eq!(r[1]["observed"]["via"], json!("ax-insert"));
    assert_eq!(r[2]["error"], json!("element_disabled"));
    assert_eq!(r[3]["error"], json!("stale_target"));
    assert_eq!(r[4]["observed"]["via"], json!("pid-events"));
    assert_eq!(h.acted.borrow().len(), 2);
    assert!(h.posted.borrow().iter().all(|(m, _)| *m == Mode::Background));
    // An element line points at the middle of its element, mapped from the
    // 1280x800 frame to its 816x516 region; an old table at nothing.
    let [x, y] = points.borrow()[0].unwrap();
    let want = [92.0 + 640.5 * 816.0 / 1280.0, 92.0 + 315.5 * 516.0 / 800.0];
    assert!((x - want[0]).abs() < 0.01 && (y - want[1]).abs() < 0.01, "{x} {y}");
    assert_eq!(points.borrow()[3], None);

    // The element moved: the old table no longer holds.
    h.tree.borrow_mut()[0].rect = [10, 10, 80, 30];
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c6", "line": "press #1", "frame_seq": 2, "mode": "background", "element": el(1)}]),
    );
    assert_eq!(r[0]["error"], json!("stale_target"));
    // Queries answer with the target's elements only.
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    let res = brain.expect("ax.result");
    assert_eq!(res["app"], json!("FixtureApp"));
    assert_eq!(res["elements"].as_array().unwrap().len(), 2);
    assert!(h.ax_reads.borrow().iter().all(|b| *b == APP));
}

#[test]
fn background_refuses_focus_stealing_element_lines_and_says_why() {
    // #747: in Background mode a focus line, or a press on a text field (which
    // focuses it), would pull the target to the front. The client refuses it
    // before the backend is called, and the refusal goes back to the brain as
    // a failed result with a reason, never dropped.
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let field = AxNode {
        role: "field".into(),
        title: Some("Name".into()),
        enabled: true,
        owner: Some(APP),
        rect: [300, 400, 200, 30],
        ..Default::default()
    };
    h.tree
        .borrow_mut()
        .extend([button("Search", [600, 300, 80, 30], true), field]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    let table = brain.expect("ax.elements");
    assert_eq!(table["elements"][0]["title"], json!("Search"));
    assert_eq!(table["elements"][1]["role"], json!("field"));

    let el = |n| json!({"table": "t1", "n": n});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "focus #1", "frame_seq": 1, "mode": "background", "element": el(1)},
            {"cmd_id": "c2", "line": "press #2", "frame_seq": 1, "mode": "background", "element": el(2)},
            {"cmd_id": "c3", "line": "focus #2", "frame_seq": 1, "mode": "background", "element": el(2)},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 1, "mode": "background", "element": el(1)},
            {"cmd_id": "c5", "line": "type #2 \"Ada\"", "frame_seq": 1, "mode": "background", "element": el(2)},
        ]),
    );
    assert_eq!(r.len(), 5, "every line gets a result: {r:?}");
    for (i, id) in ["c1", "c2", "c3"].iter().enumerate() {
        assert_eq!(r[i]["cmd_id"], json!(id));
        assert_eq!(r[i]["ok"], json!(false), "{id} is refused: {}", r[i]);
        let why = r[i]["error"].as_str().expect("a refusal carries its reason");
        assert!(why.starts_with("background_focus: "), "{why}");
        assert!(why.contains("Drive mode"), "the reason says what to do instead: {why}");
    }
    // Pressing a button and typing into a field still run in Background.
    assert_eq!(r[3]["observed"]["via"], json!("ax-press"));
    assert_eq!(r[4]["observed"]["via"], json!("ax-insert"));
    let acted = h.acted.borrow();
    assert_eq!(acted.len(), 2, "the refused lines never reached the backend: {acted:?}");
    assert!(acted.iter().all(|(_, a)| *a != AxAction::Focus));
}

#[test]
fn private_capture_stops_for_good_when_the_pid_is_reused() {
    let (mut c, mut brain, h) = session(Mode::DryRun, true);
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    h.alive.borrow_mut().insert(APP.pid, 999); // same pid, another process
    assert!(!c.capture_once().unwrap());
    h.alive.borrow_mut().insert(APP.pid, APP.start_time);
    assert!(!c.capture_once().unwrap(), "latched");
    assert!(brain.idle(), "nothing sent after the guard tripped");
    assert_eq!(*h.grabs.borrow(), 2);
    assert!(c.log.iter().any(|l| l.contains("pid was reused")));
}

#[test]
fn private_mode_sends_nothing_once_the_target_has_no_window() {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(None); // the app is closed: no window of it
    let mut cfg = ClientConfig::new("freefall-test/0.1");
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.expect("session.create");
    assert!(!c.capture_once().unwrap());
    assert!(brain.idle(), "no picture, not even of the full screen");
    assert_eq!((*h.grabs.borrow(), h.ax_reads.borrow().len()), (0, 0));
}

#[test]
fn escape_twice_nacks_and_stops_every_later_command() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    let esc = |t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    assert_eq!(c.on_user_event(esc(1.0)).unwrap(), Decision::Ignore);
    assert_eq!(c.on_user_event(esc(1.4)).unwrap(), Decision::KillAll);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": [], "released": []})
    );
    assert!(c.stopped());
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "background"}]),
    );
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.posted.borrow().is_empty());
    assert!(!c.capture_once().unwrap());
}

#[test]
fn guide_mode_refuses_every_acting_command_and_posts_nothing() {
    let (mut c, mut brain, h) = session(Mode::Guide, true);
    h.tree.borrow_mut().push(button("Search", [600, 300, 80, 30], true));
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    let el = json!({"table": "t1", "n": 1});
    // A brain (buggy or compromised) sending acting lines in guide: every one refused here.
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c2", "line": "press return", "frame_seq": 1},
            {"cmd_id": "c3", "line": "type \"hi\"", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c4", "line": "press #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c5", "line": "focus #1", "frame_seq": 1, "mode": "guide", "element": el},
            {"cmd_id": "c6", "line": "scroll 10 10 0 3", "frame_seq": 1, "mode": "guide"},
            {"cmd_id": "c7", "line": "say \"It is the blue button\"", "frame_seq": 1, "mode": "guide"},
        ]),
    );
    for res in &r[..6] {
        assert_eq!(res["ok"], json!(false), "{res}");
        assert_eq!(res["error"], json!("bad_command: guide mode never acts"), "{res}");
    }
    assert_eq!(r[6]["observed"]["via"], json!("noop"), "say is not input");
    assert!(h.posted.borrow().is_empty(), "nothing posted in guide");
    assert!(h.acted.borrow().is_empty(), "no accessibility action in guide");
}

#[test]
fn guide_accepts_v1_ink_without_claiming_an_overlay_or_posting_input() {
    let (mut c, mut brain, h) = session(Mode::Guide, true);
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "circle 40 18 12", "mode": "guide"},
            {"cmd_id": "c2", "line": "arrow 10 80 40 18", "mode": "guide"},
            {"cmd_id": "c3", "line": "highlight 4 10 80 16", "mode": "guide"},
            {"cmd_id": "c4", "line": "clear", "mode": "guide"},
            {"cmd_id": "c5", "line": "click 40 18", "mode": "guide"},
        ]),
    );
    assert_eq!(r.len(), 5);
    for res in &r[..4] {
        assert_eq!(res["ok"], true, "{res}");
        assert_eq!(res["observed"]["via"], "noop");
    }
    assert_eq!(r[4]["error"], "bad_command: guide mode never acts");
    assert!(h.posted.borrow().is_empty());
    assert!(h.acted.borrow().is_empty());
}

#[test]
fn windows_private_session_announces_the_selected_display_before_the_first_frame() {
    use freefall_client_core::backend::{Capture, Frame};
    use freefall_client_core::privacy::{CapturePlan, WindowInfo};

    struct Screens(fakes::FakeCapture);

    impl Capture for Screens {
        fn displays(&self) -> Vec<DisplayInfo> {
            let screen = |id, origin| DisplayInfo {
                id,
                origin,
                ..self.0.display.clone()
            };
            vec![
                screen(1, [0.0, 0.0]),
                screen(3, [1280.0, 0.0]),
                screen(7, [-1280.0, -200.0]),
            ]
        }
        fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
            let d = self.displays().into_iter().find(|d| d.id == display)?;
            Some([d.origin[0], d.origin[1], d.width_pt, d.height_pt])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            vec![WindowInfo {
                owner: APP,
                rect: [-1280.0, -200.0, 1280.0, 800.0],
                on_screen: true,
            }]
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            self.0.grab(display, plan)
        }
    }

    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, h) = fakes::backends(Some(APP));
    backends.capture = Box::new(Screens(fakes::FakeCapture {
        owner: Some(APP),
        ..Default::default()
    }));
    let mut cfg = ClientConfig::new("freefall-windows/0.1");
    cfg.scope = CaptureScope::Private {
        display: 7,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    let create: SessionCreate = serde_json::from_value(brain.expect("session.create")).unwrap();
    assert_eq!(create.displays.iter().map(|d| d.id).collect::<Vec<_>>(), [7, 1, 3]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    let meta = brain.expect("media.frame.meta");
    assert_eq!(meta["display"], 7);
    assert_eq!(meta["region"], json!([-1280.0, -200.0, 1280.0, 800.0]));
    brain.expect("ax.elements");
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "p", "line": "click 10 10", "frame_seq": 1, "mode": "dry-run"}]),
    );
    assert_eq!(r[0]["observed"]["planned"][0], "mouse_move -1269.5 -189.5");
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn each_capture_cycle_reads_the_live_display_layout() {
    // Public #748: a monitor moved after startup. The session refreshes the
    // layout before it reads bounds, so the frame's region follows the
    // monitor instead of the startup coordinates (Private mode found no
    // target window there before).
    use freefall_client_core::backend::{Capture, Frame};
    use freefall_client_core::privacy::{CapturePlan, WindowInfo};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Moving {
        inner: fakes::FakeCapture,
        /// Where the OS has the monitor now; `live` catches up on refresh.
        os: Rc<Cell<[f64; 2]>>,
        live: [f64; 2],
    }

    impl Capture for Moving {
        fn refresh(&mut self) {
            self.live = self.os.get();
        }
        fn displays(&self) -> Vec<DisplayInfo> {
            vec![DisplayInfo {
                origin: self.live,
                ..self.inner.display.clone()
            }]
        }
        fn display_bounds(&self, _display: u32) -> Option<[f64; 4]> {
            let d = &self.inner.display;
            Some([self.live[0], self.live[1], d.width_pt, d.height_pt])
        }
        fn windows(&self) -> Vec<WindowInfo> {
            // Windows are always read live, as on Windows.
            let o = self.os.get();
            vec![WindowInfo {
                owner: APP,
                rect: [o[0] + 10.0, o[1] + 10.0, 400.0, 300.0],
                on_screen: true,
            }]
        }
        fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
            self.inner.grab(display, plan)
        }
    }

    let os = Rc::new(Cell::new([0.0, 0.0]));
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "test"}));
    let (mut backends, _h) = fakes::backends(Some(APP));
    backends.capture = Box::new(Moving {
        inner: fakes::FakeCapture {
            owner: Some(APP),
            ..Default::default()
        },
        os: os.clone(),
        live: [0.0, 0.0],
    });
    let mut cfg = ClientConfig::new("freefall-windows/0.1");
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    assert_eq!(
        brain.expect("media.frame.meta")["region"],
        json!([2.0, 2.0, 416.0, 316.0])
    );
    brain.expect("ax.elements");

    // The user moves the monitor 1280 points right and 200 down. The
    // window keeps its place on it; the region (8 points of padding)
    // follows.
    os.set([1280.0, 200.0]);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    assert_eq!(
        brain.expect("media.frame.meta")["region"],
        json!([1282.0, 202.0, 416.0, 316.0])
    );
}

#[test]
fn session_create_carries_the_platform() {
    let (client_end, brain_end) = mem_pair();
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(
        ClientConfig::new("freefall-windows/0.1"),
        client_end,
        fakes::backends(None).0,
    );
    c.start(Duration::from_secs(1)).unwrap();
    assert_eq!(brain.expect("session.create")["platform"], json!("windows"));
    let (_, mut brain2) = {
        let (client_end, brain_end) = mem_pair();
        let mut b = Brain(brain_end);
        b.say("session.created", json!({"session": "s_2", "brain": "freefall/0.2"}));
        let mut c = Client::new(
            ClientConfig::new("freefall-test/0.1"),
            client_end,
            fakes::backends(None).0,
        );
        c.start(Duration::from_secs(1)).unwrap();
        (c, b)
    };
    assert_eq!(
        brain2.expect("session.create").get("platform"),
        None,
        "absent means macos"
    );
}

fn drive_session() -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (backends, handles) = fakes::backends(None);
    let mut cfg = ClientConfig::new("freefall-test/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, handles)
}

fn cmd(id: &str, line: &str) -> Value {
    json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "drive"})
}

/// A monitor that hands out one batch of user events per poll, in order.
fn monitor(polls: Vec<Vec<UserEvent>>) -> Box<dyn FnMut() -> Vec<UserEvent>> {
    let mut polls = polls.into_iter();
    Box::new(move || polls.next().unwrap_or_default())
}

const CLICK: UserEvent = UserEvent {
    kind: UserEventKind::MouseDown,
    tag: 0,
    t: 1.0,
};

fn esc(t: f64) -> UserEvent {
    UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    }
}

#[test]
fn escape_twice_releases_what_the_agent_holds() {
    let (mut c, mut brain, h) = drive_session();
    let r = command(
        &mut brain,
        &mut c,
        json!([cmd("c1", "hold control"), cmd("c2", "hold mouse")]),
    );
    assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
    assert_eq!(h.held.borrow().names(), ["control", "mouse_left"]);
    c.on_user_event(esc(1.0)).unwrap();
    // The first Esc while the agent holds keys is already a takeover: it lets go.
    let first = brain.expect("computer.input.nack");
    assert_eq!(first["scope"], json!("user-input"));
    assert_eq!(first["released"], json!(["control", "mouse_left"]));
    assert_eq!(c.on_user_event(esc(1.3)).unwrap(), Decision::KillAll);
    assert_eq!(brain.expect("computer.input.nack")["scope"], json!("escape"));
    assert!(h.held.borrow().is_empty());
    let posted = h.posted.borrow();
    let tail: Vec<String> = posted.iter().rev().take(2).map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        tail,
        ["key_up control", "mouse_up left"],
        "button up, then the key, actually posted"
    );
}

#[test]
fn a_stop_mid_drag_lets_go_where_the_button_went_down() {
    // Esc twice, a takeover or exit while the agent drags: letting go over
    // whatever the pointer was dragged onto would fire it.
    let lines = ["move 10 72", "hold mouse", "move 640 360"];
    for stop in ["esc", "exit"] {
        let (mut c, mut brain, h) = drive_session();
        let batch: Vec<Value> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| cmd(&format!("c{i}"), l))
            .collect();
        let r = command(&mut brain, &mut c, json!(batch));
        assert!(r.iter().all(|r| r["ok"] == json!(true)), "{r:?}");
        let down = h.posted.borrow()[0].1.to_string(); // the move before the button went down
        if stop == "esc" {
            c.on_user_event(esc(1.0)).unwrap();
        } else {
            drop(c);
        }
        let posted = h.posted.borrow();
        let tail: Vec<String> = posted.iter().rev().take(2).rev().map(|(_, e)| e.to_string()).collect();
        assert_eq!(tail, [down.as_str(), "mouse_up left"], "{stop}");
        assert!(h.held.borrow().is_empty());
    }
    // The brain's own `release all` ends the drag where the pointer is.
    let (mut c, mut brain, h) = drive_session();
    let mut batch: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| cmd(&format!("c{i}"), l))
        .collect();
    batch.push(cmd("c9", "release all"));
    command(&mut brain, &mut c, json!(batch));
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(posted.len(), 4, "{posted:?}"); // no move back
    assert_eq!(posted[3], "mouse_up left");
}

#[test]
fn takeover_fires_while_a_batch_runs_and_the_rest_never_runs() {
    let (mut c, mut brain, h) = drive_session();
    // Nothing before c1; the user clicks before c2.
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK]]));
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "press a"), cmd("c3", "press b")]}),
    );
    c.pump(T).unwrap();
    let nack = brain.expect("computer.input.nack");
    assert_eq!(
        nack,
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(results[0]["ok"], json!(true));
    for r in &results[1..] {
        assert_eq!(r["error"], json!("bad_command: interrupted by the user"));
    }
    let keys: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(
        keys,
        ["key_down shift", "key_up shift"],
        "c2 and c3 never posted, shift let go"
    );
    assert_eq!(
        c.take_takeover(),
        Some(UserEventKind::MouseDown),
        "the client can say why"
    );
    assert_eq!(c.take_takeover(), None);
}

#[test]
fn escape_twice_mid_batch_stops_before_the_next_command_in_any_mode() {
    // Background: takeover is off, Esc twice still stops the batch at once.
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![esc(1.0), esc(1.2)]]));
    let bg = |id: &str, n: u32| json!({"cmd_id": id, "line": format!("click {n} {n}"), "frame_seq": 1, "mode": "background"});
    brain.say(
        "computer.commands",
        json!({"cmds": [bg("c1", 10), bg("c2", 20), bg("c3", 30)]}),
    );
    c.pump(T).unwrap();
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "escape", "cmd_ids": ["c2", "c3"], "released": []})
    );
    let results = brain.expect("computer.command.results")["results"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        results.iter().map(|r| r["ok"].as_bool().unwrap()).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert!(c.stopped());
    assert_eq!(h.posted.borrow().len(), 3, "only c1's move, down and up");
    // Every later batch is refused.
    let r = command(&mut brain, &mut c, json!([bg("c4", 40)]));
    assert_eq!(r[0]["error"], json!("bad_command: stopped by the user"));
    assert_eq!(h.posted.borrow().len(), 3);
}

#[test]
fn the_runner_loop_sees_takeover_while_the_agent_holds_a_key() {
    // Between brain messages nothing is in flight; a held key still makes the agent busy.
    let (mut c, mut brain, h) = drive_session();
    command(&mut brain, &mut c, json!([cmd("c1", "hold control")]));
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Interrupt);
    assert_eq!(brain.expect("computer.input.nack")["released"], json!(["control"]));
    assert!(h.held.borrow().is_empty());
    // Nothing held, nothing in flight: a click is the user's own business.
    c.set_user_monitor(monitor(vec![vec![CLICK]]));
    assert_eq!(c.poll_user().unwrap(), Decision::Ignore);
}

#[test]
fn background_mode_never_takes_over_but_esc_twice_still_stops() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    c.capture_once().unwrap();
    while !brain.idle() {}
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK], vec![CLICK]]));
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let r = command(
        &mut brain,
        &mut c,
        json!([bg("c1", "click 10 10"), bg("c2", "click 20 20")]),
    );
    assert!(
        r.iter().all(|r| r["ok"] == json!(true)),
        "the user keeps working elsewhere: {r:?}"
    );
    assert_eq!(h.posted.borrow().len(), 6);
    c.set_user_monitor(monitor(vec![vec![esc(2.0), esc(2.2)]]));
    assert_eq!(c.poll_user().unwrap(), Decision::KillAll);
    assert!(c.stopped());
}

#[test]
fn a_failed_post_releases_and_so_do_release_all_and_exit() {
    let (mut c, mut brain, h) = drive_session();
    // Windows cuts the post short after the first event of `press control+c`.
    *h.fail_after.borrow_mut() = Some(1);
    let r = command(&mut brain, &mut c, json!([cmd("c1", "press control+c")]));
    assert_eq!(r[0]["ok"], json!(false));
    assert!(h.held.borrow().is_empty(), "control was let go");
    assert!(
        h.released.borrow().contains(&vec!["control".to_string()]),
        "{:?}",
        h.released.borrow()
    );
    assert_eq!(h.posted.borrow().last().unwrap().1.to_string(), "key_up control");
    // `release all` lets go of everything.
    command(&mut brain, &mut c, json!([cmd("c2", "hold shift")]));
    let r = command(&mut brain, &mut c, json!([cmd("c3", "release all")]));
    assert_eq!(r[0]["observed"]["released"], json!(["shift"]));
    // Exit (or an error unwinding the client) lets go too.
    command(&mut brain, &mut c, json!([cmd("c4", "hold option")]));
    drop(c);
    assert_eq!(h.released.borrow().last().unwrap(), &vec!["option".to_string()]);
    assert!(h.held.borrow().is_empty());
}

#[test]
fn open_is_planned_in_dry_run_and_never_leaves_the_target() {
    let open = |name: &str, mode: &str| json!([{"cmd_id": "c1", "line": format!("open \"{name}\""), "frame_seq": 1, "mode": mode}]);
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let r = command(&mut brain, &mut c, open("Notepad", "dry-run"));
    assert_eq!(r[0]["observed"], json!({"via": "dry-run", "planned": ["open"]}));
    let (mut c, mut brain, h) = session(Mode::Background, true);
    let r = command(&mut brain, &mut c, open("Notepad", "background"));
    assert_eq!(r[0]["error"], json!("off_target_app"));
    let r = command(&mut brain, &mut c, open("fixtureapp.exe", "background"));
    assert_eq!(
        r[0]["error"],
        json!("bad_command: this client cannot open apps or folders yet")
    );
    assert!(h.posted.borrow().is_empty());
}

#[test]
fn open_runs_in_drive_and_a_link_only_after_a_yes() {
    use freefall_client_core::open::OpenTarget;
    let start = |answer: bool| {
        let (client_end, brain_end) = mem_pair();
        let (backends, h) = fakes::backends(None);
        let mut cfg = ClientConfig::new("freefall-windows/0.1");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        cfg.open = true;
        cfg.confirm = ConfirmPolicy::Ask;
        let mut brain = Brain(brain_end);
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        let mut c = Client::new(cfg, client_end, backends);
        c.set_confirm_asker(Box::new(move |r| {
            assert!(
                r.summary.starts_with("Open example.com ("),
                "the host is named: {}",
                r.summary
            );
            Some(answer)
        }));
        c.start(Duration::from_secs(1)).unwrap();
        let create = brain.expect("session.create");
        assert!(create["capabilities"].as_array().unwrap().contains(&json!("open")));
        assert!(c.capture_once().unwrap());
        while !brain.idle() {}
        (c, brain, h)
    };
    let (mut c, mut brain, h) = start(true);
    let r = command(&mut brain, &mut c, json!([cmd("c1", r#"open "Microsoft Edge""#)]));
    assert_eq!(
        r[0]["observed"],
        json!({"via": "workspace", "open": "app", "opened_app": "Microsoft Edge"})
    );
    let r = command(
        &mut brain,
        &mut c,
        json!([cmd("c2", r#"open "https://Example.com/a""#)]),
    );
    assert_eq!(r[0]["observed"]["open"], json!("url"));
    let r = command(&mut brain, &mut c, json!([cmd("c3", r#"open "file:///C:/x.exe""#)]));
    assert!(r[0]["error"].as_str().unwrap().starts_with("bad_command"));
    assert_eq!(
        *h.opened.borrow(),
        vec![
            OpenTarget::App("Microsoft Edge".into()),
            OpenTarget::Link {
                url: "https://example.com/a".into(),
                host: "example.com".into()
            }
        ]
    );
    // No: nothing opens.
    let (mut c, mut brain, h) = start(false);
    let r = command(&mut brain, &mut c, json!([cmd("c1", r#"open "https://example.com/""#)]));
    assert_eq!(
        r[0]["error"],
        json!("bad_command: the person did not agree to open this link")
    );
    assert!(h.opened.borrow().is_empty());
}

fn field(secret: Secret, window: isize) -> Field {
    Field {
        secret,
        window,
        id: vec![1],
    }
}

thread_local! {
    /// The role of the text field with focus, for `typed`.
    static FOCUS: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// A Drive session that answers questions with `answer`, and what `fields`
/// says has focus at each look. Gives: done, the text and keys posted, the
/// questions asked, the error.
fn typed(answer: bool, fields: &[Field], line: &str) -> (bool, String, usize, String) {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(None);
    let mut cfg = ClientConfig::new("freefall-windows/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    cfg.confirm = ConfirmPolicy::Ask;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    c.set_confirm_asker(Box::new(move |r| {
        assert_eq!(r.summary, "Type in a password field");
        count.set(count.get() + 1);
        Some(answer)
    }));
    c.start(Duration::from_secs(1)).unwrap();
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    h.fields.borrow_mut().extend(fields.iter().cloned());
    *h.focus.borrow_mut() = FOCUS.get().map(String::from);
    let r = command(&mut brain, &mut c, json!([cmd("c1", line)]));
    let text: String = h
        .posted
        .borrow()
        .iter()
        .filter_map(|(_, e)| match e {
            PlannedEvent::Unicode { text } => Some(text.clone()),
            PlannedEvent::KeyDown { key } => Some(format!("<{key}>")),
            _ => None,
        })
        .collect();
    let error = r[0]["error"].as_str().unwrap_or_default().to_string();
    (r[0]["ok"] == json!(true), text, asked.get(), error)
}

/// A Drive session where a menu may paste. Gives, per line: done, what was
/// posted for it, the error; and the questions asked.
fn pasting(
    answer: bool,
    under: Field,
    fields: &[Field],
    commands: &[Command],
    lines: &[&str],
) -> (Vec<(bool, String, String)>, usize) {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(None);
    let mut cfg = ClientConfig::new("freefall-windows/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    cfg.platform = Some("windows".into());
    cfg.confirm = ConfirmPolicy::Ask;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    c.set_confirm_asker(Box::new(move |r| {
        assert_eq!(r.summary, "Paste in a password field");
        count.set(count.get() + 1);
        Some(answer)
    }));
    c.start(Duration::from_secs(1)).unwrap();
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    *h.under.borrow_mut() = under;
    h.fields.borrow_mut().extend(fields.iter().cloned());
    h.commands.borrow_mut().extend(commands.iter().copied());
    let done = lines
        .iter()
        .map(|line| {
            let before = h.posted.borrow().len();
            let r = command(&mut brain, &mut c, json!([cmd("c1", line)]));
            let posted: Vec<String> = h.posted.borrow()[before..]
                .iter()
                .filter_map(|(_, e)| match e {
                    PlannedEvent::MouseDown { button } => Some(format!("{button:?}").to_lowercase()),
                    PlannedEvent::KeyDown { key } => Some(key.clone()),
                    PlannedEvent::Unicode { text } => Some(text.clone()),
                    _ => None,
                })
                .collect();
            let error = r[0]["error"].as_str().unwrap_or_default().to_string();
            (r[0]["ok"] == json!(true), posted.join(" "), error)
        })
        .collect();
    (done, asked.get())
}

#[test]
fn a_menu_pastes_only_into_a_field_that_was_looked_at() {
    use Command::{Other, Paste, Unknown};
    let (no, yes, lost) = (field(Secret::No, 1), field(Secret::Yes, 1), field(Secret::Unknown, 1));
    let menu = ["click 10 20 right", "click 30 40"];
    let last = |answer, under: &Field, fields: &[Field], commands: &[Command], lines: &[&str]| {
        let (mut done, asked) = pasting(answer, under.clone(), fields, commands, lines);
        let (ok, posted, error) = done.pop().unwrap();
        assert!(ok || !error.is_empty());
        (ok, posted, asked)
    };
    let refused = |asked| (false, String::new(), asked);
    // An ordinary field: once, no question.
    let one = std::slice::from_ref(&no);
    assert_eq!(last(false, &no, one, &[Paste], &menu), (true, "left".into(), 0));
    // A password: its own question, then only into that very field.
    let same = [yes.clone(), yes.clone(), yes.clone()];
    assert_eq!(last(false, &yes, &same, &[Paste], &menu), refused(1));
    assert_eq!(
        last(true, &yes, &same, &[Paste, Other], &menu),
        (true, "control v".into(), 1)
    );
    assert_eq!(
        last(true, &yes, &same, &[Paste, Paste], &menu),
        (true, "escape control v".into(), 1),
        "the menu is still open: closed first"
    );
    for other in [
        field(Secret::Yes, 2),
        no.clone(),
        Field {
            id: vec![7],
            ..yes.clone()
        },
        Field {
            id: vec![],
            ..yes.clone()
        },
    ] {
        let moved = [yes.clone(), other.clone(), other.clone(), other];
        assert_eq!(last(true, &yes, &moved, &[Paste, Other], &menu), refused(1));
    }
    // The window changed while the menu was open.
    assert_eq!(last(true, &no, &[field(Secret::No, 2)], &[Paste], &menu), refused(0));
    // Nobody can tell the field, or the command.
    assert_eq!(last(true, &lost, one, &[Paste], &menu), refused(0));
    assert_eq!(last(true, &no, one, &[Unknown], &menu), refused(0));
    // Refused, the menu is still open: the same click again is refused too.
    let again = ["click 10 20 right", "click 30 40", "click 30 40"];
    assert_eq!(last(true, &no, one, &[Unknown, Unknown], &again), refused(0));
    assert_eq!(last(false, &yes, &same, &[Paste, Paste], &again), refused(2));
    // Other commands of a menu run as before, and end it.
    assert_eq!(last(true, &yes, &[], &[Other], &menu), (true, "left".into(), 0));
    // By the keyboard: the focused item, its letter, clipboard history.
    let keys = |key| ["click 10 20 right", key];
    assert_eq!(last(false, &yes, &same, &[Paste], &keys("press return")), refused(1));
    assert_eq!(last(false, &yes, &same, &[Paste], &keys("hold return")), refused(1));
    assert_eq!(last(true, &no, &[], &[], &keys("press p")), refused(0));
    assert_eq!(last(true, &no, &[], &[], &keys(r#"type "p""#)), refused(0));
    assert_eq!(
        last(true, &no, &[], &[], &["click 10 20 right", "press escape", "press p"]),
        (true, "p".into(), 0)
    );
    assert_eq!(last(true, &no, &[], &[], &["press win+v"]), refused(0));
    // Shift+F10 opens the menu of what has focus.
    let f10 = ["press shift+f10", "click 30 40"];
    assert_eq!(
        last(false, &no, &[yes.clone(), yes.clone()], &[Paste], &f10),
        refused(1)
    );
    // A Paste button, no menu seen opening: the field with focus.
    assert_eq!(
        last(true, &no, one, &[Paste], &["click 30 40"]),
        (true, "left".into(), 0)
    );
    assert_eq!(last(false, &no, &same, &[Paste], &["click 30 40"]), refused(1));
    assert_eq!(
        last(
            true,
            &no,
            &[lost.clone(), lost.clone(), lost.clone()],
            &[Paste],
            &["click 30 40"]
        ),
        refused(0)
    );
}

/// A text this task already typed goes only into a cell known to be another.
#[test]
fn the_same_text_goes_only_into_another_known_cell() {
    let (mut c, mut brain, h) = session(Mode::Background, true);
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    let mut sent = |cell: Option<&str>, not: &[&str]| {
        *h.cell.borrow_mut() = cell.map(String::from);
        let before = h.posted.borrow().len();
        let mut cmd = json!({"cmd_id": "c", "line": "type \"10\"", "frame_seq": 1});
        if !not.is_empty() {
            cmd["not_cells"] = json!(not);
        }
        let r = command(&mut brain, &mut c, json!([cmd])).remove(0);
        (
            r["ok"] == json!(true),
            r["observed"]["cell"].clone(),
            h.posted.borrow().len() > before,
        )
    };
    assert_eq!(sent(Some("a1"), &[]), (true, json!("a1"), true));
    assert_eq!(sent(Some("a2"), &["a1"]), (true, json!("a2"), true));
    // An arrow that moved nothing, a cell already filled, one nobody can read.
    assert_eq!(sent(Some("a1"), &["a1"]), (false, json!(null), false));
    assert_eq!(sent(Some("a1"), &["a1", "a2"]), (false, json!(null), false));
    assert_eq!(sent(None, &["a1"]), (false, json!(null), false));
    assert_eq!(sent(None, &[]), (true, json!(null), true), "outside a spreadsheet");
}

/// Text for a password field waits for a yes, also when a typed Tab leads there.
#[test]
fn a_password_field_asks_before_typing() {
    let (no, yes) = (field(Secret::No, 1), field(Secret::Yes, 1));
    let said = |answer, fields: &[Field], line| {
        let (ok, text, asked, _) = typed(answer, fields, line);
        (ok, text, asked)
    };
    let both = [yes.clone(), yes.clone()];
    assert_eq!(said(true, &both, r#"type "abc""#), (true, "abc".into(), 1));
    assert_eq!(said(false, &both, r#"type "abc""#), (false, "".into(), 1));
    assert_eq!(said(false, &[], r#"type "abc""#), (true, "abc".into(), 0));
    assert_eq!(
        said(false, &[no, yes.clone()], r#"type "bob\tabc""#),
        (false, "bob\t".into(), 1)
    );
    // One key at a time, or pasted, is the same text.
    for line in [
        "press a",
        "press shift+a",
        "press control+v",
        "press ctrl+v",
        "press a+control",
        "hold a",
    ] {
        assert_eq!(
            said(false, std::slice::from_ref(&yes), line),
            (false, "".into(), 1),
            "{line}"
        );
    }
    // Return can move on to a password box as Tab does, and a slow Tab is
    // waited for.
    let next = field(Secret::Yes, 2);
    let here = field(Secret::No, 1);
    assert_eq!(
        said(false, &[here.clone(), next.clone()], r#"type "bob\nabc""#),
        (false, "bob\n".into(), 1)
    );
    assert_eq!(
        said(false, &[here.clone(), here.clone(), here, next], r#"type "bob\tabc""#),
        (false, "bob\t".into(), 1)
    );
    // Moving about and leaving is not text.
    for line in ["press tab", "press escape", "press control+a"] {
        let (ok, _, asked) = said(false, std::slice::from_ref(&yes), line);
        assert_eq!((ok, asked), (true, 0), "{line}");
    }
}

/// S1: when the system does not say what the field is, nothing is typed; an
/// answer a moment later lets the text through.
#[test]
fn an_unreadable_field_gets_no_text() {
    let lost = vec![field(Secret::Unknown, 1); 20];
    for line in [r#"type "abc""#, "press a", "press control+v"] {
        let (ok, text, asked, error) = typed(true, &lost, line);
        assert_eq!((ok, text.as_str(), asked), (false, "", 0), "{line}");
        assert!(error.contains("nothing was typed"), "{error}");
    }
    let (ok, text, ..) = typed(true, &[field(Secret::Unknown, 1)], r#"type "abc""#);
    assert_eq!((ok, text.as_str()), (true, "abc"));
}

/// S2: a yes is for the field it was asked about, not for the one in front
/// once it is given.
#[test]
fn a_yes_is_void_once_the_field_changes() {
    let asked_for = field(Secret::Yes, 1);
    let other = Field {
        id: vec![2],
        ..asked_for.clone()
    };
    for now in [field(Secret::Yes, 2), other, field(Secret::No, 1)] {
        let (ok, text, asked, _) = typed(true, &[asked_for.clone(), now.clone()], r#"type "abc""#);
        assert_eq!((ok, text.as_str(), asked), (false, "", 1), "{now:?}");
    }
}

/// S2, for the brain's own questions: another window voids any yes, another
/// field only one about keys.
#[test]
fn the_brains_question_is_void_once_the_window_changes() {
    let at = field(Secret::No, 1);
    let next = Field {
        id: vec![2],
        ..at.clone()
    };
    for (summary, now, stands) in [
        ("press return", at.clone(), true),
        ("press return", field(Secret::No, 2), false),
        ("press return", next.clone(), false),
        ("click 10 20 (button \"Delete\")", next, true),
        ("click 10 20 (button \"Delete\")", field(Secret::No, 2), false),
        ("press return", field(Secret::Unknown, 1), false),
    ] {
        let (client_end, brain_end) = mem_pair();
        let (backends, h) = fakes::backends(None);
        let mut cfg = ClientConfig::new("freefall-windows/0.1");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        cfg.confirm = ConfirmPolicy::Ask;
        let mut brain = Brain(brain_end);
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        let mut c = Client::new(cfg, client_end, backends);
        c.set_confirm_asker(Box::new(|_| Some(true)));
        c.start(Duration::from_secs(1)).unwrap();
        while !brain.idle() {}
        let lost = now.secret == Secret::Unknown;
        h.fields.borrow_mut().push_back(at.clone());
        h.fields.borrow_mut().extend(vec![now; if lost { 3 } else { 1 }]);
        brain.say(
            "confirm.request",
            json!({"confirm_id": "k", "cmd_id": "c1", "summary": summary, "countdown_s": 60}),
        );
        c.pump(T).unwrap();
        assert_eq!(brain.expect("confirm.reply")["approved"], json!(stands), "{summary}");
    }
}

/// S2: something may still come to the front between the yes and the command
/// it was for.
#[test]
fn a_yes_is_looked_at_again_when_its_command_comes() {
    let at = field(Secret::No, 1);
    for (id, now, runs) in [
        ("c1", at.clone(), true),
        ("c1", field(Secret::No, 2), false),
        ("c2", field(Secret::No, 2), true),
    ] {
        let (client_end, brain_end) = mem_pair();
        let (backends, h) = fakes::backends(None);
        let mut cfg = ClientConfig::new("freefall-windows/0.1");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        cfg.confirm = ConfirmPolicy::Ask;
        let mut brain = Brain(brain_end);
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        let mut c = Client::new(cfg, client_end, backends);
        c.set_confirm_asker(Box::new(|_| Some(true)));
        c.start(Duration::from_secs(1)).unwrap();
        assert!(c.capture_once().unwrap());
        while !brain.idle() {}
        h.fields.borrow_mut().extend([at.clone(), at.clone(), now]);
        brain.say(
            "confirm.request",
            json!({"confirm_id": "k", "cmd_id": "c1", "summary": "press return", "countdown_s": 60}),
        );
        c.pump(T).unwrap();
        assert_eq!(brain.expect("confirm.reply")["approved"], json!(true));
        let r = command(&mut brain, &mut c, json!([cmd(id, "press return")]));
        assert_eq!(r[0]["ok"], json!(runs), "{id}: {r:?}");
        assert_eq!(h.posted.borrow().is_empty(), !runs);
    }
}

/// Clicking Now is the answer, not a takeover; Esc while the question is
/// up still interrupts, and the command is answered once.
#[test]
fn clicking_now_opens_the_link_and_esc_does_not() {
    for (during, opens) in [(vec![CLICK], true), (vec![esc(1.0), esc(1.1)], false)] {
        let (client_end, brain_end) = mem_pair();
        let (backends, h) = fakes::backends(None);
        let mut cfg = ClientConfig::new("freefall-windows/0.1");
        cfg.mode = Mode::Drive;
        cfg.drive_consent = true;
        cfg.open = true;
        cfg.confirm = ConfirmPolicy::Ask;
        let mut brain = Brain(brain_end);
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        let mut c = Client::new(cfg, client_end, backends);
        c.set_confirm_asker(Box::new(|_| Some(true)));
        c.start(Duration::from_secs(1)).unwrap();
        brain.expect("session.create");
        assert!(c.capture_once().unwrap());
        while !brain.idle() {}
        // Polls: before the command, before the question, after it.
        c.set_user_monitor(monitor(vec![vec![], vec![], during]));
        brain.say(
            "computer.commands",
            json!({ "cmds": [cmd("c1", r#"open "https://example.com/""#)] }),
        );
        c.pump(T).unwrap();
        let (mut answers, mut nacked) = (0, false);
        while let Some(Incoming::Text(m)) = brain.0.recv(Duration::from_millis(50)).unwrap() {
            let m: Value = serde_json::from_str(&m).unwrap();
            if m["type"] == json!("computer.command.results") {
                answers += m["data"]["results"].as_array().unwrap().len();
            }
            nacked |= m["type"] == json!("computer.input.nack");
        }
        assert_eq!(nacked, !opens, "Esc is reported as usual");
        assert_eq!(answers, 1, "one answer per command");
        assert_eq!(h.opened.borrow().len(), usize::from(opens));
    }
}

#[test]
fn open_never_runs_outside_drive_and_is_not_announced_without_a_launcher() {
    for (mode, open) in [(Mode::Background, true), (Mode::DryRun, true), (Mode::Drive, false)] {
        let (client_end, brain_end) = mem_pair();
        let (backends, h) = fakes::backends(Some(APP));
        let mut cfg = ClientConfig::new("freefall-windows/0.1");
        cfg.mode = mode;
        cfg.drive_consent = mode == Mode::Drive;
        cfg.open = open;
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: APP,
            name: "FixtureApp".into(),
        };
        let mut brain = Brain(brain_end);
        brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
        let mut c = Client::new(cfg, client_end, backends);
        c.start(Duration::from_secs(1)).unwrap();
        let create = brain.expect("session.create");
        let caps = create["capabilities"].as_array().unwrap().clone();
        assert_eq!(caps.contains(&json!("open")), open, "{mode:?}");
        assert!(c.capture_once().unwrap());
        while !brain.idle() {}
        let line = |l: &str| json!([{"cmd_id": "c1", "line": l, "frame_seq": 1, "mode": mode.as_str()}]);
        let r = command(&mut brain, &mut c, line(r#"open "FixtureApp""#));
        match (mode, open) {
            (Mode::Background, _) => assert_eq!(
                r[0]["error"],
                json!("bad_command: Private mode never opens apps or links")
            ),
            (Mode::DryRun, _) => assert_eq!(r[0]["observed"]["via"], json!("dry-run")),
            _ => assert_eq!(
                r[0]["error"],
                json!("bad_command: this client cannot open apps or folders yet")
            ),
        }
        // Private mode: never another app, never a link.
        let r = command(&mut brain, &mut c, line(r#"open "https://example.com/""#));
        assert_eq!(r[0]["error"], json!("off_target_app"));
        assert!(h.opened.borrow().is_empty());
    }
}

/// The brain then need not ask before a phrase or a Return in a known field.
#[test]
fn drive_reports_the_focused_field_once_after_a_command() {
    let (client_end, brain_end) = mem_pair();
    let (backends, h) = fakes::backends(None);
    let mut cfg = ClientConfig::new("freefall-windows/0.1");
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(Duration::from_secs(1)).unwrap();
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    // The focus reports sent while the client runs for `ms`.
    fn reports(c: &mut Client<MemTransport>, brain: &mut Brain, ms: u64) -> Vec<Value> {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            c.pump(Duration::from_millis(20)).unwrap();
        }
        let mut seen = Vec::new();
        while let Some(Incoming::Text(t)) = brain.0.recv(Duration::from_millis(5)).unwrap() {
            let v: Value = serde_json::from_str(&t).unwrap();
            assert_eq!(v["type"], json!("client.state"), "{v}");
            assert_eq!(v["data"]["drive_consent"], json!(true));
            seen.push(v["data"]["ax_focus"].clone());
        }
        seen
    }
    assert_eq!(reports(&mut c, &mut brain, 100), [Value::Null], "one at the start");
    *h.focus.borrow_mut() = Some("field".into());
    command(&mut brain, &mut c, json!([cmd("c_7", "click 10 10")]));
    assert!(reports(&mut c, &mut brain, 1000).is_empty(), "focus may still move");
    let field = json!({"role": "field", "title": "", "after_cmd": "c_7"});
    assert_eq!(reports(&mut c, &mut brain, 700), [field]);
    let r = command(&mut brain, &mut c, json!([cmd("c_8", r#"type "two words""#)]));
    assert_eq!(r[0]["ok"], json!(true));
    // The page moved focus to a button after the report: the space is not typed.
    *h.focus.borrow_mut() = None;
    let before = h.posted.borrow().len();
    for (id, line) in [("c_9", r#"type "two words""#), ("c_10", "press space")] {
        let r = command(&mut brain, &mut c, json!([cmd(id, line)]));
        assert!(
            r[0]["error"].as_str().unwrap().contains("focus left the text field"),
            "{line}"
        );
    }
    assert_eq!(h.posted.borrow().len(), before);
}

#[test]
fn client_state_never_names_another_app() {
    let (mut c, mut brain, _) = session(Mode::DryRun, true);
    let other = TargetBinding { pid: 7, start_time: 7 };
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(other)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], Value::Null);
    c.send_state(vec![], Point { x: 1.0, y: 2.0 }, Some(APP)).unwrap();
    assert_eq!(brain.expect("client.state")["frontmost_app"], json!("FixtureApp"));
}

#[test]
fn a_wait_holds_back_later_commands_and_the_session_stays_responsive() {
    let (mut c, mut brain, _) = session(Mode::DryRun, false);
    let ids = |v: Value| -> Vec<Value> {
        let results = v["results"].as_array().unwrap();
        results.iter().map(|r| r["cmd_id"].clone()).collect()
    };
    let start = Instant::now();
    let line = |id: &str, line: &str| json!({"cmd_id": id, "line": line});
    brain.say(
        "computer.commands",
        json!({"cmds": [line("c1", "say \"a\""), line("c2", "wait 150"), line("c3", "say \"b\"")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(ids(brain.expect("computer.command.results")), ["c1"]);
    // Frames, queries and more commands are handled while it waits.
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect("media.frame.meta");
    brain.say("ax.query", json!({"query_id": "q1"}));
    c.pump(T).unwrap();
    brain.expect("ax.result");
    brain.say("computer.commands", json!({"cmds": [line("c4", "say \"c\"")]}));
    c.pump(T).unwrap();
    assert!(brain.idle(), "c4 keeps its place in the queue");
    while c.results.len() < 4 {
        c.pump(Duration::from_secs(5)).unwrap(); // returns when the wait is over, not after 5 s
    }
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(150) && took < Duration::from_secs(3),
        "{took:?}"
    );
    assert_eq!(ids(brain.expect("computer.command.results")), ["c2", "c3", "c4"]);
}

#[test]
fn stop_cuts_a_wait_short_and_drops_what_follows() {
    let batch = json!({"cmds": [cmd("c1", "hold shift"), cmd("c2", "wait 60"), cmd("c3", "press a")]});
    let (mut c, mut brain, h) = drive_session();
    brain.say("computer.commands", batch.clone());
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    assert_eq!(c.on_user_event(CLICK).unwrap(), Decision::Interrupt);
    assert_eq!(
        brain.expect("computer.input.nack"),
        json!({"scope": "user-input", "cmd_ids": ["c2", "c3"], "released": ["shift"]})
    );
    let refused = brain.expect("computer.command.results")["results"].clone();
    assert_eq!(refused[1]["error"], json!("bad_command: interrupted by the user"));

    // The brain ends the task: nothing is sent back, and Shift comes up.
    brain.say("computer.commands", batch);
    c.pump(T).unwrap();
    brain.expect("computer.command.results");
    brain.say("computer.label.updated", json!({"label": "Paused"}));
    std::thread::sleep(Duration::from_millis(80)); // the wait is over too, but the task ended first
    c.pump(T).unwrap();
    c.pump(Duration::ZERO).unwrap();
    assert!(brain.idle());
    let posted: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    let once = ["key_down shift", "key_up shift"];
    assert_eq!(posted, [once, once].concat(), "never `press a`");
}

#[test]
fn an_asked_confirmation_goes_to_the_person_and_their_answer_to_the_brain() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    c.cfg.confirm = ConfirmPolicy::Ask;
    let request = |brain: &mut Brain, id: &str| {
        brain.say(
            "confirm.request",
            json!({"confirm_id": id, "cmd_id": "c1", "summary": "press return (send)", "countdown_s": 30}),
        )
    };
    // Ask without an asker: denied, never approved by default.
    request(&mut brain, "k0");
    c.pump(T).unwrap();
    assert_eq!(brain.expect("confirm.reply")["approved"], false);

    let asked = Rc::new(RefCell::new(Vec::new()));
    let answers = Rc::new(RefCell::new(vec![true, false]));
    let (seen, next) = (asked.clone(), answers.clone());
    c.set_confirm_asker(Box::new(move |r| {
        seen.borrow_mut().push((r.summary.clone(), r.countdown_s));
        Some(next.borrow_mut().remove(0))
    }));
    for (id, approved) in [("k1", true), ("k2", false)] {
        request(&mut brain, id);
        c.pump(T).unwrap();
        assert_eq!(
            brain.expect("confirm.reply"),
            json!({"confirm_id": id, "approved": approved})
        );
    }
    assert_eq!(asked.borrow().len(), 2);
    assert_eq!(asked.borrow()[0], ("press return (send)".to_string(), 30.0));
}

#[test]
fn esc_twice_while_the_person_decides_turns_a_yes_into_a_no() {
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    c.cfg.confirm = ConfirmPolicy::Ask;
    let pending = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let feed = pending.clone();
    c.set_user_monitor(Box::new(move || std::mem::take(&mut *feed.borrow_mut())));
    let esc = |t| UserEvent {
        kind: UserEventKind::KeyDown { escape: true },
        tag: 0,
        t,
    };
    let during = pending.clone();
    c.set_confirm_asker(Box::new(move |_| {
        during.borrow_mut().extend([esc(1.0), esc(1.2)]);
        Some(true)
    }));
    brain.say(
        "confirm.request",
        json!({"confirm_id": "k1", "summary": "delete", "countdown_s": 30}),
    );
    c.pump(T).unwrap();
    assert_eq!(brain.expect("computer.input.nack")["scope"], "escape");
    assert_eq!(brain.expect("confirm.reply")["approved"], false);
    assert!(c.stopped());
}

#[test]
fn the_observer_sees_each_command_before_it_runs() {
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    assert!(c.capture_once().unwrap());
    brain.expect("media");
    brain.expect(ev::FRAME_META);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    c.set_command_observer(Box::new(move |cmd, at, m| {
        assert_eq!(m.is_some(), at.is_some() || cmd.cmd_id == "b", "{cmd:?}");
        log.borrow_mut().push((cmd.line.clone(), at))
    }));
    brain.say(
        ev::COMMANDS,
        json!({"frame_seq": 1, "cmds": [
            {"cmd_id": "a", "line": "click 10 20"},
            {"cmd_id": "b", "line": "press return"},
            {"cmd_id": "c", "line": "click 10 20", "frame_seq": 9}
        ]}),
    );
    c.pump(T).unwrap();
    brain.expect(ev::COMMAND_RESULTS);
    let seen = seen.borrow();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].0, "click 10 20");
    assert_eq!(
        seen[0].1,
        Some([10.5, 20.5]),
        "the pixel centre, mapped like the click itself"
    );
    assert_eq!(seen[1], ("press return".to_string(), None), "a key has no point");
    assert_eq!(seen[2].1, None, "no mapping for an unknown frame: no point");
}

#[test]
fn push_to_talk_sends_pcm_frames_then_the_end_with_the_pointer() {
    let (mut c, mut brain, _h) = session(Mode::DryRun, false);
    c.send_audio(&[0, 0, 1, 0]).unwrap();
    c.send_audio(&[2, 0]).unwrap();
    for seq in [1, 2] {
        let m = brain.expect("media");
        assert_eq!((m["kind"].clone(), m["seq"].clone()), (json!(2), json!(seq)));
    }
    assert!(c.send_audio(&[1]).is_err(), "half a sample");
    assert!(c.send_audio(&[]).is_err());
    c.end_audio(Some([640.0, 360.0])).unwrap();
    assert_eq!(brain.expect(ev::INPUT_AUDIO_END), json!({"pointer": [640.0, 360.0]}));
    c.end_audio(None).unwrap();
    assert_eq!(brain.expect(ev::INPUT_AUDIO_END), json!({"pointer": null}));
}

/// Accept a move between refusals. Leave input classification to the session.
struct OffTargetInput {
    inner: Box<dyn Input>,
    error: &'static str,
}

impl Input for OffTargetInput {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        if matches!(events, [PlannedEvent::MouseMove { .. }]) {
            self.inner.post(events, mode, target)
        } else {
            Err(self.error.into())
        }
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.inner.release_all()
    }
}

fn off_target_session(client: &str, mode: Mode, error: &'static str) -> (Client<MemTransport>, Brain, FakeHandles) {
    let (client_end, brain_end) = mem_pair();
    let (mut backends, h) = fakes::backends(Some(APP));
    backends.input = Box::new(OffTargetInput {
        inner: backends.input,
        error,
    });
    let mut cfg = ClientConfig::new(client);
    cfg.mode = mode;
    cfg.drive_consent = mode == Mode::Drive;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: APP,
        name: "FixtureApp".into(),
    };
    let mut brain = Brain(brain_end);
    brain.say("session.created", json!({"session": "s_1", "brain": "freefall/0.2"}));
    let mut c = Client::new(cfg, client_end, backends);
    c.start(T).unwrap();
    brain.expect("session.create");
    assert!(c.capture_once().unwrap());
    while !brain.idle() {}
    (c, brain, h)
}

#[test]
fn background_off_target_window_refusals_get_distinct_local_hints() {
    let (mut c, mut brain, h) = off_target_session("freefall-windows/0.1", Mode::Background, "off_target_window");
    let bg = |id: &str, line: &str| json!({"cmd_id": id, "line": line, "frame_seq": 1, "mode": "background"});
    let r = command(
        &mut brain,
        &mut c,
        json!([
            bg("p1", "click 10 20"),
            bg("ok", "move 30 40"),
            bg("k1", r#"type "search words""#),
            bg("k2", "press return"),
            bg("p2", "scroll 20 30 0 1"),
        ]),
    );
    assert_eq!(r.len(), 5);
    for (res, id) in r.iter().zip(["p1", "ok", "k1", "k2", "p2"]) {
        assert_eq!(res["cmd_id"], id);
        assert_eq!(res["ok"], id == "ok");
        if id == "ok" {
            assert_eq!(res["observed"]["via"], "pid-events");
        } else {
            assert_eq!(res["error"], "off_target_window");
            assert!(res.get("observed").is_none());
        }
    }
    let pointer = "Background pointer input refused. Check that the requested point is inside the target window and unobstructed.";
    let keyboard = "Background keyboard/text input refused. Check that the target window is still open and the intended field is selected.";
    assert_eq!(
        c.refusal_hints().collect::<Vec<_>>(),
        [
            format!("p1: {pointer}"),
            format!("k1: {keyboard}"),
            format!("k2: {keyboard}"),
            format!("p2: {pointer}")
        ]
    );
    assert!(c.log.is_empty() && c.said.is_empty());
    assert_eq!(h.posted.borrow().len(), 1);
    assert_eq!(h.released.borrow().len(), 4);
}

#[test]
fn off_target_window_hints_stay_gated_to_exact_windows_background_post_failures() {
    let windows = "freefall-windows/0.1";
    for (client, mode, error) in [
        ("freefall-linux/0.1", Mode::Background, "off_target_window"),
        (windows, Mode::Drive, "off_target_window"),
        (
            windows,
            Mode::Background,
            "off_target_window: the target app is not in front",
        ),
        (windows, Mode::Background, "input: blocked part way (fake)"),
    ] {
        let (mut c, mut brain, _) = off_target_session(client, mode, error);
        let r = command(
            &mut brain,
            &mut c,
            json!([{"cmd_id": "c1", "line": "click 10 10", "frame_seq": 1}]),
        );
        assert_eq!(r[0]["error"], error);
        assert!(c.refusal_hints().next().is_none());
    }

    let (mut c, mut brain, _) = off_target_session(windows, Mode::Background, "off_target_window");
    let r = command(
        &mut brain,
        &mut c,
        json!([
            {"cmd_id": "c1", "line": "click 10 10", "frame_seq": 99},
            {"cmd_id": "c2", "line": "press #1", "frame_seq": 1, "element": {"table": "t9", "n": 1}},
        ]),
    );
    assert_eq!(r[0]["error"], "no_frame_mapping");
    assert_eq!(r[1]["error"], "stale_target");
    assert!(c.refusal_hints().next().is_none());

    c.cfg.scope = CaptureScope::FullScreen { display: 1 };
    let r = command(
        &mut brain,
        &mut c,
        json!([{"cmd_id": "c3", "line": "press return", "frame_seq": 1}]),
    );
    assert_eq!(r[0]["error"], "no_target_app");
    assert!(c.refusal_hints().next().is_none());
}

/// A Drive session of a client that holds tasks (`steer`).
fn steer_session() -> (Client<MemTransport>, Brain, FakeHandles) {
    let (mut c, brain, h) = drive_session();
    c.cfg.steer = true;
    (c, brain, h)
}

fn label(c: &mut Client<MemTransport>, brain: &mut Brain, label: &str) {
    brain.say("computer.label.updated", json!({ "label": label }));
    c.pump(T).unwrap();
}

fn moved() -> UserEvent {
    UserEvent {
        kind: UserEventKind::MouseMove,
        tag: 0,
        t: 1.0,
    }
}

#[test]
fn a_held_task_refuses_commands_until_the_brain_goes_on() {
    let (mut c, mut brain, h) = steer_session();
    c.set_user_monitor(monitor(vec![vec![], vec![CLICK]]));
    brain.say(
        "computer.commands",
        json!({"cmds": [cmd("c1", "press a"), cmd("c2", "press b")]}),
    );
    c.pump(T).unwrap();
    assert_eq!(brain.expect("computer.input.nack")["cmd_ids"], json!(["c2"]));
    brain.expect("computer.command.results");
    assert_eq!(c.held(), Some(false), "a click waits for the person");
    assert_eq!(c.take_takeover(), None, "the task did not end");
    // Sent before the brain read the nack: never runs.
    let r = command(&mut brain, &mut c, json!([cmd("c3", "press c")]));
    assert_eq!(r[0]["error"], json!("bad_command: interrupted by the user"));
    // An older label does not end the hold; the one after "On hold" does.
    label(&mut c, &mut brain, "Thinking");
    assert!(c.held().is_some());
    label(&mut c, &mut brain, "On hold");
    c.resume().unwrap();
    brain.expect("task.resume");
    label(&mut c, &mut brain, "Thinking");
    assert_eq!(c.held(), None);
    let r = command(&mut brain, &mut c, json!([cmd("c4", "press d")]));
    assert_eq!(r[0]["ok"], json!(true));
    let keys: Vec<String> = h.posted.borrow().iter().map(|(_, e)| e.to_string()).collect();
    assert_eq!(keys, ["key_down a", "key_up a", "key_down d", "key_up d"]);
}

#[test]
fn the_labels_of_an_older_hold_do_not_end_a_newer_one() {
    let (mut c, mut brain, _h) = steer_session();
    c.pause(false).unwrap();
    c.resume().unwrap();
    c.pause(false).unwrap();
    for l in ["On hold", "Thinking", "On hold"] {
        label(&mut c, &mut brain, l);
        assert!(c.held().is_some(), "{l}");
    }
    c.resume().unwrap();
    label(&mut c, &mut brain, "Thinking");
    assert_eq!(c.held(), None);
}

#[test]
fn only_mouse_movement_goes_on_by_itself_and_only_once_still() {
    for click in [false, true] {
        let (mut c, mut brain, _h) = steer_session();
        c.pause(true).unwrap();
        brain.expect("computer.input.nack");
        label(&mut c, &mut brain, "On hold");
        std::thread::sleep(Duration::from_millis(1200));
        c.on_user_event(if click { CLICK } else { moved() }).unwrap();
        c.resume_when_still().unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        c.resume_when_still().unwrap();
        assert!(brain.idle(), "moved 1.2 s ago");
        std::thread::sleep(Duration::from_millis(900));
        c.resume_when_still().unwrap();
        c.resume_when_still().unwrap();
        if click {
            assert!(brain.idle(), "a click waits for Resume");
        } else {
            brain.expect("task.resume");
            assert!(brain.idle(), "asked once");
        }
    }
}

#[test]
fn speaking_up_during_a_question_holds_the_task_before_the_no() {
    let (mut c, mut brain, _h) = steer_session();
    c.cfg.confirm = ConfirmPolicy::Ask;
    c.set_confirm_asker(Box::new(|_| None));
    let ask = json!({"confirm_id": "k1", "summary": "send", "countdown_s": 30});
    brain.say("confirm.request", ask.clone());
    c.pump(T).unwrap();
    brain.expect("computer.input.nack"); // first, so the brain does not read the no as a refusal
    assert_eq!(brain.expect("confirm.reply")["approved"], false);
    // Another question on its way is not shown.
    c.set_confirm_asker(Box::new(|_| panic!("held")));
    brain.say("confirm.request", ask);
    c.pump(T).unwrap();
    assert_eq!(brain.expect("confirm.reply")["approved"], false);
    // The task ended meanwhile: nothing is held any more.
    label(&mut c, &mut brain, "Listening");
    assert_eq!(c.held(), None);
}

/// Types `cmds` while the brain says `news` at the `at`th look at the person.
/// Gives what was typed and each command's error.
fn typed_until(at: usize, news: (&'static str, Value), cmds: Value) -> (String, Vec<String>) {
    let (mut c, brain, h) = drive_session();
    let brain = std::rc::Rc::new(std::cell::RefCell::new(brain));
    let (said, mut looks) = (brain.clone(), 0);
    c.set_user_monitor(Box::new(move || {
        looks += 1;
        if looks == at {
            said.borrow_mut().say(news.0, news.1.clone());
        }
        Vec::new()
    }));
    brain.borrow_mut().say("computer.commands", json!({ "cmds": cmds }));
    c.pump(T).unwrap();
    let r = brain.borrow_mut().expect("computer.command.results");
    let errors = r["results"].as_array().unwrap().iter();
    let errors = errors.map(|r| r["error"].as_str().unwrap_or_default().to_string());
    let posted = h.posted.borrow();
    let text = posted.iter().map(|(_, e)| match e {
        PlannedEvent::Unicode { text } => text.clone(),
        PlannedEvent::KeyDown { key } => format!("<{key}>"),
        _ => String::new(),
    });
    (text.collect(), errors.collect())
}

/// I1: once the person speaks, a long text stops where it is, says how far it
/// got, and nothing of the old plan follows.
#[test]
fn speech_stops_a_long_text_and_what_follows_it() {
    let long = "abcdefghij".repeat(10);
    let cmds = || json!([cmd("c1", &format!("type \"{long}\"")), cmd("c2", "press enter")]);
    let speaks = ("live.activity", json!({"who": "user", "active": true}));
    let (text, errors) = typed_until(3, speaks, cmds());
    assert_eq!(text, long[..40], "{errors:?}");
    assert!(
        errors[0].starts_with("suspended: ") && errors[0].contains("40 of 100"),
        "{errors:?}"
    );
    assert!(errors[1].starts_with("suspended: "), "{errors:?}");
    let held = ("computer.label.updated", json!({"label": "On hold"}));
    assert_eq!(typed_until(2, held, cmds()).0, long[..20]);
    // The end of their words, or the agent's own voice, stops nothing.
    let quiet = ("live.activity", json!({"who": "user", "active": false}));
    let (text, errors) = typed_until(3, quiet, cmds());
    assert!(
        text.starts_with(&long) && errors.iter().all(String::is_empty),
        "{errors:?}"
    );
}

/// A long text goes on only in the window it began in.
#[test]
fn a_long_text_stops_when_another_window_comes_forward() {
    let fields = [field(Secret::No, 1), field(Secret::No, 1), field(Secret::No, 2)];
    let (ok, text, _, error) = typed(true, &fields, &format!("type \"{}\"", "x".repeat(100)));
    assert_eq!((ok, text.len()), (false, 40));
    assert!(error.contains("40 of 100"), "{error}");
}

/// S2: a yes for a password field covers no other field, also in the middle of
/// a long password, and in the same window.
#[test]
fn a_long_password_stops_when_an_ordinary_field_takes_focus() {
    let secret = field(Secret::Yes, 1);
    let plain = Field {
        id: vec![2],
        ..field(Secret::No, 1)
    };
    let fields = [secret.clone(), secret, plain];
    let (ok, text, asked, error) = typed(true, &fields, &format!("type \"{}\"", "x".repeat(30)));
    assert_eq!((ok, text.len(), asked), (false, 20, 1), "{error}");
}

/// A Tab that never left a one-line field: what comes next is not for it.
/// In a document a Tab is text, and the field stays the same.
#[test]
fn text_after_a_tab_that_moved_nothing_is_not_typed_in_the_old_field() {
    let here = vec![field(Secret::No, 1); 8];
    for (role, all) in [("field", false), ("document", true)] {
        FOCUS.set(Some(role));
        let (ok, text, _, error) = typed(true, &here, r#"type "bob\tabc""#);
        FOCUS.set(None);
        assert_eq!(
            (ok, text.as_str()),
            (all, if all { "bob\tabc" } else { "bob\t" }),
            "{role}"
        );
        assert!(all || error.contains("4 of 7"), "{error}");
    }
}

/// The brain holds a task too, when the person speaks in Live: it shows as
/// held and Resume sends it on.
#[test]
fn a_hold_of_the_brain_can_be_resumed_here() {
    let (mut c, mut brain, _h) = steer_session();
    label(&mut c, &mut brain, "On hold");
    assert_eq!(c.held(), Some(false));
    c.resume().unwrap();
    brain.expect("task.resume");
    label(&mut c, &mut brain, "Thinking");
    assert_eq!(c.held(), None);
}

/// Nothing stays pressed while they speak; a mouse that only moves changes
/// nothing, but Pause makes the hold theirs.
#[test]
fn a_hold_of_the_brain_lets_go_and_can_become_theirs() {
    let (mut c, mut brain, h) = steer_session();
    c.set_user_monitor(monitor(vec![vec![], vec![], vec![moved()]]));
    command(&mut brain, &mut c, json!([cmd("c1", "hold shift")]));
    assert!(!h.held.borrow().names().is_empty());
    label(&mut c, &mut brain, "On hold");
    assert!(h.held.borrow().names().is_empty());
    while !brain.idle() {}
    for _ in 0..3 {
        c.poll_user().unwrap();
    }
    assert_eq!(c.held(), Some(false));
    assert!(brain.idle(), "a mere move is no pause of theirs");
    c.pause(false).unwrap();
    assert_eq!(brain.expect("computer.input.nack")["scope"], "user-input");
    label(&mut c, &mut brain, "Thinking"); // sent before the brain read it
    assert_eq!(c.held(), Some(false));
}
