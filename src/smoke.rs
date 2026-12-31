//! Opt-in diagnostics for the application's own framebuffer and isolated test repositories.
use crate::state::{Desktop, Dialog};
use std::{
    env,
    fs::File,
    io::Write as _,
    sync::atomic::{AtomicUsize, Ordering},
};
pub fn capture(app: &mut Desktop, ctx: &egui::Context) {
    static STEP: AtomicUsize = AtomicUsize::new(0);
    let Some(target) = env::var_os("VSCTREE_FRAME") else {
        return;
    };
    if app.worker.busy() {
        ctx.request_repaint();
        return;
    }
    let step = STEP.fetch_add(1, Ordering::Relaxed);
    if step == 1 {
        match env::var("VSCTREE_SCREEN").unwrap_or_default().as_str() {
            "history" => app.history(".".into()),
            "tree" => {
                // Match only directory names returned by the real working
                // copy listing, just like reopening an expanded tree.
                if let Some(path) = env::var_os("VSCTREE_TREE_FILE") {
                    let path = std::path::PathBuf::from(path);
                    app.session.open_dirs.extend(
                        path.ancestors()
                            .skip(1)
                            .filter(|p| !p.as_os_str().is_empty())
                            .map(std::path::Path::to_owned),
                    );
                    app.session.focus = Some(path);
                }
                app.folder(".".into())
            }
            "commit" => app.choose(
                app.ws
                    .as_ref()
                    .unwrap()
                    .snapshot
                    .entries
                    .iter()
                    .take(1)
                    .map(|e| e.path.clone())
                    .collect(),
            ),
            "checkout" => app.checkout_dialog(),
            "settings" => app.dialog = Some(Dialog::Options),
            _ => {}
        }
    }
    if step < 6 {
        ctx.request_repaint();
        return;
    }
    if step != 6 {
        return;
    }
    let stop = ctx.clone();
    ctx.request_screenshot(move |img| {
        let mut f = File::create_new(target).unwrap();
        write!(
            f,
            "P6\n{} {}\n255\n",
            img.resolution()[0],
            img.resolution()[1]
        )
        .unwrap();
        let pixels: Vec<u8> = img
            .pixels()
            .iter()
            .flat_map(|p| [p.r(), p.g(), p.b()])
            .collect();
        f.write_all(&pixels).unwrap();
        stop.send_viewport_cmd(egui::ViewportCommand::Close);
    });
}

// Only present in opt-in test builds. tools/desktop-lab.py launches a fresh
// process for every run. No global desktop events or system settings are used.
use crate::jobs::{Op, Write};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Probe {
    mode: String,
    step: u8,
    started: Option<Instant>,
    key_ms: f64,
    scroll_ms: f64,
    pub first_row: usize,
}

impl Probe {
    pub fn new() -> Self {
        Self {
            mode: env::var("VSCTREE_PROBE").unwrap_or_default(),
            ..Self::default()
        }
    }
    pub fn inject(&mut self, input: &mut egui::RawInput) {
        if self.mode != "measure" {
            return;
        }
        match self.step {
            10 => self.step = 2,
            2 => {
                self.started = Some(Instant::now());
                input.events.push(egui::Event::Text("group-".into()));
                self.step = 3;
            }
            4 => {
                self.started = Some(Instant::now());
                input.events.extend([
                    egui::Event::PointerMoved(egui::pos2(310., 350.)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., -500.),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
                self.step = 5;
            }
            _ => {}
        }
    }
    fn elapsed(&self) -> f64 {
        self.started.unwrap().elapsed().as_secs_f64() * 1000.
    }
}

pub(crate) fn probe(app: &mut Desktop, ctx: &egui::Context) {
    let mode = app.probe.mode.as_str();
    if mode.is_empty() {
        return;
    }
    ctx.request_repaint();
    let step = app.probe.step;
    if step == 0 {
        if mode == "measure" {
            ctx.request_screenshot(|_| println!("frame"));
        }
        app.probe.step = 1;
        return;
    }
    let idle = !app.worker.busy();
    if step == 1 {
        if !idle {
            return;
        }
        let ws = app.ws.as_ref().expect("Missing test working copy");
        let home = &app.platform.home;
        let root = home.parent().unwrap();
        assert!(home.ends_with("settings") && home.join("desktop-lab").is_file());
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("vsctree-desktop-")
        );
        assert_eq!(ws.wc.root, root.join("wc"));
        assert_eq!(
            ws.wc.url,
            url::Url::from_file_path(root.join("repo"))
                .unwrap()
                .as_str()
        );
    }
    match (mode, step) {
        ("interrupt", 1) => {
            assert!(app.can_update());
            app.probe.step = 2;
            app.start(Op::Write(Write::Update));
        }
        ("interrupt", 2) if idle => panic!("Expected a process interruption"),
        ("inspect", 1) => {
            assert!(app.ws.as_ref().unwrap().recovery && !app.writable());
            println!("read-only recovery");
            app.probe.step = 9;
        }
        ("recover", 1) => {
            assert!(app.ws.as_ref().unwrap().recovery && !app.writable());
            app.probe.step = 2;
            app.start(Op::Acknowledge);
        }
        ("recover", 2) if idle => {
            assert!(app.can_update(), "{}", app.notice);
            app.probe.step = 3;
            app.start(Op::Write(Write::Update));
        }
        ("recover", 3) if idle => {
            assert!(app.writable() && !app.failed, "{}", app.notice);
            let snapshot = &app.ws.as_ref().unwrap().snapshot;
            if let Some(first) = snapshot.conflicts.first() {
                assert_eq!(app.session.focus.as_ref(), Some(&first.path));
                assert!(matches!(
                    &app.detail,
                    Some(crate::state::Detail::Merge(m, None))
                        if m.conflict.tree && !m.can_accept_working
                ));
                assert!(snapshot.conflicts.iter().all(|c| {
                    c.tree
                        && snapshot
                            .entries
                            .iter()
                            .any(|e| e.path == c.path && !e.committable())
                }));
            }
            let paths: Vec<_> = snapshot.conflicts.iter().map(|c| &c.path).collect();
            println!("{}", serde_json::to_string(&paths).unwrap());
            app.probe.step = 9;
        }
        ("measure", 1) => {
            assert_eq!(app.ws.as_ref().unwrap().snapshot.entries.len(), 5000);
            app.filter_focus = true;
            app.probe.step = 10;
            app.start(Op::Refresh);
        }
        ("measure", 3) if app.session.filter == "group-" => {
            assert!(app.stale);
            app.probe.key_ms = app.probe.elapsed();
            app.probe.step = 4;
        }
        ("measure", 5) if app.probe.first_row > 0 => {
            assert!(app.stale);
            app.probe.scroll_ms = app.probe.elapsed();
            app.probe.step = 6;
        }
        ("measure", 2..=5) if idle => {
            panic!("Input did not reach the list during scanning: {step}")
        }
        ("measure", 6) if idle => {
            assert!(app.writable());
            app.probe.step = 7;
            app.start(Op::Refresh);
        }
        ("measure", 7) if idle => {
            assert!(app.writable() && app.detail.is_some());
            assert_eq!(app.ws.as_ref().unwrap().snapshot.entries.len(), 5000);
            let range = app.ws.as_ref().unwrap().revisions.unwrap();
            assert_eq!((range.low, range.high), (0, 1));
            app.probe.started = Some(Instant::now());
            app.probe.step = 8;
        }
        ("measure", 8) if app.probe.started.unwrap().elapsed() >= Duration::from_millis(300) => {
            println!(
                "{}",
                serde_json::json!({"key_ms": app.probe.key_ms, "scroll_ms": app.probe.scroll_ms})
            );
            app.probe.step = 9;
        }
        (_, 9) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        _ => {}
    }
}
