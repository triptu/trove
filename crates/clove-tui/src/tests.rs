//! Snapshot tests of key screens (rendered to text with ratatui's TestBackend)
//! and behaviour tests that drive [`App`] with keys, clicks and worker messages.

use crate::app::{App, Effect, Exit};
use crate::modals::gc::GcView;
use crate::modals::remove::RemoveItem;
use crate::modals::rename::RenameItem;
use crate::modals::settings::{SettingsAction, SettingsView};
use crate::model::*;
use crate::panes::{self, Panes, SplitId};
use crate::theme;
use crate::ui;
use clove_core::config::RefreshPolicy;
use clove_core::doctor::{Check, Level};
use clove_core::settings::Layer;
use clove_core::{
    CloneInfo, Config, Event, Exec, GoldenMeta, GoldenStatus, RepoStatus, RepoSummary, Step, Timing,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::path::PathBuf;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

mod shots;

const NOW: u64 = 1_800_000_000;

fn t(step: &str, ms: f64) -> Timing {
    Timing {
        step: step.into(),
        ms,
    }
}

fn clone(name: &str, branch: Option<&str>, mounted: bool) -> CloneInfo {
    CloneInfo {
        name: name.into(),
        path: PathBuf::from(format!("/work/app.clove/{name}/app")),
        mounted,
        branch: branch.map(String::from),
        head: Some("9f8e7d6c5b4a".into()),
        dirty: mounted.then_some(false),
        ahead: mounted.then_some(0),
        behind: mounted.then_some(0),
        image_bytes: 3 * 1024 * 1024 * 1024,
        own_bytes: 14 * 1024 * 1024,
        created_at: NOW - 3 * 3600,
        golden_generation: 3,
        timings: vec![
            t("clone image", 6.0),
            t("mount", 612.0),
            t("fetch", 288.0),
            t("checkout", 141.0),
        ],
        total_ms: 1047.0,
        failed_steps: vec![],
        issue: None,
        removing_when_free: false,
        operation: None,
        status_pending: false,
        forked_from: None,
        checkpoints: 0,
        port_offset: None,
        id: None,
        group: None,
    }
}

fn clones() -> Vec<CloneInfo> {
    let mut a = clone("feat-login", Some("feat/login"), true);
    a.dirty = Some(true);
    a.ahead = Some(2);
    a.created_at = NOW - 300;
    a.timings.push(t("setup deps", 2140.0));
    let mut b = clone("fix-race", Some("fix/race"), true);
    b.ahead = Some(1);
    b.behind = Some(3);
    b.own_bytes = 230 * 1024 * 1024;
    let c = clone("spike-cache", Some("spike/cache"), false);
    let mut d = clone("pierre-onboarding-flow", Some("pierre/onboarding-flow-v2"), true);
    d.failed_steps = vec!["lint".into()];
    d.golden_generation = 2;
    d.created_at = NOW - 4 * 86_400;
    let mut e = clone("detached", None, true);
    e.branch = None;
    vec![a, b, c, d, e]
}

fn status(golden: bool, n: usize) -> RepoStatus {
    RepoStatus {
        name: "app".into(),
        root: "/work/app".into(),
        id: "app-1234".into(),
        state: "/state/repos/app-1234".into(),
        clone_root: "/work/app.clove".into(),
        base: "origin/main".into(),
        backend: None,
        golden: golden.then(|| GoldenStatus {
            meta: GoldenMeta {
                generation: 3,
                commit: "a1b2c3d4e5f60718293a".into(),
                base: "origin/main".into(),
                created_at: NOW - 7200,
                timings: vec![],
                steps: vec!["deps".into()],
                dirty: false,
                step_hashes: Default::default(),
                copied: vec![],
                failed_steps: vec![],
            },
            age_secs: 7200,
            behind: Some(4),
            image_bytes: 1288 * 1024 * 1024,
        }),
        clones: n,
        mounted: n.saturating_sub(1),
        steps: vec![],
        steps_detected: true,
        freshness: None,
        refresh: None,
        copy: vec![],
        trash: Default::default(),
    }
}

fn summary(clones: usize, generation: Option<u32>, stale: bool) -> RepoSummary {
    RepoSummary {
        clones,
        mounted: clones,
        generation,
        stale,
        refreshing: false,
        prunable: 0,
    }
}

fn repos() -> Vec<RepoTab> {
    [
        ("app", summary(5, Some(3), false)),
        ("mono", summary(2, Some(7), true)),
        ("web", summary(0, None, false)),
    ]
    .into_iter()
    .map(|(n, s)| RepoTab {
        name: n.to_string(),
        root: PathBuf::from(format!("/work/{n}")),
        summary: Some(s),
    })
    .collect()
}

fn config() -> Config {
    Config {
        base: "origin/main".into(),
        clone_root: "/work/app.clove".into(),
        golden: clove_core::config::Golden::Image,
        image_size: "300G".into(),
        fetch: true,
        fetch_interval: 300,
        spare: true,
        exec: Exec::Auto,
        env: Default::default(),
        steps: vec![Step {
            name: "deps".into(),
            warm: Some("pnpm install --frozen-lockfile".into()),
            setup: Some("pnpm install --prefer-offline".into()),
            watch: vec!["pnpm-lock.yaml".into()],
            ..Default::default()
        }],
        step_origins: vec![clove_core::config::StepOrigin::Detected],
        step_overlaps: vec![],
        steps_detected: true,
        nested_installs: 10,
        nested: Default::default(),
        copy: None,
        refresh: RefreshPolicy {
            auto: true,
            max_age_secs: 86_400,
            max_behind: 100,
        },
        prune: Default::default(),
        trash: Default::default(),
        update: Default::default(),
        sources: vec![],
    }
}

fn data(root: impl Into<PathBuf>, status: RepoStatus, clones: Vec<CloneInfo>) -> RepoData {
    let summary = summary(
        clones.len(),
        status.golden.as_ref().map(|g| g.meta.generation),
        false,
    );
    RepoData {
        root: root.into(),
        status,
        clones,
        worktrees: vec![],
        fields: clove_core::settings::resolve(&[None, None, None], &config()),
        config: config(),
        prs: Default::default(),
        summary,
        watch: vec![],
        history: vec![],
        trash: vec![],
        created: vec![],
        golden_builds: vec![],
        group_colors: Default::default(),
    }
}

fn app_with(golden: bool, clones: Vec<CloneInfo>) -> App {
    let mut app = App::new(repos(), 0);
    app.now_unix = NOW;
    app.now_ms = 10_000;
    app.poll.loaded_ms = Some(10_000);
    let n = clones.len();
    app.apply_data(data("/work/app", status(golden, n), clones));
    app
}

fn app() -> App {
    app_with(true, clones())
}

fn text(buf: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buf.area.height {
        let mut line = String::new();
        let mut skip = 0;
        for x in 0..buf.area.width {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let s = buf[(x, y)].symbol();
            skip = s.width().saturating_sub(1);
            line.push_str(s);
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Renders twice with animations settled in between, like a few real frames.
fn render(app: &mut App, w: u16, h: u16) -> (String, Buffer) {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| ui::draw(f, app)).unwrap();
    app.settle();
    term.draw(|f| ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    (text(&buf), buf)
}

fn key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    app.on_input(TermEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn typed(app: &mut App, s: &str) {
    for c in s.chars() {
        key(app, KeyCode::Char(c));
    }
}

fn click(app: &mut App, x: u16, y: u16) -> Vec<Effect> {
    app.on_input(TermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }))
}

fn find(screen: &str, needle: &str) -> (u16, u16) {
    for (y, l) in screen.lines().enumerate() {
        if let Some(i) = l.find(needle) {
            return (l[..i].width() as u16, y as u16);
        }
    }
    panic!("{needle:?} not on screen:\n{screen}");
}

fn refs() -> Vec<GitRef> {
    let r = |n: &str, kind| GitRef {
        name: n.into(),
        kind,
        date: 0,
        subject: String::new(),
    };
    vec![
        r("main", RefKind::Local),
        r("feat/login", RefKind::Local),
        r("origin/main", RefKind::Remote),
        r("origin/feat/search", RefKind::Remote),
        r("origin/feat/settings-page", RefKind::Remote),
        r("origin/fix/race", RefKind::Remote),
        r("v1.4.0", RefKind::Tag),
    ]
}

/// What core would offer from refs(): no base (main), nothing checked out in
/// a clone (feat/login, fix/race).
fn candidates() -> Vec<clove_core::BranchCandidate> {
    ["feat/search", "feat/settings-page"]
        .into_iter()
        .map(|n| clove_core::BranchCandidate {
            name: n.into(),
            remote: true,
        })
        .collect()
}

#[test]
fn branch_suggestions_wait_for_typing_and_skip_taken_branches() {
    let mut app = app();
    key(&mut app, KeyCode::Char('n'));
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: refs(),
        candidates: candidates(),
    });
    let Some(Modal::New(f)) = app.modal.clone() else {
        panic!()
    };
    assert!(app.suggestions(&f).is_empty(), "empty field: no list");
    typed(&mut app, "f");
    let Some(Modal::New(f)) = app.modal.clone() else {
        panic!()
    };
    let s = app.suggestions(&f);
    assert_eq!(
        s,
        vec!["feat/search", "feat/settings-page"],
        "fix/race is checked out in a clone"
    );
}

// ---- snapshots ---------------------------------------------------------

#[test]
fn main_screen() {
    let mut app = app();
    key(&mut app, KeyCode::Down);
    let (s, buf) = render(&mut app, 120, 24);
    insta::assert_snapshot!(s);
    // The selected row is filled with the accent.
    let (x, y) = find(&s, "● fix-race");
    assert_eq!(buf[(x + 2, y)].bg, theme::BOTTLE);
    let (x, y) = find(&s, "● feat-login");
    assert_eq!(buf[(x + 2, y)].bg, ratatui::style::Color::Reset);
}

#[test]
fn pr_attention_marks_the_row_and_the_detail() {
    use clove_core::{Attention, MergeCheck, Pr, PrState, Reason, Verdict};
    let mut app = App::new(repos(), 0);
    app.now_unix = NOW;
    app.now_ms = 10_000;
    app.poll.loaded_ms = Some(10_000);
    let cl = clones();
    let mut d = data("/work/app", status(true, cl.len()), cl);
    let check = |clone: &str, n: u32, reasons: Vec<Reason>| MergeCheck {
        clone: clone.into(),
        branch: None,
        head: None,
        pr: Some(Pr {
            number: n,
            state: PrState::Open,
            head_oid: "abc".into(),
            title: "Faster login".into(),
            url: String::new(),
            attention: Attention::new(reasons),
        }),
        verdict: Verdict::Keep,
        reason: format!("PR #{n} open"),
        own_bytes: 0,
    };
    d.prs.insert(
        "feat-login".into(),
        check(
            "feat-login",
            42,
            vec![
                Reason::ChecksFailing {
                    jobs: vec!["rust-linux".into()],
                },
                Reason::ChangesRequested,
            ],
        ),
    );
    d.prs.insert("fix-race".into(), check("fix-race", 43, vec![]));
    app.apply_data(d);
    let (s, buf) = render(&mut app, 160, 26);
    insta::assert_snapshot!(s);
    let (x, y) = find(&s, "#42 · CI failing in rust-linux");
    assert_eq!(buf[(x, y)].fg, theme::RED);
    assert!(s.contains("#43"), "a green PR keeps its plain number");
    // Off the selected row, the marker is red too.
    key(&mut app, KeyCode::Down);
    let (s, buf) = render(&mut app, 160, 26);
    let (x, y) = find(&s, "#42!");
    assert_eq!(buf[(x, y)].fg, theme::RED);
}

#[test]
fn wide_screen_has_sidebar_and_detail() {
    let mut app = app();
    app.service = Some(true);
    let (s, _) = render(&mut app, 160, 26);
    insta::assert_snapshot!(s);
}

#[test]
fn sidebar_switches_repo_and_opens_tools() {
    let mut app = app();
    let (s, _) = render(&mut app, 140, 26);
    let (x, y) = find(&s, "mono");
    let fx = click(&mut app, x, y);
    assert_eq!(app.repo().unwrap().name, "mono");
    assert_eq!(fx, vec![Effect::Load]);
    let (s, _) = render(&mut app, 140, 26);
    let (x, y) = find(&s, "s settings");
    click(&mut app, x, y);
    assert!(app.modal.is_none(), "settings wait until the repo has loaded");
}

#[test]
fn settings_view() {
    let mut app = app();
    key(&mut app, KeyCode::Char('s'));
    assert!(matches!(app.modal, Some(Modal::Settings(_))));
    let (s, _) = render(&mut app, 120, 60);
    for want in [
        "CONFIG FILES",
        "all repos",
        "you, this repo",
        "origin/main",
        "STEPS · DETECTED FROM THE REPO",
        "pnpm install --frozen-lockfile",
        "pnpm-lock.yaml",
        "FRESHNESS",
        "THIS MACHINE",
        "service",
    ] {
        assert!(s.contains(want), "{want:?} missing:\n{s}");
    }
    // e edits your personal file for this repo
    let fx = key(&mut app, KeyCode::Char('e'));
    assert!(
        matches!(&fx[..], [Effect::EditConfig(p)] if p.ends_with("repos/app.toml")),
        "{fx:?}"
    );
    // S turns the service on when it is off
    app.service = Some(false);
    let fx = key(&mut app, KeyCode::Char('S'));
    assert!(matches!(&fx[..], [Effect::Spawn { root: Some(_), .. }]));
    assert!(matches!(
        app.jobs.last().unwrap().task,
        Task::Service { install: true }
    ));
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

#[test]
fn cleanup_view() {
    use clove_core::{MergeCheck, Pr, PrState, Verdict};
    let m = |clone: &str, verdict, reason: &str, pr: Option<u32>| MergeCheck {
        clone: clone.into(),
        branch: Some(clone.into()),
        head: Some("9f8e7d6c5b".into()),
        pr: pr.map(|n| Pr {
            number: n,
            state: PrState::Merged,
            head_oid: "9f8e7d6c5b".into(),
            title: String::new(),
            url: String::new(),
            attention: None,
        }),
        verdict,
        reason: reason.into(),
        own_bytes: 14 * 1024 * 1024,
    };
    let mut app = app();
    app.modal = Some(Modal::Gc(GcView {
        result: Some(Cleanup {
            leftovers: vec!["unregistered clone image /state/clones/old".into()],
            checks: vec![
                m("feat-login", Verdict::Prune, "PR #3672 merged", Some(3672)),
                m(
                    "fix-race",
                    Verdict::Review,
                    "PR #3690 merged, but 2 commits after it",
                    Some(3690),
                ),
                m("spike-cache", Verdict::Keep, "no PR", None),
            ],
            warning: None,
            ..Default::default()
        }),
        ..Default::default()
    }));
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);
    let fx = key(&mut app, KeyCode::Char('a'));
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
    assert!(matches!(app.jobs.last().unwrap().task, Task::Gc { apply: true }));
}

#[test]
fn deinit_checks_the_clones_then_needs_force_for_work() {
    use clove_core::{DeinitClone, DeinitPlan};
    let mut app = app();
    let fx = key(&mut app, KeyCode::Char('-'));
    let Some(Effect::Spawn { id, .. }) = fx.first() else {
        panic!("{fx:?}")
    };
    let id = *id;
    assert!(matches!(app.jobs.last().unwrap().task, Task::DeinitPlan));
    assert_hints_bound(&app, "deinit checking");
    let (s, _) = render(&mut app, 120, 32);
    assert!(s.contains("checking the clones"), "{s}");
    // Not before the plan is in.
    assert!(key(&mut app, KeyCode::Enter).is_empty());

    let c = |name: &str, dirty, unpushed, users: &[&str]| DeinitClone {
        name: name.into(),
        branch: Some(name.into()),
        dirty: Some(dirty),
        unpushed: Some(unpushed),
        users: users.iter().map(|u| u.to_string()).collect(),
    };
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::DeinitPlan(Box::new(DeinitPlan {
            repo: "app".into(),
            root: "/work/app".into(),
            clones: vec![
                c("feat-login", true, 0, &[]),
                c("fix-race", false, 2, &["zsh (pid 4)"]),
                c("spike", false, 0, &[]),
            ],
            trash: 1,
            bytes: 3 << 30,
        }))),
    ));
    assert_hints_bound(&app, "deinit planned");
    let (s, _) = render(&mut app, 120, 32);
    for want in [
        "remove from clove: app",
        "Deletes 3 clones, 1 in the trash, the golden image, freeing",
        "feat-login  uncommitted changes",
        "fix-race    2 unpushed commits; in use by zsh (pid 4)",
        "[ ] force",
    ] {
        assert!(s.contains(want), "{want:?} missing:\n{s}");
    }
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty(), "{fx:?}");
    assert!(app.toasts.last().unwrap().text.contains("tick force"));
    key(&mut app, KeyCode::Char(' '));
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(fx.first(), Some(Effect::Spawn { .. })), "{fx:?}");
    assert!(matches!(
        app.jobs.last().unwrap().task,
        Task::Deinit { force: true }
    ));
    assert!(app.modal.is_none());
}

#[test]
fn narrow_screen() {
    let mut app = app();
    let (s, _) = render(&mut app, 80, 20);
    insta::assert_snapshot!(s);
}

#[test]
fn stacked_detail() {
    let mut app = app();
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    let (s, _) = render(&mut app, 96, 32);
    insta::assert_snapshot!(s);
}

#[test]
fn close_dialog_lists_what_it_does_and_needs_force_when_dirty() {
    let mut app = app();
    key(&mut app, KeyCode::Char('C'));
    assert!(matches!(app.modal, Some(Modal::Close(_))));
    assert_hints_bound(&app, "close");
    let (s, _) = render(&mut app, 120, 32);
    for want in [
        "close feat-login",
        "1. close its PR on GitHub, if it has one open",
        "2. move feat-login to the trash",
        "3. delete branch feat/login, and origin/feat/login",
        "[ ] keep the remote branch",
        "[ ] force: even with uncommitted changes",
        "close PR & remove",
    ] {
        assert!(s.contains(want), "{want:?} missing:\n{s}");
    }
    // Dirty and not forced: it refuses and stays open.
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty(), "{fx:?}");
    assert!(matches!(app.modal, Some(Modal::Close(_))));
    assert!(app.toasts.last().unwrap().text.contains("uncommitted changes"));
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(fx.first(), Some(Effect::Spawn { .. })), "{fx:?}");
    assert!(app.modal.is_none());
}

#[test]
fn remove_dialog() {
    let mut app = app();
    key(&mut app, KeyCode::Char('d'));
    // "also delete branch" is ticked from the start.
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!(s);
}

#[test]
fn forcing_a_dirty_clone_sends_its_changes_to_the_trash() {
    let mut app = self::app();
    for d in app.data.values_mut() {
        d.config.trash.keep_secs = 2 * 86_400;
    }
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 28);
    assert!(s.contains("they go to the trash with the"), "{s}");
    assert!(s.contains("(restorable for 2d)"), "{s}");
    assert!(!s.contains("discard"), "{s}");
    // Off, the trash keeps nothing: the dialog says they're gone for good.
    let mut app = self::app();
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 28);
    assert!(
        s.contains("deleted with the clone,") && s.contains("for good"),
        "{s}"
    );
    assert!(s.contains("discard & remove"), "{s}");
}

#[test]
fn new_clone_form() {
    let mut app = app();
    let fx = key(&mut app, KeyCode::Char('n'));
    assert_eq!(fx, vec![Effect::LoadRefs]);
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: refs(),
        candidates: candidates(),
    });
    typed(&mut app, "feat/se");
    key(&mut app, KeyCode::Down);
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!(s);
}

fn refresh_job(app: &mut App) -> u64 {
    let fx = key(app, KeyCode::Char('r'));
    let Some(Effect::Spawn { id, .. }) = fx.first() else {
        panic!("{fx:?}")
    };
    let id = *id;
    let ev = |e| Msg::Event(id, e);
    app.on_msg(ev(Event::Start { step: "fetch".into() }));
    app.on_msg(ev(Event::Done {
        step: "fetch".into(),
        took: Duration::from_millis(412),
    }));
    for (s, ms) in [("clone image", 7), ("mount", 640), ("checkout", 233)] {
        app.on_msg(ev(Event::Start { step: s.into() }));
        app.on_msg(ev(Event::Done {
            step: s.into(),
            took: Duration::from_millis(ms),
        }));
    }
    app.on_msg(ev(Event::Start {
        step: "warm deps".into(),
    }));
    for i in 0..40 {
        app.on_msg(ev(Event::Output {
            step: "warm deps".into(),
            line: format!(
                "\x1b[32mProgress\x1b[0m: resolved {} reused {}, downloaded 0",
                i * 37,
                i * 35
            ),
        }));
    }
    app.now_ms += 4200;
    id
}

#[test]
fn refresh_progress() {
    let mut app = app();
    refresh_job(&mut app);
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);
}

#[test]
fn a_background_refresh_shows_in_the_header_and_x_cancels_it() {
    let mut app = app();
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(fx.is_empty());
    assert!(app.toasts.iter().any(|t| t.text == "no refresh running"));

    app.now_unix = NOW;
    for d in app.data.values_mut() {
        d.status.refresh = Some(background(vec![]));
    }
    let (s, _) = render(&mut app, 120, 30);
    assert!(
        s.contains("refreshing in the background · warm generate · 42s · l to watch · x cancels"),
        "{s}"
    );
    assert!(s.contains("cancel refresh"), "the footer offers it: {s}");
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(
        matches!(fx.as_slice(), [Effect::CancelRefresh { root }] if root == &PathBuf::from("/work/app")),
        "{fx:?}"
    );
}

fn background(steps: Vec<clove_core::RefreshStep>) -> clove_core::RefreshProgress {
    clove_core::RefreshProgress {
        pid: 4821,
        command: "clove refresh --all-repos --if-stale --prs".into(),
        since: Some(NOW - 74),
        step: Some("warm generate".into()),
        step_since: Some(NOW - 42),
        cancelling: false,
        steps,
    }
}

fn bg_step(
    name: &str,
    state: clove_core::RefreshStepState,
    f: impl FnOnce(&mut clove_core::RefreshStep),
) -> clove_core::RefreshStep {
    let mut s = clove_core::RefreshStep {
        name: name.into(),
        state,
        started_at: None,
        ms: None,
        since_gen: None,
        detail: None,
    };
    f(&mut s);
    s
}

#[test]
fn a_background_refresh_shows_its_steps_live() {
    use clove_core::RefreshStepState as S;
    let mut app = app();
    app.now_unix = NOW;
    let steps = vec![
        bg_step("clone golden", S::Done, |s| s.ms = Some(1200.0)),
        bg_step("mount", S::Done, |s| s.ms = Some(90.0)),
        bg_step("fetch", S::Done, |s| s.ms = Some(2100.0)),
        bg_step("checkout", S::Done, |s| s.ms = Some(800.0)),
        bg_step("warm pnpm", S::Unchanged, |s| s.since_gen = Some(41)),
        bg_step("warm generate", S::Running, |s| s.started_at = Some(NOW - 42)),
        bg_step("index", S::Pending, |_| {}),
        bg_step("unmount", S::Pending, |_| {}),
    ];
    for d in app.data.values_mut() {
        d.status.refresh = Some(background(steps.clone()));
    }
    app.refresh_log = vec![
        "app: `clove refresh --all-repos --if-stale --prs` (pid 4821)".into(),
        "  ✓ checkout                    800ms".into(),
        "  · warm pnpm                 unchanged since gen 41".into(),
        "    │ generating client".into(),
        "    │ wrote 412 files".into(),
    ];
    let (s, _) = render(&mut app, 120, 30);
    assert!(
        s.contains("refreshing in the background · 6/8 · warm generate · 42s"),
        "{s}"
    );
    assert!(app.needs_refresh_poll(), "polls while a background refresh runs");

    key(&mut app, KeyCode::Char('l'));
    assert!(matches!(app.modal, Some(Modal::Background)));
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(
        matches!(fx.as_slice(), [Effect::CancelRefresh { root }] if root == &PathBuf::from("/work/app")),
        "{fx:?}"
    );

    // It ends: the view closes, a reload follows, and a toast says how.
    app.poll.loaded_ms = Some(app.now_ms);
    let root = PathBuf::from("/work/app");
    let ended = clove_core::RefreshRun {
        pid: 4821,
        since: NOW - 74,
        steps: vec![],
        outcome: Some(clove_core::RefreshOutcome::Done),
        ended_at: Some(NOW),
        error: None,
    };
    app.on_msg(Msg::Refresh {
        root,
        progress: None,
        log: vec![],
        ended: Some(ended),
    });
    assert!(app.modal.is_none());
    assert_eq!(app.poll.loaded_ms, None);
    assert!(
        app.toasts
            .iter()
            .any(|t| t.text == "the background refresh finished")
    );
    assert!(!app.needs_refresh_poll());
}

#[test]
fn x_in_a_refresh_job_cancels_it() {
    let mut app = app();
    let id = refresh_job(&mut app);
    app.modal = Some(Modal::Job(id));
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(
        matches!(fx.as_slice(), [Effect::CancelRefresh { root }] if root == &PathBuf::from("/work/app")),
        "{fx:?}"
    );
}

#[test]
fn refresh_finished() {
    let mut app = app();
    let id = refresh_job(&mut app);
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Golden(GoldenMeta {
            generation: 4,
            commit: "0badc0ffee1234".into(),
            base: "origin/main".into(),
            created_at: NOW,
            timings: vec![],
            steps: vec![],
            dirty: false,
            step_hashes: Default::default(),
            copied: vec![],
            failed_steps: vec![],
        })),
    ));
    let (s, _) = render(&mut app, 100, 26);
    insta::assert_snapshot!(s);
}

#[test]
fn a_golden_built_without_a_nested_project_says_so() {
    let mut app = app();
    let id = refresh_job(&mut app);
    let failed = GoldenMeta {
        generation: 4,
        commit: "0badc0ffee1234".into(),
        base: "origin/main".into(),
        created_at: NOW,
        timings: vec![],
        steps: vec![],
        dirty: false,
        step_hashes: Default::default(),
        copied: vec![],
        failed_steps: vec!["pnpm-web".into()],
    };
    app.on_msg(Msg::Done(id, Ok(Outcome::Golden(failed.clone()))));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("built without pnpm-web"), "{s}");

    let mut st = status(true, 0);
    st.golden.as_mut().unwrap().meta = failed;
    let mut fresh = self::app();
    fresh.apply_data(data("/work/app", st, vec![]));
    let (s, _) = render(&mut fresh, 120, 30);
    assert!(s.contains("1 warm failed"), "{s}");
}

#[test]
fn quick_clone_without_output() {
    // A clone whose steps print nothing: just the step list, no empty
    // output panel; a skipped step keeps its full name.
    let mut app = app();
    app.modal = None;
    let id = match app.spawn(Task::New(Default::default()), After::Nothing).first() {
        Some(Effect::Spawn { id, .. }) => *id,
        fx => panic!("{fx:?}"),
    };
    let ev = |e| Msg::Event(id, e);
    for (s, ms) in [("clone image", 0), ("mount", 646)] {
        app.on_msg(ev(Event::Start { step: s.into() }));
        app.on_msg(ev(Event::Done {
            step: s.into(),
            took: Duration::from_millis(ms),
        }));
    }
    app.on_msg(ev(Event::Skip {
        step: "fetch".into(),
        reason: "fetched 3m ago (--fetch to force)".into(),
    }));
    app.on_msg(ev(Event::Skip {
        step: "setup pnpm".into(),
        reason: "unchanged since golden".into(),
    }));
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Clone(clone("pierre-test", Some("pierre/test"), true))),
    ));
    let (s, _) = render(&mut app, 120, 24);
    insta::assert_snapshot!(s);
    assert!(!s.contains("output"), "no empty output panel:\n{s}");
    assert!(
        s.contains("– fetch ") && s.contains("fetched 3m ago (--fetch to force)"),
        "skipped step keeps its name:\n{s}"
    );
}

#[test]
fn removing_the_clone_you_are_in_leaves_it_first() {
    // Started from inside feat-login: the shell holds its volume, so the TUI
    // quits, moves the shell to the main checkout and removes it from there.
    let mut inside = app();
    inside.start_dir = "/work/app.clove/feat-login/app/src".into();
    inside.integrated = true;
    assert_eq!(inside.selected_clone().unwrap().name, "feat-login");
    key(&mut inside, KeyCode::Char('d'));
    assert!(matches!(&inside.modal, Some(Modal::Remove(f)) if f.inside));
    let (s, _) = render(&mut inside, 120, 30);
    assert!(s.contains("you're in this clone"), "{s}");
    key(&mut inside, KeyCode::Up);
    key(&mut inside, KeyCode::Up);
    key(&mut inside, KeyCode::Char(' '));
    let fx = key(&mut inside, KeyCode::Char('y'));
    assert!(fx.is_empty(), "nothing runs in the TUI: {fx:?}");
    match &inside.exit {
        Some(Exit::CdThen(root, args)) => {
            assert_eq!(root, &PathBuf::from("/work/app"));
            assert_eq!(args.join(" "), "rm --keep-branch --force feat-login");
        }
        e => panic!("{e:?}"),
    }

    // Without the shell integration it can't move the shell: it says so.
    let mut other = app();
    other.start_dir = "/work/app.clove/feat-login/app".into();
    key(&mut other, KeyCode::Char('d'));
    key(&mut other, KeyCode::Char('y'));
    assert!(other.exit.is_none());
    assert!(other.toasts.iter().any(|t| t.text.contains("inside this clone")));

    // Another clone is removed in place as before.
    let mut elsewhere = app();
    elsewhere.start_dir = "/work/app".into();
    key(&mut elsewhere, KeyCode::Char('d'));
    let fx = key(&mut elsewhere, KeyCode::Char('y'));
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
}

fn on_field(app: &mut App, key_name: &str) {
    let i = clove_core::settings::FIELDS
        .iter()
        .position(|f| f.key == key_name)
        .unwrap();
    let at = app
        .settings_actions()
        .iter()
        .position(|a| *a == SettingsAction::Field(i))
        .unwrap();
    if let Some(Modal::Settings(v)) = &mut app.modal {
        v.cursor = at;
    }
}

fn writes(fx: &[Effect]) -> Vec<(String, Layer, Option<String>)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::SetConfig(w) => Some((w.key.to_string(), w.layer, w.value.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn settings_show_where_steps_come_from_and_what_was_left_out() {
    use clove_core::config::StepOrigin;
    use clove_core::detect::NestedNote;
    let mut app = app();
    for d in app.data.values_mut() {
        d.config.step_origins = vec![StepOrigin::Overrides];
        d.config.step_overlaps = vec![clove_core::config::StepOverlap {
            step: "web".into(),
            detected: "pnpm-web".into(),
            dir: "web".into(),
        }];
        d.config.nested.notes = vec![NestedNote {
            warn: true,
            what: "go: 3 nested projects, more than nested_installs (2), so none get installed".into(),
            dirs: vec!["svc/a".into(), "svc/b".into(), "svc/c".into()],
        }];
    }
    key(&mut app, KeyCode::Char('s'));
    let (s, _) = render(&mut app, 120, 80);
    for want in [
        "deps  overrides",
        "! web runs in web like the detected pnpm-web",
        "! go: 3 nested projects",
        "svc/c",
    ] {
        assert!(s.contains(want), "{want:?} missing:\n{s}");
    }
}

#[test]
fn settings_toggle_edit_and_reset() {
    let mut app = app();
    key(&mut app, KeyCode::Char('s'));
    // A toggle writes the flipped value to your file, then reloads.
    on_field(&mut app, "fetch");
    let fx = key(&mut app, KeyCode::Enter);
    assert_eq!(writes(&fx), [("fetch".into(), Layer::You, Some("false".into()))]);
    assert!(fx.contains(&Effect::Load));
    match &fx[0] {
        Effect::SetConfig(w) => assert!(w.path.ends_with("repos/app.toml"), "{:?}", w.path),
        e => panic!("{e:?}"),
    }

    // ← moves the target to team; typing edits a value, Enter saves it there.
    key(&mut app, KeyCode::Left);
    on_field(&mut app, "refresh.max_age");
    key(&mut app, KeyCode::Enter);
    let (s, _) = render(&mut app, 120, 60);
    assert!(s.contains("→ team"), "editor shows where it saves:\n{s}");
    assert!(s.contains("⏎ save"), "{s}");
    for _ in 0..3 {
        key(&mut app, KeyCode::Backspace);
    }
    for c in "2d".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    let fx = key(&mut app, KeyCode::Enter);
    assert_eq!(
        writes(&fx),
        [("refresh.max_age".into(), Layer::Team, Some("2d".into()))]
    );
    match &fx[0] {
        Effect::SetConfig(w) => assert!(w.path.ends_with("app/.clove.toml"), "{:?}", w.path),
        e => panic!("{e:?}"),
    }

    // A bad value stays in the editor with an error toast, and Esc drops it.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('x'));
    let fx = key(&mut app, KeyCode::Enter);
    assert!(writes(&fx).is_empty());
    assert!(
        app.toasts.iter().any(|t| t.text.contains("bad duration")),
        "{:?}",
        app.toasts
    );
    key(&mut app, KeyCode::Esc);
    assert!(matches!(&app.modal, Some(Modal::Settings(v)) if v.editing.is_none()));

    // A choice cycles with arrows.
    on_field(&mut app, "exec");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Right);
    let fx = key(&mut app, KeyCode::Enter);
    assert_eq!(writes(&fx), [("exec".into(), Layer::Team, Some("direnv".into()))]);

    // x resets only what the target file sets.
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(writes(&fx).is_empty(), "nothing set in team yet");
    assert!(app.toasts.iter().any(|t| t.text.contains("isn't set in team")));
    if let Some(d) = app.data.values_mut().next() {
        let i = d.fields.iter().position(|f| f.field.key == "exec").unwrap();
        d.fields[i].layers[1] = Some("mise".into());
    }
    let fx = key(&mut app, KeyCode::Char('x'));
    assert_eq!(writes(&fx), [("exec".into(), Layer::Team, None)]);
}

#[test]
fn settings_mouse_picks_the_target_file() {
    let mut app = app();
    key(&mut app, KeyCode::Char('s'));
    let (s, _) = render(&mut app, 120, 60);
    let line = s.lines().find(|l| l.contains("save edits to")).unwrap();
    let y = s.lines().position(|l| l.contains("save edits to")).unwrap() as u16;
    let x = line.find(" team ").unwrap();
    let x = UnicodeWidthStr::width(&line[..x]) as u16 + 2;
    click(&mut app, x, y);
    assert!(matches!(&app.modal, Some(Modal::Settings(v)) if v.target == Layer::Team));
    // Clicking a setting focuses it; Enter then edits it.
    let (s, _) = render(&mut app, 120, 60);
    let (x, y) = find(&s, "image size");
    click(&mut app, x, y);
    key(&mut app, KeyCode::Enter);
    assert!(matches!(&app.modal, Some(Modal::Settings(v)) if v.editing.is_some()));
}

#[test]
fn dialogs_use_arrows_and_enter() {
    // Settings: a cursor over the actionable rows; Enter acts on it.
    let mut st = app();
    st.service = Some(false);
    key(&mut st, KeyCode::Char('s'));
    let (s, _) = render(&mut st, 120, 60);
    assert!(
        s.contains("› all repos"),
        "cursor starts on the first config file:\n{s}"
    );
    key(&mut st, KeyCode::Down);
    key(&mut st, KeyCode::Down);
    let fx = key(&mut st, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::EditConfig(p)] if p.ends_with("repos/app.toml")),
        "{fx:?}"
    );
    for _ in 0..=clove_core::settings::FIELDS.len() {
        key(&mut st, KeyCode::Down);
    }
    let fx = key(&mut st, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::Spawn { .. }]),
        "service row toggles: {fx:?}"
    );
    assert!(matches!(
        st.jobs.last().unwrap().task,
        Task::Service { install: true }
    ));

    // Cleanup: Enter on the focused button; arrows move to close.
    let mut gc = app();
    gc.modal = Some(Modal::Gc(GcView {
        result: Some(Cleanup {
            leftovers: vec!["remove old golden gen-2".into()],
            ..Default::default()
        }),
        ..Default::default()
    }));
    key(&mut gc, KeyCode::Right);
    key(&mut gc, KeyCode::Enter);
    assert!(gc.modal.is_none(), "close had focus");
    gc.modal = Some(Modal::Gc(GcView {
        result: Some(Cleanup {
            leftovers: vec!["remove old golden gen-2".into()],
            ..Default::default()
        }),
        ..Default::default()
    }));
    let fx = key(&mut gc, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
    assert!(matches!(gc.jobs.last().unwrap().task, Task::Gc { apply: true }));
}

#[test]
fn toasts_sit_bottom_right() {
    let mut app = app();
    app.toast(ToastKind::Ok, "first");
    app.toast(ToastKind::Err, "second, newest");
    let (s, _) = render(&mut app, 120, 24);
    let (x1, y1) = find(&s, "first");
    let (x2, y2) = find(&s, "second, newest");
    assert!(y2 > y1, "newest at the bottom:\n{s}");
    assert!(y2 >= 18, "near the bottom of the screen:\n{s}");
    assert!(x1 > 80 && x2 > 80, "on the right:\n{s}");
}

#[test]
fn hover_highlights_what_a_click_would_do() {
    use ratatui::style::Modifier;
    let mut hov = app();
    let (s, _) = render(&mut hov, 120, 24);
    let moved = |a: &mut App, x: u16, y: u16| {
        a.on_input(TermEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }))
    };
    // A footer hint.
    let (x, y) = find(&s, "n new");
    moved(&mut hov, x, y);
    let (_, buf) = render(&mut hov, 120, 24);
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(x + 2, y)].fg, crate::theme::SAGE);
    assert_eq!(hov.drawn.pointer, Pointer::Hand, "hand pointer over a hint");
    // A clone row.
    let (x, y) = find(&s, "fix-race");
    moved(&mut hov, x, y);
    let (_, buf) = render(&mut hov, 120, 24);
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    // Empty space: nothing, plain pointer.
    moved(&mut hov, 60, 20);
    let (_, buf) = render(&mut hov, 120, 24);
    assert!(!buf[(60, 20)].modifier.contains(Modifier::BOLD));
    assert_eq!(hov.drawn.pointer, Pointer::Default);
    // Behind an open modal: a click closes it, but hover highlights nothing.
    key(&mut hov, KeyCode::Char('s'));
    moved(&mut hov, 2, 2);
    let (_, buf) = render(&mut hov, 120, 24);
    assert_ne!(buf[(2, 2)].fg, crate::theme::SAGE);
    assert_eq!(hov.drawn.pointer, Pointer::Default, "no hand over the backdrop");
    click(&mut hov, 2, 2);
    assert!(hov.modal.is_none(), "a click outside still closes it");
}

#[test]
fn help_overlay() {
    let mut app = app();
    key(&mut app, KeyCode::Char('?'));
    let (s, _) = render(&mut app, 100, 32);
    insta::assert_snapshot!(s);
}

#[test]
fn no_golden() {
    let mut app = app_with(false, vec![]);
    let (s, _) = render(&mut app, 100, 20);
    insta::assert_snapshot!(s);
}

#[test]
fn doctor_view() {
    let mut app = app();
    key(&mut app, KeyCode::Char('D'));
    let id = app.jobs.last().unwrap().id;
    let c = |name: &str, level, detail: &str, fix: Option<&str>| Check {
        name: name.into(),
        level,
        detail: detail.into(),
        fix: fix.map(String::from),
    };
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Doctor(vec![
            c("disk images", Level::Ok, "ASIF via diskutil (macOS 26+)", None),
            c("state volume", Level::Ok, "~/.clove is on APFS", None),
            c("git", Level::Ok, "2.50.1", None),
            c("steps", Level::Ok, "deps (detected)", None),
            c(
                "pnpm store",
                Level::Warn,
                "clove steps pin the store, but a plain `pnpm add` in a clone would start an empty store on the clone's volume",
                Some("pnpm config set store-dir ~/Library/pnpm/store --global"),
            ),
            c("golden", Level::Ok, "gen 3 at a1b2c3d4e5 (4 commits behind origin/main)", None),
        ])),
    ));
    let (s, _) = render(&mut app, 110, 26);
    insta::assert_snapshot!(s);
}

#[test]
fn too_small() {
    let mut app = app();
    let (s, _) = render(&mut app, 40, 10);
    assert!(s.contains("needs 60×14"), "{s}");
}

#[test]
fn never_panics_at_any_size() {
    for w in [1, 20, 59, 60, 61, 79, 100, 140, 300] {
        for h in [1, 5, 13, 14, 15, 24, 60] {
            for setup in 0..6 {
                let mut app = app();
                match setup {
                    1 => {
                        key(&mut app, KeyCode::Char('d'));
                    }
                    2 => {
                        key(&mut app, KeyCode::Char('n'));
                        app.on_msg(Msg::Refs {
                            root: "/work/app".into(),
                            refs: refs(),
                            candidates: candidates(),
                        });
                        typed(&mut app, "f");
                    }
                    3 => {
                        refresh_job(&mut app);
                    }
                    4 => {
                        key(&mut app, KeyCode::Char('?'));
                    }
                    5 => app.toast(ToastKind::Err, "x ".repeat(200)),
                    _ => {}
                }
                render(&mut app, w, h);
            }
        }
    }
}

// ---- behaviour ---------------------------------------------------------

#[test]
fn creates_a_clone_and_selects_it() {
    let mut app = app();
    key(&mut app, KeyCode::Char('n'));
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: refs(),
        candidates: candidates(),
    });
    typed(&mut app, "feat/sea");
    // Tab completes to the only match, Enter creates.
    key(&mut app, KeyCode::Tab);
    match &app.modal {
        Some(Modal::New(f)) => assert_eq!(f.branch.text, "feat/search"),
        m => panic!("{m:?}"),
    }
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, root }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert_eq!(root.as_deref(), Some(std::path::Path::new("/work/app")));
    let job = app.job(id).unwrap();
    match &job.task {
        Task::New(o) => {
            assert_eq!(o.branch.as_deref(), Some("feat/search"));
            assert_eq!(o.base.as_deref(), Some("origin/main"));
        }
        t => panic!("{t:?}"),
    }
    assert!(matches!(app.modal, Some(Modal::Job(j)) if j == id));

    let mut info = clone("feat-search", Some("feat/search"), true);
    info.created_at = NOW;
    let fx = app.on_msg(Msg::Done(id, Ok(Outcome::Clone(info.clone()))));
    assert_eq!(fx, vec![Effect::Load]);
    // The progress view is open and says it; no toast on top of it.
    assert!(app.toasts.is_empty());
    assert!(matches!(&app.job(id).unwrap().result, Some(Ok(s)) if s.starts_with("feat-search ready")));
    let mut list = clones();
    list.push(info);
    app.apply_data(data("/work/app", status(true, list.len()), list));
    assert_eq!(app.selected_clone().unwrap().name, "feat-search");
    // Enter closes the finished job view; a second Enter on the list cds.
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none() && app.exit.is_none());
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.exit, Some(Exit::Cd("/work/app.clove/feat-search/app".into())));
}

#[test]
fn new_refuses_existing_clone_name() {
    let mut app = app();
    key(&mut app, KeyCode::Char('n'));
    typed(&mut app, "fix/race");
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty());
    assert!(matches!(app.modal, Some(Modal::New(_))));
    assert!(app.toasts.iter().any(|t| t.text.contains("already exists")));
}

#[test]
fn teardown_shows_in_details_and_can_be_skipped_on_remove() {
    let mut cs = clones();
    cs[0].port_offset = Some(30);
    cs[0].id = Some("3fa2c91b".into());
    let mut st = status(true, cs.len());
    st.steps = vec![Step {
        name: "services".into(),
        teardown: Some("docker compose down -v".into()),
        ..Default::default()
    }];
    let mut app = App::new(repos(), 0);
    app.now_unix = NOW;
    app.now_ms = 10_000;
    app.poll.loaded_ms = Some(10_000);
    app.apply_data(data("/work/app", st, cs));
    let (s, _) = render(&mut app, 160, 30);
    assert!(s.contains("ports   +30 · CLOVE_PORT_OFFSET"), "{s}");
    assert!(s.contains("id      3fa2c91b · CLOVE_ID"), "{s}");

    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("run teardown first: services"), "{s}");
    let Some(Modal::Remove(f)) = &mut app.modal else {
        panic!()
    };
    assert!(f.run_teardown);
    f.focus = f.items().iter().position(|i| *i == RemoveItem::Teardown).unwrap();
    key(&mut app, KeyCode::Char(' '));
    let fx = key(&mut app, KeyCode::Char('y'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::Remove { opts, .. } if opts.teardown == clove_core::Teardown::Skip
    ));
}

#[test]
fn remove_dirty_defaults_to_force() {
    let mut app = app();
    key(&mut app, KeyCode::Char('d'));
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!()
    };
    assert!(f.force, "dirty clone needs force to be removable");
    assert!(f.delete_branch, "the branch goes by default");
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    match &app.job(id).unwrap().task {
        Task::Remove { name, opts } => {
            assert_eq!(name, "feat-login");
            assert!(opts.force && opts.delete_branch);
        }
        t => panic!("{t:?}"),
    }
    // The row shows it is busy and ignores a second remove.
    assert!(app.busy("feat-login").is_some());
    key(&mut app, KeyCode::Char('d'));
    assert!(app.modal.is_none());
}

#[test]
fn remove_cancel_via_button_focus() {
    let mut app = app();
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Right);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty());
    assert!(app.modal.is_none());
}

#[test]
fn enter_cds_or_mounts_first() {
    let mut app = app();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.exit, Some(Exit::Cd("/work/app.clove/feat-login/app".into())));

    let mut app = self::app();
    app.list.selected = 2; // spike-cache, unmounted
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(app.exit.is_none());
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Mounted("/work/app.clove/spike-cache/app".into())),
    ));
    assert_eq!(app.exit, Some(Exit::Cd("/work/app.clove/spike-cache/app".into())));
}

#[test]
fn filter_narrows_and_esc_clears() {
    let mut app = app();
    key(&mut app, KeyCode::Char('/'));
    typed(&mut app, "race");
    assert_eq!(app.visible().len(), 1);
    assert_eq!(app.selected_clone().unwrap().name, "fix-race");
    // `q` is text while filtering, not quit.
    typed(&mut app, "q");
    assert!(app.exit.is_none());
    key(&mut app, KeyCode::Backspace);
    key(&mut app, KeyCode::Enter);
    let (s, _) = render(&mut app, 120, 24);
    assert!(s.contains("clones 1/5  /race"), "{s}");
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.visible().len(), 5);
    assert!(app.exit.is_none());
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.exit, Some(Exit::Quit));
}

#[test]
fn mouse_selects_rows_tabs_and_hints() {
    let mut app = app();
    let (s, _) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "spike-cache");
    click(&mut app, x, y);
    assert_eq!(app.selected_clone().unwrap().name, "spike-cache");

    // Wheel over the list moves the selection.
    app.on_input(TermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.list.selected, 3);

    // Footer hints are buttons.
    let (x, y) = find(&s, "? help");
    click(&mut app, x, y);
    assert!(matches!(app.modal, Some(Modal::Help)));
    key(&mut app, KeyCode::Esc);

    // Repo tabs switch repos.
    let (x, y) = find(&s, " mono ");
    let fx = click(&mut app, x + 1, y);
    assert_eq!(fx, vec![Effect::Load]);
    assert_eq!(app.repo().unwrap().name, "mono");
}

#[test]
fn double_click_cds() {
    let mut app = app();
    let (s, _) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "● fix-race");
    click(&mut app, x, y);
    app.now_ms += 150;
    click(&mut app, x, y);
    assert_eq!(app.exit, Some(Exit::Cd("/work/app.clove/fix-race/app".into())));
}

#[test]
fn job_log_scrolls_and_follows() {
    let mut app = app();
    let id = refresh_job(&mut app);
    render(&mut app, 120, 30);
    let job = app.job(id).unwrap();
    assert!(job.follow);
    let bottom = job.scroll.target();
    assert!(bottom > 0);
    key(&mut app, KeyCode::PageUp);
    let job = app.job(id).unwrap();
    assert!(!job.follow);
    assert!(job.scroll.target() < bottom);
    // New output does not yank the view while reading.
    app.on_msg(Msg::Event(
        id,
        Event::Output {
            step: "warm deps".into(),
            line: "more".into(),
        },
    ));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("more · end"), "{s}");
    key(&mut app, KeyCode::End);
    render(&mut app, 120, 30);
    assert!(app.job(id).unwrap().follow);
    // Esc hides the view; the job keeps running and l brings it back.
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
    key(&mut app, KeyCode::Char('l'));
    assert!(matches!(app.modal, Some(Modal::Job(j)) if j == id));
}

#[test]
fn failed_step_is_marked_from_warning() {
    let mut app = app();
    key(&mut app, KeyCode::Char('n'));
    typed(&mut app, "x");
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!()
    };
    app.on_msg(Msg::Event(
        id,
        Event::Start {
            step: "setup deps".into(),
        },
    ));
    app.on_msg(Msg::Event(
        id,
        Event::Warn {
            message: "setup deps failed (exit status: 1): pnpm i\nERR lockfile\nfull log: /x".into(),
        },
    ));
    let job = app.job(id).unwrap();
    assert_eq!(job.steps[0].state, StepState::Failed);
    assert_eq!(job.log.len(), 3);
}

#[test]
fn worker_errors_become_toasts() {
    let mut app = app();
    key(&mut app, KeyCode::Char('u'));
    let id = app.jobs.last().unwrap().id;
    app.on_msg(Msg::Done(
        id,
        Err("diskutil unmount failed: Resource busy\nmore".into()),
    ));
    let t = app.toasts.last().unwrap();
    assert_eq!(t.kind, ToastKind::Err);
    assert_eq!(
        t.text,
        "unmount feat-login: diskutil unmount failed: Resource busy"
    );
}

#[test]
fn toasts_expire() {
    let mut app = app();
    app.toast(ToastKind::Ok, "hi");
    app.now_ms += 5000;
    app.animate();
    assert!(app.toasts.is_empty());
}

#[test]
fn reload_cadence() {
    let mut app = app();
    assert!(!app.needs_reload());
    app.now_ms += crate::app::RELOAD_UNWATCHED_MS;
    assert!(app.needs_reload(), "polls fast without a watcher");
    app.poll.loading = true;
    assert!(!app.needs_reload());
}

#[test]
fn a_watcher_slows_polling_and_changes_reload_at_once() {
    let mut app = app();
    app.poll.watching = true;
    app.now_ms += crate::app::RELOAD_UNWATCHED_MS;
    assert!(!app.needs_reload(), "the watcher covers the fast path");
    app.on_msg(Msg::FsChanged);
    assert!(app.needs_reload(), "a change on disk reloads right away");
    app.now_ms = 10_000;
    app.poll.loaded_ms = Some(10_000);
    app.now_ms += crate::app::RELOAD_MS;
    assert!(app.needs_reload(), "still polls now and then");
    // A change during a load: that load may predate it, so another follows.
    app.poll.loading = true;
    app.on_msg(Msg::FsChanged);
    assert!(app.poll.reload_queued);
}

#[test]
fn a_load_hands_its_watch_targets_to_the_runtime() {
    let mut app = app();
    let mut d = data("/work/app", status(true, 0), vec![]);
    d.watch = vec![clove_core::watch::repos_target()];
    app.apply_data(d);
    assert_eq!(app.poll.watch.as_ref().map(Vec::len), Some(1));
}

#[test]
fn quit_waits_for_running_operations() {
    let mut app = app();
    let fx = key(&mut app, KeyCode::Char('r'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    key(&mut app, KeyCode::Esc); // hide the progress view
    key(&mut app, KeyCode::Char('q'));
    assert!(app.exit.is_none(), "must not kill a refresh halfway");
    assert!(app.quitting);
    let (s, _) = render(&mut app, 120, 24);
    assert!(s.contains("finishing before quit"), "{s}");
    app.on_msg(Msg::Done(id, Err("interrupted".into())));
    assert_eq!(app.exit, Some(Exit::Quit));

    // Asking twice quits regardless.
    let mut app = self::app();
    key(&mut app, KeyCode::Char('u'));
    app.on_input(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert!(app.exit.is_none());
    app.on_input(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert_eq!(app.exit, Some(Exit::Quit));
}

#[test]
fn golden_detail_when_no_clones() {
    let mut app = App::new(repos(), 0);
    app.now_unix = NOW;
    let mut st = status(true, 0);
    if let Some(g) = &mut st.golden {
        g.meta.timings = vec![
            t("create image", 1830.0),
            t("mount", 702.0),
            t("fetch", 1204.0),
            t("checkout", 3410.0),
            t("warm deps", 48_200.0),
            t("warm direnv", 6100.0),
            t("unmount", 390.0),
        ];
        g.meta.steps = vec!["deps".into(), "direnv".into()];
    }
    app.apply_data(data("/work/app", st, vec![]));
    let (s, _) = render(&mut app, 110, 22);
    insta::assert_snapshot!(s);
}

#[test]
fn compact_golden_line() {
    let mut app = app();
    let (s, _) = render(&mut app, 72, 20);
    assert!(s.contains("↓4 behind ·"), "{s}");
}

#[test]
fn remove_dialog_is_clickable() {
    let mut app = app();
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 28);
    let (x, y) = find(&s, "also delete branch");
    click(&mut app, x, y);
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!()
    };
    assert!(!f.delete_branch);
    // A click inside the dialog but off any control does nothing.
    let (x, y) = find(&s, "uncommitted changes");
    click(&mut app, x, y);
    assert!(app.modal.is_some());
    // Cancel button closes it; so does a click outside.
    let (x, y) = find(&s, " cancel ");
    click(&mut app, x + 1, y);
    assert!(app.modal.is_none());
    key(&mut app, KeyCode::Char('d'));
    render(&mut app, 120, 28);
    click(&mut app, 2, 6);
    assert!(app.modal.is_none());
    // The confirm button removes.
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 28);
    let (x, y) = find(&s, "discard & remove");
    let fx = click(&mut app, x, y);
    assert!(matches!(fx.first(), Some(Effect::Spawn { .. })), "{fx:?}");
}

#[test]
fn long_list_scrolls_with_a_scrollbar() {
    let many: Vec<CloneInfo> = (0..40)
        .map(|i| {
            let mut c = clone(
                &format!("task-{i:02}"),
                Some(&format!("agent/task-{i:02}")),
                i % 3 != 0,
            );
            c.ahead = c.mounted.then_some(i % 4);
            c
        })
        .collect();
    let mut app = app_with(true, many);
    for _ in 0..25 {
        key(&mut app, KeyCode::Down);
    }
    let (s, buf) = render(&mut app, 100, 24);
    insta::assert_snapshot!(s);
    let (x, y) = find(&s, "● task-25");
    assert_eq!(buf[(x + 2, y)].bg, theme::BOTTLE, "selection stays in view");
    assert!(s.contains('┃'), "scrollbar thumb drawn");
    // Easing: right after a jump the offset is still travelling.
    key(&mut app, KeyCode::Home);
    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term.draw(|f| ui::draw(f, &mut app)).unwrap(); // draw sets the new target
    let before = app.list.scroll.offset();
    app.animate();
    let after = app.list.scroll.offset();
    assert!(after < before && after > 0, "{before} -> {after}");
}

#[test]
fn switching_repo_mid_load_reloads_at_once() {
    let mut app = app();
    app.poll.loading = true;
    let fx = key(&mut app, KeyCode::Tab);
    assert!(fx.is_empty(), "a load is in flight");
    app.on_msg(Msg::Loaded {
        root: "/work/app".into(),
        data: Err("stale".into()),
        repos: vec![],
        service: false,
        agents: None,
    });
    assert!(app.needs_reload(), "mono should load now, not in 3s");
    // Branch suggestions from the old repo are not offered in the new one.
    app.branches.refs = refs();
    app.branches.root = Some("/work/app".into());
    app.apply_data(data("/work/mono", status(true, 0), vec![]));
    key(&mut app, KeyCode::Char('n'));
    assert!(app.branches.refs.is_empty());
}

#[test]
fn parens_move_the_repo_and_loads_follow_the_saved_order() {
    let mut app = app();
    let names = |app: &App| app.repos.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert!(key(&mut app, KeyCode::Char('(')).is_empty(), "already first");
    let fx = key(&mut app, KeyCode::Char(')'));
    assert_eq!(names(&app), ["mono", "app", "web"]);
    assert_eq!(app.repo().unwrap().name, "app");
    let want: Vec<PathBuf> = ["/work/mono", "/work/app", "/work/web"]
        .map(PathBuf::from)
        .to_vec();
    assert_eq!(fx, vec![Effect::SaveRepoOrder(want)]);

    // Another surface moved web first: the list follows, still on app.
    let mut order = repos();
    order.rotate_right(1);
    order[1].summary = None;
    app.on_msg(Msg::Loaded {
        root: "/work/app".into(),
        data: Err("x".into()),
        repos: order,
        service: false,
        agents: None,
    });
    assert_eq!(names(&app), ["web", "app", "mono"]);
    assert_eq!(app.repo().unwrap().name, "app");
    assert!(app.repos[1].summary.is_some(), "kept the summary it had");
}

#[test]
fn reload_requested_mid_load_runs_after_it() {
    let mut app = app();
    app.poll.loading = true;
    app.poll.reload_queued = true; // what the runtime does with a Load while loading
    app.on_msg(Msg::Loaded {
        root: "/work/app".into(),
        data: Err("x".into()),
        repos: vec![],
        service: false,
        agents: None,
    });
    assert!(app.needs_reload());
}

// ---- tooltips ----------------------------------------------------------

fn moved(app: &mut App, x: u16, y: u16) {
    app.on_input(TermEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }));
}

const LONG: &str = "pierre-onboarding-flow-with-a-long-name";

fn long_app() -> App {
    let mut cs = clones();
    cs.push(clone(LONG, Some("pierre/onboarding-flow-v3"), true));
    app_with(true, cs)
}

#[test]
fn tooltip_shows_a_cut_name_after_the_delay() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    assert!(!s.contains(LONG), "the name is cut in the list:\n{s}");
    let (x, y) = find(&s, "pierre-onboarding-flow-wi");
    moved(&mut app, x + 3, y);
    assert!(app.animate(), "keeps redrawing while a tooltip is pending");
    let (s, _) = render(&mut app, 120, 24);
    assert!(!s.contains(LONG), "not at once:\n{s}");
    app.now_ms += crate::tooltip::DELAY_MS / 2;
    let (s, _) = render(&mut app, 120, 24);
    assert!(!s.contains(LONG), "not before the delay:\n{s}");
    app.now_ms += crate::tooltip::DELAY_MS / 2 + 1;
    let (s, buf) = render(&mut app, 120, 24);
    let (tx, ty) = find(&s, LONG);
    // Below-right of the mouse, in a bottle-bordered box.
    assert_eq!(ty, y + 2, "{s}");
    assert!(tx > x + 3, "{s}");
    assert_eq!(buf[(tx - 2, ty - 1)].symbol(), "╭");
    assert_eq!(buf[(tx - 2, ty - 1)].fg, theme::BOTTLE);
    assert!(!app.animate(), "shown: no more redraws needed");
    // Moving within the name keeps it; moving off hides it.
    moved(&mut app, x + 4, y);
    assert!(render(&mut app, 120, 24).0.contains(LONG));
    moved(&mut app, 60, 20);
    assert!(!render(&mut app, 120, 24).0.contains(LONG));
}

#[test]
fn no_tooltip_on_text_that_fits() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "fix-race");
    moved(&mut app, x + 2, y);
    app.now_ms += 2 * crate::tooltip::DELAY_MS;
    let (after, _) = render(&mut app, 120, 24);
    assert_eq!(s, after);
}

#[test]
fn badges_explain_themselves() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    // The status dot of an unmounted clone.
    let (x, y) = find(&s, "○ spike-cache");
    moved(&mut app, x, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    let (s2, _) = render(&mut app, 120, 24);
    assert!(s2.contains("Not mounted: m mounts it."), "{s2}");
    // A footer hint.
    let (x, y) = find(&s, "U update");
    moved(&mut app, x, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    let (s3, _) = render(&mut app, 120, 24);
    assert!(s3.contains("bring the clone onto the latest base"), "{s3}");
}

#[test]
fn tooltip_stays_on_screen_at_the_edges() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    // The PATH column ends at the right edge; the long clone's path is cut.
    let (_, y) = find(&s, "pierre-onboarding-flow-wi");
    let x = 116;
    moved(&mut app, x, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    let (s, buf) = render(&mut app, 120, 24);
    let (tx, ty) = find(&s, "/work/app.clove/");
    assert_eq!(ty, y + 2, "still below:\n{s}");
    assert!(tx < x, "slid left of the mouse:\n{s}");
    let right = (0..120)
        .rev()
        .find(|&cx| buf[(cx, ty - 1)].symbol() == "╮")
        .unwrap();
    assert!(right < 120 && right > tx, "{s}");

    // The bottom row (footer): above the mouse, the hint left uncovered.
    let (x, y) = find(&s, "? help");
    assert_eq!(y, 23);
    moved(&mut app, x + 2, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    let (s, _) = render(&mut app, 120, 24);
    let (_, ty) = find(&s, "every key");
    assert_eq!(ty, 21, "the tooltip ends just above:\n{s}");
    assert_eq!(find(&s, "? help"), (x, y), "{s}");
}

#[test]
fn a_key_or_click_hides_the_tooltip() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "pierre-onboarding-flow-wi");
    moved(&mut app, x + 3, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    assert!(render(&mut app, 120, 24).0.contains(LONG));
    key(&mut app, KeyCode::Char('w'));
    assert!(!render(&mut app, 120, 24).0.contains(LONG), "a key hides it");
    // Coming back shows it again after the delay.
    moved(&mut app, x + 4, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    assert!(render(&mut app, 120, 24).0.contains(LONG));
    click(&mut app, x + 4, y);
    assert!(!render(&mut app, 120, 24).0.contains(LONG), "a click hides it");
}

#[test]
fn modals_hide_the_tooltips_behind_them() {
    let mut app = long_app();
    let (s, _) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "pierre-onboarding-flow-wi");
    key(&mut app, KeyCode::Char('?'));
    moved(&mut app, x + 3, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    assert!(!render(&mut app, 120, 24).0.contains(LONG));
}

fn worktree(name: &str, branch: Option<&str>) -> clove_core::OtherWorktree {
    clove_core::OtherWorktree {
        name: name.into(),
        path: PathBuf::from(format!("/work/{name}")),
        branch: branch.map(String::from),
        head: Some("1a2b3c4d5e6f".into()),
        locked: false,
        lock_reason: None,
        prunable: None,
        missing: false,
        dirty: Some(false),
        changes: vec![],
        changes_total: 0,
        can_force: false,
        adopt_blocker: None,
        detached_commits: branch.is_none().then_some(0),
        pr: None,
        blocker: None,
    }
}

/// The app with three plain worktrees after the five clones: a merged one,
/// a locked dirty one, and a detached one.
fn app_with_worktrees() -> App {
    let mut app = app();
    let mut merged = worktree("app-docs", Some("pierre/docs"));
    merged.pr = Some(clove_core::Pr {
        number: 41,
        state: clove_core::PrState::Merged,
        head_oid: "1a2b3c".into(),
        title: String::new(),
        url: String::new(),
        attention: None,
    });
    let mut locked = worktree("app-agent", Some("agent/task"));
    locked.locked = true;
    locked.lock_reason = Some("agent busy".into());
    locked.dirty = Some(true);
    locked.blocker = Some("app-agent is locked (agent busy)".into());
    let det = worktree("app-use", None);
    let root = PathBuf::from("/work/app");
    let mut d = app.data.get(&root).unwrap().clone();
    d.worktrees = vec![merged, locked, det];
    app.apply_data(d);
    app
}

#[test]
fn worktrees_list_under_the_clones() {
    let mut app = app_with_worktrees();
    let (s, _) = render(&mut app, 140, 30);
    insta::assert_snapshot!(s);
    // Selection runs from the last clone into the worktrees.
    key(&mut app, KeyCode::End);
    assert_eq!(app.selected_worktree().unwrap().name, "app-use");
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.selected_worktree().unwrap().name, "app-docs");
    key(&mut app, KeyCode::Up);
    assert_eq!(app.selected_clone().unwrap().name, "detached");
    // The filter covers worktrees too.
    key(&mut app, KeyCode::Char('/'));
    typed(&mut app, "agent");
    key(&mut app, KeyCode::Enter);
    assert!(app.visible().is_empty());
    assert_eq!(app.selected_worktree().unwrap().name, "app-agent");
}

#[test]
fn worktree_detail_and_mouse() {
    let mut app = app_with_worktrees();
    let (s, _) = render(&mut app, 140, 30);
    let (x, y) = find(&s, "app-docs");
    click(&mut app, x, y);
    assert_eq!(app.selected_worktree().unwrap().name, "app-docs");
    let (s, _) = render(&mut app, 140, 30);
    assert!(s.contains("app-docs · git worktree"), "{s}");
    assert!(s.contains("#41 merged"), "{s}");
    // Double click cds into it, like a clone.
    app.now_ms += 150;
    click(&mut app, x, y);
    assert_eq!(app.exit, Some(Exit::Cd("/work/app-docs".into())));
}

#[test]
fn removing_a_worktree_never_forces() {
    let mut app = app_with_worktrees();
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char('d'));
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!("no remove dialog");
    };
    assert!(f.worktree);
    assert!(!f.items().contains(&RemoveItem::Force));
    let (s, _) = render(&mut app, 120, 28);
    assert!(s.contains("git worktree remove"), "{s}");
    // "also delete branch" is on by default.
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
    match &app.jobs.last().unwrap().task {
        Task::RemoveWorktree {
            path, delete_branch, ..
        } => {
            assert_eq!(path, &PathBuf::from("/work/app-docs"));
            assert!(*delete_branch);
        }
        t => panic!("{t:?}"),
    }
    // A locked worktree: the dialog says why, and Enter does nothing.
    key(&mut app, KeyCode::Down);
    assert_eq!(app.selected_worktree().unwrap().name, "app-agent");
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 28);
    assert!(s.contains("locked: agent busy"), "{s}");
    assert!(s.contains("[ ] unlock it"), "{s}");
    let jobs = app.jobs.len();
    assert!(key(&mut app, KeyCode::Enter).is_empty());
    assert_eq!(app.jobs.len(), jobs);
    assert!(matches!(app.modal, Some(Modal::Remove(_))));
}

#[test]
fn make_a_worktree_a_clone() {
    let mut app = app_with_worktrees();
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char('c'));
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!(s);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
    let job = app.jobs.last().unwrap();
    assert!(matches!(&job.task, Task::Adopt { path, .. } if path == &PathBuf::from("/work/app-docs")));
    // It streams setup steps like a new clone.
    assert!(matches!(app.modal, Some(Modal::Job(_))));

    // A detached worktree has no branch for a clone.
    app.modal = None;
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Char('c'));
    let Some(Modal::Adopt(a)) = &app.modal else {
        panic!("no adopt dialog");
    };
    assert!(a.blocker.as_deref().is_some_and(|b| b.contains("detached")));
    let n = app.jobs.len();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.jobs.len(), n);
}

#[test]
fn cleanup_lists_merged_worktrees() {
    use clove_core::{Verdict, WorktreeCheck};
    let wc = |name: &str, verdict, reason: &str| WorktreeCheck {
        name: name.into(),
        path: PathBuf::from(format!("/work/{name}")),
        branch: Some(name.into()),
        head: None,
        pr: None,
        verdict,
        reason: reason.into(),
    };
    let mut app = app_with_worktrees();
    let result = Cleanup {
        worktrees: vec![
            wc("app-docs", Verdict::Prune, "PR #41 merged"),
            wc(
                "app-agent",
                Verdict::Review,
                "PR #40 merged, but locked (agent busy)",
            ),
            wc("app-use", Verdict::Keep, "detached, no PR"),
        ],
        ..Default::default()
    };
    assert!(crate::modals::gc::cleanup_has_work(&result));
    app.modal = Some(Modal::Gc(GcView {
        result: Some(result),
        ..Default::default()
    }));
    let (s, _) = render(&mut app, 120, 34);
    assert!(s.contains("MERGED GIT WORKTREES"), "{s}");
    assert!(s.contains("✓ app-docs"), "{s}");
    assert!(s.contains("! app-agent"), "{s}");
    assert!(s.contains("1 other worktree kept"), "{s}");
}

// ---- resizable panels ----------------------------------------------------

fn mouse(app: &mut App, kind: MouseEventKind, x: u16, y: u16) -> Vec<Effect> {
    app.on_input(TermEvent::Mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    }))
}

fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) -> Vec<Effect> {
    mouse(app, MouseEventKind::Down(MouseButton::Left), from.0, from.1);
    mouse(app, MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
    mouse(app, MouseEventKind::Up(MouseButton::Left), to.0, to.1)
}

/// x of the first divider of `id` owned by `pane` in the last frame.
fn divider_x(app: &App, id: SplitId, pane: usize) -> (u16, u16) {
    let r = app.panes.get(id).divider(pane).expect("divider drawn");
    (r.x, r.y + 2)
}

#[test]
fn drag_resizes_panels_and_clamps() {
    let mut app = app();
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 22);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 48);

    let (x, y) = divider_x(&app, SplitId::Body, panes::SIDEBAR);
    let fx = drag(&mut app, (x, y), (x + 8, y));
    assert_eq!(fx, vec![Effect::SaveLayout]);
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 30);
    assert!(app.mouse.dragging.is_none());

    // Way past either end: held at the minimum and at 40% of the width.
    let (x, y) = divider_x(&app, SplitId::Body, panes::SIDEBAR);
    drag(&mut app, (x, y), (0, y));
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 16);
    let (x, y) = divider_x(&app, SplitId::Body, panes::SIDEBAR);
    app.now_ms += 1000;
    drag(&mut app, (x, y), (159, y));
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 64);

    // The detail grows leftwards until the list hits its minimum.
    let (x, y) = divider_x(&app, SplitId::Body, panes::DETAIL);
    drag(&mut app, (x, y), (0, y));
    let (s, _) = render(&mut app, 160, 30);
    let body = &app.panes.body;
    assert_eq!(body.laid_size(panes::DETAIL), 160 - 64 - 30);
    assert!(s.contains("clones"), "{s}");
}

#[test]
fn double_click_on_a_divider_resets_it() {
    let mut app = app();
    render(&mut app, 160, 30);
    let (x, y) = divider_x(&app, SplitId::Body, panes::DETAIL);
    drag(&mut app, (x, y), (x - 10, y));
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 58);
    let (x, y) = divider_x(&app, SplitId::Body, panes::DETAIL);
    app.now_ms += 1000;
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x, y);
    app.now_ms += 100;
    let fx = mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(fx, vec![Effect::SaveLayout]);
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 48);
    assert_eq!(app.panes.body.sizes()[panes::DETAIL], None);
}

#[test]
fn keys_resize_panels() {
    let mut app = app();
    render(&mut app, 160, 30);
    assert_eq!(key(&mut app, KeyCode::Char('<')), vec![Effect::SaveLayout]);
    key(&mut app, KeyCode::Char('<'));
    key(&mut app, KeyCode::Char('}'));
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 52);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 24);
    for _ in 0..100 {
        key(&mut app, KeyCode::Char('{'));
    }
    render(&mut app, 160, 30);
    assert_eq!(
        app.panes.body.laid_size(panes::SIDEBAR),
        16,
        "clamped at the minimum"
    );
    assert_eq!(
        key(&mut app, KeyCode::Char('{')),
        vec![],
        "nothing to save at a bound"
    );
    key(&mut app, KeyCode::Char('='));
    render(&mut app, 160, 30);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 22);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 48);

    // Stacked: < and > move the border between the list and the detail.
    render(&mut app, 96, 32);
    key(&mut app, KeyCode::Char('<'));
    render(&mut app, 96, 32);
    assert_eq!(app.panes.stack.laid_size(panes::STACK_DETAIL), 13);

    // The progress modal's steps column.
    let id = refresh_job(&mut app);
    app.modal = Some(Modal::Job(id));
    render(&mut app, 160, 40);
    let before = app.panes.job.laid_size(panes::JOB_STEPS);
    key(&mut app, KeyCode::Char('>'));
    render(&mut app, 160, 40);
    assert_eq!(app.panes.job.laid_size(panes::JOB_STEPS), before + 2);
    assert!(matches!(app.modal, Some(Modal::Job(j)) if j == id));
}

#[test]
fn terminal_resize_keeps_panes_in_bounds() {
    let mut app = app();
    app.panes.body.set_sizes(&[Some(60), None, Some(90)]);
    for w in [60, 99, 100, 131, 132, 140, 200, 300] {
        for h in [14, 24, 26, 40] {
            let (s, _) = render(&mut app, w, h);
            let area = ratatui::layout::Rect::new(0, 0, w, h);
            for (_, r) in app.panes.body.dividers() {
                assert!(area.contains(r.as_position()), "{w}x{h} {r:?}");
                assert!(r.right() <= w, "{w}x{h} {r:?}");
            }
            let list = app.panes.body.laid_size(1);
            assert!(list >= 30 || w < 100, "{w}x{h}: list {list}\n{s}");
        }
    }
    // Growing back restores the chosen sizes.
    render(&mut app, 300, 40);
    assert_eq!(app.panes.body.laid_size(panes::SIDEBAR), 60);
    assert_eq!(app.panes.body.laid_size(panes::DETAIL), 90);
}

#[test]
fn hovering_or_dragging_a_divider_shows_resize_feedback() {
    let mut app = app();
    render(&mut app, 160, 30);
    let (x, y) = divider_x(&app, SplitId::Body, panes::DETAIL);
    mouse(&mut app, MouseEventKind::Moved, x, y);
    let (_, buf) = render(&mut app, 160, 30);
    assert_eq!(app.drawn.pointer, Pointer::ColResize);
    assert_eq!(buf[(x, y)].fg, theme::BOTTLE);
    assert_eq!(buf[(x + 1, y)].fg, theme::BOTTLE);

    // Dragging keeps the feedback even when the mouse outruns the border.
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x - 4, y);
    let (_, buf) = render(&mut app, 160, 30);
    let r = app.panes.body.divider(panes::DETAIL).unwrap();
    assert_eq!(r.x, x - 4);
    assert_eq!(buf[(r.x, y)].fg, theme::BOTTLE);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x - 4, 0);
    render(&mut app, 160, 30);
    assert_eq!(app.drawn.pointer, Pointer::ColResize);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x - 4, 0);
    render(&mut app, 160, 30);
    assert_ne!(app.drawn.pointer, Pointer::ColResize);

    // The stacked layout's border is a row.
    render(&mut app, 96, 32);
    let r = app.panes.stack.divider(panes::STACK_DETAIL).unwrap();
    mouse(&mut app, MouseEventKind::Moved, r.x + 5, r.y);
    render(&mut app, 96, 32);
    assert_eq!(app.drawn.pointer, Pointer::RowResize);
}

#[test]
fn panel_sizes_persist() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/tui.json");
    // Missing file: defaults.
    let p = Panes::load(&path);
    assert_eq!(p.body.sizes(), [None, None, None]);

    let mut p = Panes::default();
    p.body.set_sizes(&[Some(30), None, Some(60)]);
    p.stack.set_sizes(&[None, Some(15)]);
    p.save(&path).unwrap();
    let back = Panes::load(&path);
    assert_eq!(back.body.sizes(), [Some(30), None, Some(60)]);
    assert_eq!(back.stack.sizes(), [None, Some(15)]);
    assert_eq!(back.job.sizes(), [None, None]);

    // Corrupt file, or a bad entry: defaults where it doesn't fit.
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(Panes::load(&path).body.sizes(), [None, None, None]);
    std::fs::write(&path, r#"{"splits":{"body":[1,2],"stack":[null,9],"x":[]}}"#).unwrap();
    let p = Panes::load(&path);
    assert_eq!(p.body.sizes(), [None, None, None]);
    assert_eq!(p.stack.sizes(), [None, Some(9)]);
}

#[test]
fn hovering_a_panel_lights_its_border() {
    let mut app = app_with_worktrees();
    let (s, _) = render(&mut app, 140, 30);
    let (x, y) = find(&s, "app-agent");
    moved(&mut app, x, y);
    let (s, buf) = render(&mut app, 140, 30);
    // The worktrees panel's title row: its corner turns SAGE, the clones panel's stays LINE.
    let (tx, ty) = find(&s, "git worktrees 3");
    assert_eq!(buf[(tx - 2, ty)].symbol(), "╭");
    assert_eq!(buf[(tx - 2, ty)].fg, theme::SAGE);
    let (cx, cy) = find(&s, "clones 5");
    assert_eq!(buf[(cx - 2, cy)].fg, theme::LINE);
    // The title text keeps its own colour.
    assert_ne!(buf[(tx, ty)].fg, theme::SAGE);
    // Nothing lit with the mouse elsewhere or a modal open.
    key(&mut app, KeyCode::Char('?'));
    let (_, buf) = render(&mut app, 140, 30);
    assert_ne!(buf[(tx - 2, ty)].fg, theme::SAGE);
}

#[test]
fn the_worktrees_panel_resizes_and_falls_back_inline_when_short() {
    let mut app = app_with_worktrees();
    let (s, _) = render(&mut app, 140, 30);
    let (_, top) = find(&s, "git worktrees 3");
    // Drag the border between the clones and the worktrees up by three rows.
    let (dx, _) = find(&s, "git worktrees 3");
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), dx, top);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), dx, top - 3);
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), dx, top - 3);
    let (s, _) = render(&mut app, 140, 30);
    assert_eq!(find(&s, "git worktrees 3").1, top - 3, "{s}");
    // Too short for two panels: one list with a heading, as before.
    let (s, _) = render(&mut app, 140, 18);
    assert!(!s.contains("git worktrees 3"), "{s}");
    assert!(s.contains("OTHER GIT WORKTREES"), "{s}");
}

#[test]
fn any_cut_text_gets_its_full_text_as_a_tooltip() {
    const WHY: &str = "release checkout, held while the deploy script runs its migrations against staging";
    let mut app = app_with_worktrees();
    let root = PathBuf::from("/work/app");
    let mut d = app.data.get(&root).unwrap().clone();
    d.worktrees[1].lock_reason = Some(WHY.into());
    app.apply_data(d);
    // Select the locked worktree: its detail pane shows the reason, cut.
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    let (s, _) = render(&mut app, 140, 30);
    assert!(!s.contains(WHY), "{s}");
    let (x, y) = find(&s, "release checkout");
    moved(&mut app, x + 2, y);
    app.now_ms += crate::tooltip::DELAY_MS;
    let (s, _) = render(&mut app, 140, 30);
    assert!(s.contains("held while the deploy"), "{s}");
    assert!(s.contains("against staging"), "{s}");
}

#[test]
fn a_dirty_worktree_lists_its_changes_and_can_be_discarded() {
    let mut app = app();
    let mut w = worktree("audit-cache", None);
    w.detached_commits = Some(0);
    w.dirty = Some(true);
    w.changes = vec!["?? node_modules".into()];
    w.changes_total = 1;
    w.blocker = w.blocker();
    let root = PathBuf::from("/work/app");
    let mut d = app.data.get(&root).unwrap().clone();
    d.worktrees = vec![w];
    app.apply_data(d);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("1 uncommitted change:"), "{s}");
    assert!(s.contains("?? node_modules"), "{s}");
    assert!(s.contains("[ ] discard these changes"), "{s}");
    // Remove without ticking it: refused, with the way out in the toast.
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty());
    assert!(matches!(app.modal, Some(Modal::Remove(_))));
    assert!(app.toasts.last().unwrap().text.contains("discard these changes"));
    // Tick it (Up from the button reaches the toggle), then remove.
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("[x] discard these changes"), "{s}");
    assert!(s.contains("discard & remove"), "{s}");
    key(&mut app, KeyCode::Down);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    match &app.jobs.last().unwrap().task {
        Task::RemoveWorktree { force, .. } => assert!(*force),
        t => panic!("{t:?}"),
    }
}

#[test]
fn a_locked_worktree_can_be_unlocked_and_removed() {
    let mut app = app();
    let mut w = worktree("vmc-deploy", None);
    w.locked = true;
    w.lock_reason = Some("release checkout".into());
    w.missing = true;
    w.dirty = None;
    w.detached_commits = None;
    w.blocker = w.removal_blocker(false, false);
    w.can_force = w.forceable();
    assert!(w.can_force, "a lock alone can be lifted");
    let root = PathBuf::from("/work/app");
    let mut d = app.data.get(&root).unwrap().clone();
    d.worktrees = vec![w];
    app.apply_data(d);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("! locked: release checkout"), "{s}");
    assert!(s.contains("its folder is gone"), "{s}");
    assert!(s.contains("[ ] unlock it"), "{s}");
    assert!(!s.contains("discard these changes"), "nothing to discard: {s}");
    // Refused until unlock is ticked.
    assert!(key(&mut app, KeyCode::Enter).is_empty());
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    match &app.jobs.last().unwrap().task {
        Task::RemoveWorktree { unlock, force, .. } => assert!(*unlock && !*force),
        t => panic!("{t:?}"),
    }
}

#[test]
fn a_dirty_worktree_becomes_a_clone_with_its_changes() {
    let mut app = app();
    let mut w = worktree("surveyor", Some("pierre/wip/surveyor"));
    w.dirty = Some(true);
    w.changes = vec![" M src/a.rs".into(), "?? notes.md".into()];
    w.changes_total = 2;
    w.blocker = w.blocker();
    w.adopt_blocker = w.adopt_blocker();
    let root = PathBuf::from("/work/app");
    let mut d = app.data.get(&root).unwrap().clone();
    d.worktrees = vec![w];
    app.apply_data(d);
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Char('c'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("2 uncommitted changes move"), "{s}");
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    assert!(matches!(app.jobs.last().unwrap().task, Task::Adopt { .. }));
}

#[test]
fn a_first_load_shows_the_list_before_git_status_lands() {
    let mut app = App::new(repos(), 0);
    let mut quick = clones();
    for c in &mut quick {
        c.dirty = None;
    }
    let n = quick.len();
    app.poll.loading = true;
    app.on_msg(Msg::Preview(Box::new(data("/work/app", status(true, n), quick))));
    assert_eq!(app.current().map(|d| d.clones.len()), Some(n));
    assert!(app.poll.loading, "the full load is still running");
    // The full answer replaces it; a late preview never overwrites full data.
    let full = clones();
    app.apply_data(data("/work/app", status(true, n), full.clone()));
    let mut stale = clones();
    stale[0].dirty = None;
    app.on_msg(Msg::Preview(Box::new(data("/work/app", status(true, n), stale))));
    assert_eq!(app.current().unwrap().clones[0].dirty, full[0].dirty);
}

#[test]
fn an_auto_prune_while_open_shows_a_toast_once() {
    use clove_core::history::{By, Kind, Removed};
    let mut app = App::new(repos(), 0);
    app.now_unix = NOW;
    let gone = |at: u64, by: By| Removed {
        at,
        kind: Kind::Clone,
        name: format!("feat-{at}"),
        path: "/x".into(),
        branch: Some("feat".into()),
        head: None,
        by,
        reason: Some("PR #4 merged".into()),
        branch_deleted: true,
        trash: None,
        pr: None,
        made_by: vec![],
    };
    // What happened before the TUI opened is in `clove log`, not a toast.
    let mut d = data("/work/app", status(true, 0), vec![]);
    d.history = vec![gone(NOW - 100, By::AutoPrune)];
    app.apply_data(d.clone());
    assert!(!app.toasts.iter().any(|t| t.text.contains("auto-pruned")));
    d.history.insert(0, gone(NOW - 5, By::Hand));
    d.history.insert(0, gone(NOW - 1, By::AutoPrune));
    app.apply_data(d.clone());
    let said: Vec<&str> = app
        .toasts
        .iter()
        .map(|t| t.text.as_str())
        .filter(|t| t.contains("feat-"))
        .collect();
    assert_eq!(
        said,
        [format!("auto-pruned feat-{} just now: PR #4 merged", NOW - 1)]
    );
    app.toasts.clear();
    app.apply_data(d);
    assert!(app.toasts.is_empty(), "not again on the next load");
}

#[test]
fn the_agents_row_installs_and_removes() {
    use clove_core::agents::State;
    let mut app = app();
    app.service = Some(true);
    app.agents = Some(State::Missing);
    key(&mut app, KeyCode::Char('s'));
    let (s, _) = render(&mut app, 120, 60);
    assert!(s.contains("coding agents"), "{s}");
    let fx = key(&mut app, KeyCode::Char('A'));
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    assert!(matches!(
        app.jobs.last().unwrap().task,
        Task::Agents { install: true }
    ));
    let mut app = self::app();
    app.agents = None;
    key(&mut app, KeyCode::Char('s'));
    let (s, _) = render(&mut app, 120, 60);
    assert!(!s.contains("coding agents"), "no agent on this machine, no row");
}

#[test]
fn the_outdated_agents_row_can_remove_the_integration() {
    let mut app = app();
    app.agents = Some(clove_core::agents::State::Outdated);
    let cursor = app
        .settings_actions()
        .iter()
        .position(|&action| action == SettingsAction::Agents)
        .unwrap();
    app.modal = Some(Modal::Settings(SettingsView {
        cursor,
        follow: true,
        ..Default::default()
    }));
    let (screen, _) = render(&mut app, 120, 60);
    let fx = key(&mut app, KeyCode::Char('x'));
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    assert!(matches!(
        app.jobs.last().unwrap().task,
        Task::Agents { install: false }
    ));
    assert!(matches!(&app.modal, Some(Modal::Settings(v)) if v.cursor == cursor));
    assert!(screen.contains("x remove"), "{screen}");
    assert!(key(&mut app, KeyCode::Char('x')).is_empty(), "already running");
}

#[test]
fn agents_install_warns_about_skips_without_claiming_removal() {
    let mut app = app();
    app.modal = None;
    let id = match app.spawn(Task::Agents { install: true }, After::Nothing).first() {
        Some(Effect::Spawn { id, .. }) => *id,
        fx => panic!("{fx:?}"),
    };
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Agents {
            state: Some(clove_core::agents::State::Outdated),
            install: true,
            opencode_skipped: true,
            skipped_foreign: 2,
        }),
    ));
    assert!(
        app.toasts
            .iter()
            .any(|t| t.kind == ToastKind::Warn && t.text == clove_core::agents::OPENCODE_SKIPPED_NOTICE)
    );
    assert!(
        app.toasts
            .iter()
            .any(|t| t.kind == ToastKind::Warn && t.text.contains("2 existing files not written by clove"))
    );
    assert!(!app.toasts.iter().any(|t| t.text.contains("taken out")));
    assert_eq!(
        app.jobs.last().unwrap().result.as_ref().unwrap().as_deref(),
        Ok("coding agent setup needs attention")
    );
}

#[test]
fn an_agent_setup_refresh_shows_a_toast_and_reloads() {
    let mut app = app();
    app.poll.loaded_ms = Some(1);
    app.on_msg(Msg::AgentsUpdated(clove_core::agent_update::Updated {
        version: "0.2.0".into(),
        what: vec!["Claude Code hooks".into()],
    }));
    assert!(app.toasts.iter().any(|t| t.kind == ToastKind::Info
        && t.text
            == "updated the agent setup for clove 0.2.0 (Claude Code hooks); restart running agent sessions to pick it up"));
    assert_eq!(app.poll.loaded_ms, None);
}

#[test]
fn l_lists_what_clove_removed_and_how_to_get_it_back() {
    use clove_core::history::{By, Kind, Removed};
    let mut app = app_with(true, vec![]);
    key(&mut app, KeyCode::Char('L'));
    let (s, _) = render(&mut app, 120, 40);
    assert!(s.contains("nothing removed yet"), "{s}");
    key(&mut app, KeyCode::Esc);
    let mut d = data("/work/app", status(true, 0), vec![]);
    d.history = vec![Removed {
        at: NOW - 7200,
        kind: Kind::Clone,
        name: "feat-login".into(),
        path: "/x".into(),
        branch: Some("feat/login".into()),
        head: Some("0123456789abcdef".into()),
        by: By::AutoPrune,
        reason: Some("PR #42 merged".into()),
        branch_deleted: true,
        trash: None,
        pr: None,
        made_by: vec![],
    }];
    app.apply_data(d);
    key(&mut app, KeyCode::Char('L'));
    let (s, _) = render(&mut app, 120, 40);
    for want in [
        "2h ago",
        "auto-pruned",
        "feat-login",
        "PR #42 merged",
        "git branch feat/login 0123456789ab",
    ] {
        assert!(s.contains(want), "{want}:\n{s}");
    }
    key(&mut app, KeyCode::Char('L'));
    assert!(app.modal.is_none(), "L closes it again");
}

#[test]
fn an_update_stopped_on_conflicts_offers_the_resolver() {
    use clove_core::update::{Strategy, Update};
    let conflict = || {
        let mut app = app();
        app.modal = None;
        for d in app.data.values_mut() {
            d.config.update.resolver = Some("claude".into());
        }
        let name = app.selected_clone().unwrap().name.clone();
        let task = Task::Update {
            name: name.clone(),
            step: UpdateStep::Run,
        };
        let id = match app.spawn(task, After::Nothing).first() {
            Some(Effect::Spawn { id, .. }) => *id,
            other => panic!("{other:?}"),
        };
        app.modal = None;
        app.on_msg(Msg::Done(
            id,
            Ok(Outcome::Updated(Some(Update::Conflict {
                base: "origin/main".into(),
                strategy: Strategy::Rebase,
                files: vec!["src/table.go".into()],
            }))),
        ));
        (app, name)
    };
    let (mut app, name) = conflict();
    let (s, _) = render(&mut app, 120, 40);
    assert!(
        s.contains("Resolve with Claude") || s.contains("resolve with Claude"),
        "{s}"
    );
    assert!(s.contains("src/table.go"), "{s}");
    let fx = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::Resolve { name: n, .. }] if *n == name),
        "Enter resolves: {fx:?}"
    );
    let (mut app, _) = conflict();
    let fx = key(&mut app, KeyCode::Esc);
    assert!(fx.is_empty() && app.modal.is_none(), "Esc leaves it stopped");
}

// ---- diff view ---------------------------------------------------------

const DIFF: &str = "\
diff --git a/apps/web/src/session.ts b/apps/web/src/session.ts
index 1111111..2222222 100644
--- a/apps/web/src/session.ts
+++ b/apps/web/src/session.ts
@@ -1,6 +1,7 @@ import
 import { cookies } from \"next/headers\";
-import { verify } from \"./jwt\";
+import { verify, refresh } from \"./jwt\";
 
-const MAX_AGE = 60 * 60 * 24;
+const MAX_AGE = 60 * 60 * 24 * 7;
+const REFRESH = 60 * 60;
 export const COOKIE = \"session\";
diff --git a/proto/orch/vm.proto b/proto/orch/vm.proto
index 3333333..4444444 100644
--- a/proto/orch/vm.proto
+++ b/proto/orch/vm.proto
@@ -10,3 +10,4 @@ message Vm {
   string id = 1;
+  string cron = 2;
 }
diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml
index 5555555..6666666 100644
--- a/pnpm-lock.yaml
+++ b/pnpm-lock.yaml
@@ -1 +1 @@
-lockfileVersion: '6.0'
+lockfileVersion: '9.0'
";

/// Opens the diff view on `fix-race` with a fixed patch, highlighting done.
fn diff_app() -> App {
    let mut app = app();
    key(&mut app, KeyCode::Down);
    let effects = key(&mut app, KeyCode::Char('v'));
    let Some(Effect::LoadDiff { root, name }) = effects.first().cloned() else {
        panic!("v asks for the diff: {effects:?}");
    };
    let diff = clove_core::CloneDiff {
        base: "origin/main".into(),
        merge_base: "abc".into(),
        patch: DIFF.into(),
        truncated: false,
        skipped: vec![],
        attrs: vec![],
        packages: vec![clove_core::diff::Package {
            dir: "apps/web".into(),
            name: "@acme/web".into(),
            manifest: "package.json".into(),
        }],
    };
    let data = std::sync::Arc::new(crate::diffview::DiffData::new(diff));
    let (tx, _rx) = std::sync::mpsc::channel();
    let hl = crate::diffview::highlight(data.clone(), tx);
    while !hl.finished() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    app.on_msg(Msg::Diff {
        root,
        name,
        result: Ok((data, hl)),
    });
    app
}

#[test]
fn diff_view_split() {
    let mut app = diff_app();
    let (s, _) = render(&mut app, 140, 30);
    insta::assert_snapshot!(s);
}

#[test]
fn diff_view_unified_grouped_with_a_lockfile_opened() {
    let mut app = diff_app();
    key(&mut app, KeyCode::Char('s'));
    key(&mut app, KeyCode::Char('g'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("▸ ◆ apps/web"), "{s}");
    assert!(s.contains("lockfile · z shows it"), "{s}");
    // The lockfile sits in the repository root's group, first: open the
    // group, step onto the file, unfold it.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('z'));
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);
    assert!(s.contains("lockfileVersion: '9.0'"), "{s}");
    assert!(key(&mut app, KeyCode::Esc).is_empty());
    assert!(app.modal.is_none());
}

/// Every scroll position, in every mode, with the wheel and the keys: the
/// view must never panic, whatever row (a gap between files, say) is on top.
#[test]
fn diff_view_survives_every_scroll_position() {
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    for keys in [&[][..], &['g'], &['s'], &['s', 'g', 'w'], &['o', 'g', 'f']] {
        let mut app = diff_app();
        for &c in keys {
            key(&mut app, KeyCode::Char(c));
        }
        let (_, buf) = render(&mut app, 100, 18);
        // Every row on top, gaps between files included.
        for top in 0..120 {
            if let Some(crate::model::Modal::Diff(v)) = &mut app.modal {
                v.top = top;
            }
            render(&mut app, 100, 18);
            key(&mut app, KeyCode::Char('j'));
            render(&mut app, 100, 18);
        }
        for _ in 0..60 {
            for (x, y) in [(60, 10), (5, 10), (60, 1), (60, 17)] {
                app.on_input(TermEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: x,
                    row: y,
                    modifiers: KeyModifiers::NONE,
                }));
            }
            render(&mut app, 100, 18);
        }
        for c in [
            KeyCode::End,
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char(' '),
            KeyCode::Char('z'),
        ] {
            key(&mut app, c);
            render(&mut app, 100, 18);
        }
        for _ in 0..400 {
            app.on_input(TermEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 60,
                row: 10,
                modifiers: KeyModifiers::NONE,
            }));
            render(&mut app, 100, 18);
        }
        assert!(
            matches!(app.modal, Some(crate::model::Modal::Diff(_))),
            "still open after {keys:?}"
        );
        let _ = buf;
    }
}

/// Hovering a panel of the diff view lights up nothing but a file row: the
/// panels scroll, they are not buttons.
#[test]
fn diff_view_hover_marks_only_rows() {
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    let mut app = diff_app();
    render(&mut app, 120, 24);
    let mv = |app: &mut App, column, row| {
        app.on_input(TermEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    };
    // Over diff text: nothing turns green.
    mv(&mut app, 80, 12);
    let (s, buf) = render(&mut app, 120, 24);
    let (x, y) = find(&s, "export const COOKIE");
    assert_ne!(buf[(x, y)].fg, theme::SAGE, "{s}");
    // Over a file row: that row is highlighted, the next one is not.
    let (x, y) = find(&s, "vm.proto");
    mv(&mut app, x, y);
    let (s, buf) = render(&mut app, 120, 24);
    assert_eq!(buf[(x, y)].fg, theme::SAGE, "{s}");
    let (x2, y2) = find(&s, "pnpm-lock.yaml");
    assert_ne!(buf[(x2, y2)].fg, theme::SAGE, "{s}");
}

/// The file list and the diff are a split like the main screen's: } widens
/// the list, = puts it back, and the border can be dragged.
#[test]
fn diff_view_panels_resize() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut app = diff_app();
    let list_right = |s: &str| {
        let line = s.lines().find(|l| l.contains("╭ files")).unwrap();
        line.chars().position(|c| c == '╮').unwrap()
    };
    let (s, _) = render(&mut app, 120, 24);
    let start = list_right(&s);
    assert_eq!(key(&mut app, KeyCode::Char('}')), vec![Effect::SaveLayout]);
    let (s, _) = render(&mut app, 120, 24);
    assert_eq!(list_right(&s), start + 2);
    key(&mut app, KeyCode::Char('='));
    let (s, _) = render(&mut app, 120, 24);
    assert_eq!(list_right(&s), start);
    // Drag the border 6 columns to the right.
    let y = 10;
    let ev = |kind, column| {
        TermEvent::Mouse(MouseEvent {
            kind,
            column,
            row: y,
            modifiers: KeyModifiers::NONE,
        })
    };
    let x = start as u16;
    app.on_input(ev(MouseEventKind::Down(MouseButton::Left), x));
    app.on_input(ev(MouseEventKind::Drag(MouseButton::Left), x + 6));
    let saved = app.on_input(ev(MouseEventKind::Up(MouseButton::Left), x + 6));
    assert_eq!(saved, vec![Effect::SaveLayout]);
    let (s, _) = render(&mut app, 120, 24);
    assert_eq!(list_right(&s), start + 6, "{s}");
    assert!(matches!(app.modal, Some(crate::model::Modal::Diff(_))));
}

#[test]
fn timings_view() {
    use clove_core::Timing;
    use clove_core::stats::Created;
    let mut app = app();
    let made = |name: &str, ago: u64, steps: &[(&str, f64)], total: f64| Created {
        at: app.now_unix.saturating_sub(ago),
        name: name.into(),
        branch: Some(name.into()),
        base: "origin/main".into(),
        golden_generation: 3,
        total_ms: total,
        timings: steps
            .iter()
            .map(|(s, ms)| Timing {
                step: s.to_string(),
                ms: *ms,
            })
            .collect(),
        failed_steps: vec![],
    };
    let created = vec![
        made(
            "feat-login",
            60,
            &[("mount", 950.0), ("checkout", 800.0), ("setup mise-trust", 44.0)],
            2330.0,
        ),
        made(
            "fix-race",
            3600,
            &[("mount", 890.0), ("checkout", 840.0), ("setup mise-trust", 235.0)],
            2520.0,
        ),
        made(
            "spike-cache",
            86_400,
            &[
                ("mount", 700.0),
                ("checkout", 1300.0),
                ("setup direnv", 24_880.0),
                ("setup pnpm", 3760.0),
            ],
            32_130.0,
        ),
    ];
    let root = app.root().unwrap();
    app.data.get_mut(&root).unwrap().created = created;
    key(&mut app, KeyCode::Char('t'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("clove itself"), "{s}");
    insta::assert_snapshot!(s);
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

fn upgrade_status(latest: &str, current: &str) -> Box<clove_core::upgrade::Status> {
    Box::new(clove_core::upgrade::Status {
        current: current.into(),
        available: clove_core::upgrade::newer(latest, current),
        latest: Some(clove_core::upgrade::Release {
            version: latest.into(),
            url: String::new(),
            notes: String::new(),
            published_at: None,
        }),
        checked_at: NOW,
        error: None,
        upgrade_error: None,
        cli: clove_core::upgrade::Source::Brew,
        cli_path: None,
    })
}

#[test]
fn a_newer_clove_shows_in_the_footer_and_k_upgrades() {
    let mut a = app();
    let (s, _) = render(&mut a, 120, 32);
    assert!(!s.contains("upgrade"), "no badge before a check");
    // K with nothing known asks GitHub now.
    assert!(matches!(
        key(&mut a, KeyCode::Char('K')).as_slice(),
        [Effect::CheckUpgrade { force: true }]
    ));
    a.on_msg(Msg::Upgrade {
        status: upgrade_status("0.9.0", "0.1.0"),
        forced: true,
    });
    let (s, _) = render(&mut a, 120, 32);
    let footer = s.lines().last().unwrap();
    assert!(footer.contains("↑ clove 0.9.0 K upgrade"), "{footer}");
    // Clicking the badge is K: it starts the upgrade job with its progress view.
    let (x, y) = find(&s, "↑ clove 0.9.0");
    let fx = click(&mut a, x, y);
    assert!(matches!(fx.as_slice(), [Effect::Spawn { root: Some(_), .. }]));
    assert!(matches!(a.modal, Some(Modal::Job(_))));
    let id = a.jobs.last().unwrap().id;
    a.on_msg(Msg::Done(
        id,
        Ok(Outcome::Upgraded(clove_core::upgrade::Upgraded {
            from: "0.1.0".into(),
            to: Some("0.9.0".into()),
            app: false,
            app_pending: None,
            app_ready: None,
        })),
    ));
    a.modal = None;
    let (s, _) = render(&mut a, 120, 32);
    assert!(
        s.lines()
            .last()
            .unwrap()
            .contains("clove 0.9.0 installed · restart to use it")
    );
    // Once installed, K doesn't upgrade again.
    assert!(key(&mut a, KeyCode::Char('K')).is_empty());
}

#[test]
fn an_up_to_date_check_says_so() {
    let mut a = app();
    a.on_msg(Msg::Upgrade {
        status: upgrade_status("0.1.0", "0.1.0"),
        forced: true,
    });
    assert!(a.toasts.iter().any(|t| t.text == "clove 0.1.0 is up to date"));
    let (s, _) = render(&mut a, 120, 32);
    assert!(!s.contains("upgrade"));
}

#[test]
fn mark_several_and_remove_them_together() {
    let mut app = app_with_worktrees();
    // Space marks the selected row; again unmarks it.
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char(' '));
    assert!(app.list.marks.is_empty());
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.list.marks.len(), 3);
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("3 marked") && s.contains("d remove marked"), "{s}");
    let row = s.lines().find(|l| l.contains("feat-login")).unwrap();
    assert!(row.contains("✓● feat-login"), "{s}");

    key(&mut app, KeyCode::Char('d'));
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!("no remove dialog");
    };
    let names: Vec<&str> = f.batch.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["feat-login", "spike-cache", "app-docs"]);
    assert!(
        f.delete_branch && !f.force,
        "branches go; dirty ones stay unless forced"
    );
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);

    // One job each, so one failing doesn't stop the rest; the dirty one
    // stays without force; marks clear.
    let fx = key(&mut app, KeyCode::Enter);
    assert_eq!(fx.len(), 2, "{fx:?}");
    assert!(app.list.marks.is_empty());
    let tasks: Vec<&Task> = app.jobs.iter().map(|j| &j.task).collect();
    match &tasks[..] {
        [
            Task::Remove { name, opts },
            Task::RemoveWorktree {
                path,
                delete_branch,
                force,
                ..
            },
        ] => {
            assert_eq!(name, "spike-cache");
            assert!(opts.delete_branch && !opts.force);
            assert_eq!(path, &PathBuf::from("/work/app-docs"));
            assert!(*delete_branch && !*force);
        }
        t => panic!("{t:?}"),
    }
    // A failure is reported for that one only.
    let id = app.jobs[0].id;
    app.on_msg(Msg::Done(id, Err("`spike-cache` is busy".into())));
    assert!(app.toasts.iter().any(|t| t.text.contains("busy")));
    assert!(app.busy_worktree(&PathBuf::from("/work/app-docs")).is_some());

    // With force, the dirty one goes too.
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    let fx = key(&mut app, KeyCode::Char('y'));
    assert_eq!(fx.len(), 2, "{fx:?}");
    let n = app.jobs.len();
    assert!(
        app.jobs[n - 2..]
            .iter()
            .all(|j| matches!(&j.task, Task::Remove { opts, .. } if opts.force))
    );
}

#[test]
fn esc_unmarks_and_remove_without_marks_is_unchanged() {
    let mut app = app();
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Esc);
    assert!(app.list.marks.is_empty());
    assert!(app.exit.is_none() && !app.quitting, "esc only unmarked");
    key(&mut app, KeyCode::Char('d'));
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!("no remove dialog");
    };
    assert!(f.batch.is_empty());
    assert_eq!(f.name, "feat-login");
    // Cancelling keeps marks; switching repo drops them.
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.list.marks.len(), 1);
    key(&mut app, KeyCode::Tab);
    assert!(app.list.marks.is_empty());
}

#[test]
fn removing_marked_ones_you_are_in_leaves_first() {
    let mut app = app_with_worktrees();
    app.start_dir = "/work/app.clove/fix-race/app".into();
    app.integrated = true;
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char('d'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("you're in one of them"), "{s}");
    // Untick "also delete their branches".
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char(' '));
    let fx = key(&mut app, KeyCode::Char('y'));
    assert!(fx.is_empty(), "nothing runs in the TUI: {fx:?}");
    match &app.exit {
        Some(Exit::CdThen(root, args)) => {
            assert_eq!(root, &PathBuf::from("/work/app"));
            assert_eq!(
                args.join(" "),
                "rm --keep-branch fix-race spike-cache /work/app-docs"
            );
        }
        e => panic!("{e:?}"),
    }
}

// ---- forks and checkpoints -----------------------------------------------

fn fork(name: &str, from: &str, branch: &str, at: u64) -> CloneInfo {
    let mut c = clone(name, Some(branch), true);
    c.forked_from = Some(from.into());
    c.created_at = NOW - 3600 + at;
    c
}

/// feat-login with three forks (one a fork of a fork), spike-cache with four
/// (folded: more than three), and the rest as in `clones()`.
fn forked_clones() -> Vec<CloneInfo> {
    let mut v = clones();
    let mut a = fork("feat-login-a", "feat-login", "feat/login-a", 1);
    a.checkpoints = 2;
    v.push(a);
    v.push(fork("feat-login-b", "feat-login", "feat/login-b", 2));
    v.push(fork("feat-login-a-a", "feat-login-a", "feat/login-a-a", 3));
    for (i, s) in ["a", "b", "c", "d"].iter().enumerate() {
        v.push(fork(
            &format!("spike-cache-{s}"),
            "spike-cache",
            &format!("spike/cache-{s}"),
            10 + i as u64,
        ));
    }
    v
}

fn listed(app: &App) -> Vec<String> {
    app.visible().iter().map(|c| c.name.clone()).collect()
}

fn checkpoint(id: &str, ago: u64, auto: bool) -> clove_core::CheckpointInfo {
    clove_core::CheckpointInfo {
        meta: clove_core::CheckpointMeta {
            id: id.into(),
            clone: "feat-login-a".into(),
            created_at: NOW - ago,
            created_ms: 0,
            head: None,
            branch: None,
            auto,
            took_ms: 40.0,
        },
        own_bytes: 3 * 1024 * 1024,
    }
}

#[test]
fn forks_list_as_a_tree_under_their_parent() {
    let mut app = app_with(true, forked_clones());
    assert_eq!(
        listed(&app),
        [
            "feat-login",
            "feat-login-a",
            "feat-login-a-a",
            "feat-login-b",
            "fix-race",
            "spike-cache",
            "pierre-onboarding-flow",
            "detached"
        ],
        "forks under their parent; spike-cache's four are folded"
    );
    // The fork of a fork, with checkpoints: the detail says where it came from.
    key(&mut app, KeyCode::Down);
    let (s, _) = render(&mut app, 160, 26);
    insta::assert_snapshot!(s);
    assert!(s.contains("├─ feat-login-a"), "{s}");
    assert!(s.contains("│  └─ feat-login-a-a"), "{s}");
    assert!(s.contains("└─ feat-login-b"), "{s}");
    assert!(s.contains("spike-cache +4 forks"), "{s}");
    assert!(s.contains("forked  from feat-login"), "{s}");
    assert!(s.contains("forks   1 fork"), "{s}");
    assert!(s.contains("saved   2 checkpoints"), "{s}");
    assert!(
        s.contains("b rewind"),
        "the rewind hint shows with checkpoints: {s}"
    );
    // A parent with no checkpoints: no rewind hint, no "0 checkpoints".
    key(&mut app, KeyCode::Up);
    let (s, _) = render(&mut app, 160, 26);
    assert!(!s.contains("b rewind") && !s.contains("checkpoint"), "{s}");
    assert!(!s.contains("forked  from"), "{s}");
    assert!(s.contains("forks   3 forks"), "{s}");
}

#[test]
fn a_repo_without_forks_or_checkpoints_renders_as_before() {
    let mut app = app();
    assert!(!app.has_forks());
    assert!(app.tree().iter().all(|r| r.depth == 0 && r.forks == 0));
    let (plain, _) = render(&mut app, 160, 26);
    // A gone parent leaves a plain clone: still no tree.
    let mut v = clones();
    v[2].forked_from = Some("removed-long-ago".into());
    let mut orphan = app_with(true, v);
    let (s, _) = render(&mut orphan, 160, 26);
    assert_eq!(s, plain);
    // Checkpoints on a clone that isn't selected change nothing on screen.
    let mut v = clones();
    v[3].checkpoints = 2;
    let mut saved = app_with(true, v);
    let (s, _) = render(&mut saved, 160, 26);
    assert_eq!(s, plain);
    // Left, right and * do nothing without forks.
    key(&mut app, KeyCode::Down);
    for k in [KeyCode::Left, KeyCode::Right, KeyCode::Char('*')] {
        key(&mut app, k);
        assert_eq!(app.list.selected, 1);
    }
}

#[test]
fn left_right_and_star_fold_and_unfold_forks() {
    let mut app = app_with(true, forked_clones());
    let at = |app: &App| app.selected_clone().unwrap().name.clone();
    // → on folded spike-cache unfolds it; ← folds it again.
    while at(&app) != "spike-cache" {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Right);
    assert!(listed(&app).contains(&"spike-cache-d".to_string()));
    assert_eq!(at(&app), "spike-cache", "unfolding stays put");
    // → again steps into its first fork; ← from a fork goes to its parent.
    key(&mut app, KeyCode::Right);
    assert_eq!(at(&app), "spike-cache-a");
    key(&mut app, KeyCode::Left);
    assert_eq!(at(&app), "spike-cache");
    key(&mut app, KeyCode::Left);
    assert!(!listed(&app).contains(&"spike-cache-a".to_string()));
    let (s, _) = render(&mut app, 120, 24);
    assert!(s.contains("spike-cache +4 forks"), "{s}");
    // ← on an open parent folds it, though small.
    key(&mut app, KeyCode::Home);
    key(&mut app, KeyCode::Left);
    assert_eq!(listed(&app).len(), 5);
    let (s, _) = render(&mut app, 120, 24);
    assert!(s.contains("feat-login +3 forks"), "{s}");
    // * opens everything; again folds everything, keeping the selection.
    key(&mut app, KeyCode::Char('*'));
    assert_eq!(listed(&app).len(), 12);
    let (s, _) = render(&mut app, 120, 24);
    insta::assert_snapshot!(s);
    while at(&app) != "feat-login-a-a" {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Char('*'));
    assert_eq!(listed(&app).len(), 5);
    assert_eq!(
        at(&app),
        "feat-login",
        "a folded-away row hands the selection to its root"
    );
}

#[test]
fn c_checkpoints_a_clone_and_still_adopts_a_worktree() {
    let mut app = app_with_worktrees();
    let fx = key(&mut app, KeyCode::Char('c'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(&app.job(id).unwrap().task, Task::Checkpoint { name } if name == "feat-login"));
    assert_eq!(app.busy("feat-login").unwrap().verb(), "checkpointing");
    let mut cp = checkpoint("cp-1", 0, false);
    cp.meta.clone = "feat-login".into();
    app.on_msg(Msg::Done(id, Ok(Outcome::Checkpointed(cp))));
    assert!(
        app.toasts
            .iter()
            .any(|t| t.text == "checkpoint cp-1 of feat-login in 40ms"),
        "{:?}",
        app.toasts
    );
    // On a plain worktree, c is still "make it a clone".
    key(&mut app, KeyCode::End);
    key(&mut app, KeyCode::Char('c'));
    assert!(matches!(app.modal, Some(Modal::Adopt(_))));
}

#[test]
fn b_picks_a_checkpoint_and_offers_force_when_in_use() {
    let mut app = app_with(true, forked_clones());
    // No checkpoints: says how to make one.
    key(&mut app, KeyCode::Char('b'));
    assert!(app.modal.is_none());
    assert!(app.toasts.iter().any(|t| t.text.contains("c makes one")));
    key(&mut app, KeyCode::Down);
    let fx = key(&mut app, KeyCode::Char('b'));
    assert_eq!(
        fx,
        vec![Effect::LoadCheckpoints {
            root: "/work/app".into(),
            name: "feat-login-a".into()
        }]
    );
    app.on_msg(Msg::Checkpoints {
        root: "/work/app".into(),
        name: "feat-login-a".into(),
        result: Ok(vec![
            checkpoint("before-rewind", 120, true),
            checkpoint("cp-2", 600, false),
            checkpoint("cp-1", 7200, false),
        ]),
    });
    key(&mut app, KeyCode::Down);
    app.toasts.clear();
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!("rewind_picker", s);
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::Rewind { name, id, force: false } if name == "feat-login-a" && id == "cp-2"
    ));
    assert!(app.modal.is_none());
    // Refused: in use. The dialog names who and offers force.
    let user = |command: &str, pid| clove_core::backend::VolumeUser {
        pid,
        command: command.into(),
        ports: vec![],
    };
    let busy = clove_core::Refusal::Busy {
        users: vec![user("zsh", 4120), user("node", 4188)],
    };
    app.on_msg(Msg::Done(
        id,
        Err(anyhow::Error::new(busy).context("rewind").into()),
    ));
    let Some(Modal::Rewind(v)) = &app.modal else {
        panic!("no in-use dialog: {:?}", app.toasts)
    };
    assert_eq!(
        v.busy,
        Some((
            "cp-2".to_string(),
            vec!["zsh (pid 4120)".to_string(), "node (pid 4188)".to_string()]
        ))
    );
    assert!(app.toasts.iter().all(|t| t.kind != ToastKind::Err));
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!("rewind_in_use", s);
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::Rewind { id, force: true, .. } if id == "cp-2"
    ));
}

#[test]
fn f_forks_with_a_prefilled_free_name() {
    let mut app = app_with(true, forked_clones());
    let fx = key(&mut app, KeyCode::Char('f'));
    assert_eq!(fx, vec![Effect::LoadRefs]);
    let Some(Modal::Fork(f)) = &app.modal else {
        panic!("no fork form")
    };
    assert_eq!(f.name.text, "feat-login-c", "-a and -b are taken");
    // Its branch exists already: the prefill moves on, as `clove fork` would.
    let mut r = refs();
    r.push(GitRef {
        name: "feat/login-c".into(),
        kind: RefKind::Local,
        date: 0,
        subject: String::new(),
    });
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: r,
        candidates: candidates(),
    });
    let Some(Modal::Fork(f)) = &app.modal else {
        panic!()
    };
    assert_eq!(f.name.text, "feat-login-d");
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!("fork_form", s);
    // A taken name is refused in place.
    key(&mut app, KeyCode::Backspace);
    typed(&mut app, "b");
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.modal, Some(Modal::Fork(_))));
    assert!(app.toasts.iter().any(|t| t.text.contains("already exists")));
    key(&mut app, KeyCode::Backspace);
    typed(&mut app, "spike");
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::Fork { from, name } if from == "feat-login" && name == "feat-login-spike"
    ));
    assert_eq!(app.busy("feat-login").unwrap().verb(), "forking");
    // Done: the new fork is selected once it lists, its lineage unfolded.
    let mut v = forked_clones();
    let new = fork("feat-login-spike", "feat-login", "feat/login-spike", 30);
    app.on_msg(Msg::Done(id, Ok(Outcome::Forked(new.clone()))));
    v.push(new);
    let n = v.len();
    app.apply_data(data("/work/app", status(true, n), v));
    assert_eq!(app.selected_clone().unwrap().name, "feat-login-spike");
}

#[test]
fn removing_a_parent_offers_its_forks_deepest_first() {
    let mut app = app_with(true, forked_clones());
    key(&mut app, KeyCode::Char('d'));
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!("no remove dialog")
    };
    assert_eq!(f.forks, ["feat-login-a-a", "feat-login-a", "feat-login-b"]);
    assert!(f.remove_forks, "on by default");
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!("remove_with_forks", s);
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    match &app.job(id).unwrap().task {
        Task::RemoveTree { name, forks, opts } => {
            assert_eq!(name, "feat-login");
            assert_eq!(forks, &["feat-login-a-a", "feat-login-a", "feat-login-b"]);
            assert!(opts.delete_branch);
        }
        t => panic!("{t:?}"),
    }
    // Every row of the lineage shows it is going.
    assert!(app.busy("feat-login-a-a").is_some() && app.busy("feat-login").is_some());
    app.on_msg(Msg::Done(id, Ok(Outcome::Removed)));
    assert!(
        app.toasts
            .iter()
            .any(|t| t.text == "removed feat-login and its 3 forks"),
        "{:?}",
        app.toasts
    );

    // Unticked: the parent goes alone and its forks stay.
    let mut app = app_with(true, forked_clones());
    key(&mut app, KeyCode::Char('d'));
    for _ in 0..3 {
        key(&mut app, KeyCode::Up);
    }
    let Some(Modal::Remove(f)) = &app.modal else {
        panic!()
    };
    assert_eq!(f.focused(), RemoveItem::Forks);
    key(&mut app, KeyCode::Char(' '));
    let (s, _) = render(&mut app, 120, 30);
    assert!(
        s.contains("[ ] also remove 3 forks") && s.contains("stay, as clones of their own"),
        "{s}"
    );
    let fx = key(&mut app, KeyCode::Char('y'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(&app.job(id).unwrap().task, Task::Remove { name, .. } if name == "feat-login"));
}

#[test]
fn ctrl_r_reloads_and_rechecks_prs() {
    let mut app = app();
    let fx = app.on_input(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('r'),
        KeyModifiers::CONTROL,
    )));
    assert_eq!(fx, vec![Effect::Load, Effect::CheckPrs { force: true }]);
}

#[test]
fn rename_dialog() {
    let mut app = app();
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: refs(),
        candidates: candidates(),
    });
    // feat-login is on feat/login, named after it and only local.
    key(&mut app, KeyCode::Char('N'));
    let Some(Modal::Rename(f)) = &app.modal else {
        panic!("no rename dialog");
    };
    assert_eq!(f.input.text, "feat-login", "prefilled with the current name");
    key(&mut app, KeyCode::Char('u'));
    app.on_input(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )));
    typed(&mut app, "feat/sign-in");
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!(s);
    assert!(s.contains("/work/app.clove/feat-sign-in/app"), "{s}");
    assert!(s.contains("branch feat/login → feat/sign-in"), "{s}");

    // An existing clone's name can't be taken.
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("fix-race");
    let n = app.jobs.len();
    assert!(key(&mut app, KeyCode::Enter).is_empty());
    assert_eq!(app.jobs.len(), n);
    assert!(app.toasts.iter().any(|t| t.text.contains("already exists")));

    // Keep the branch, then rename.
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("sign-in");
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Char(' '));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("[x] keep the branch's name"), "{s}");
    assert!(s.contains("branch feat/login stays"), "{s}");
    let fx = key(&mut app, KeyCode::Enter);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]));
    assert!(app.modal.is_none());
    let job = app.jobs.last().unwrap();
    match &job.task {
        Task::Rename {
            name,
            to,
            keep_branch,
            force,
        } => {
            assert_eq!((name.as_str(), to.as_str()), ("feat-login", "sign-in"));
            assert!(*keep_branch && !*force);
        }
        t => panic!("{t:?}"),
    }
    assert_eq!(job.verb(), "renaming");

    let id = job.id;
    let renamed = clove_core::Renamed {
        from: "feat-login".into(),
        old_path: "/work/app.clove/feat-login/app".into(),
        old_branch: Some("feat/login".into()),
        branch_renamed: false,
        branch_note: None,
        clone: clone("sign-in", Some("feat/login"), true),
    };
    let fx = app.on_msg(Msg::Done(id, Ok(Outcome::Renamed(Box::new(renamed)))));
    assert_eq!(fx, vec![Effect::Load]);
    assert!(
        app.toasts
            .iter()
            .any(|t| t.text == "renamed feat-login to sign-in")
    );
    let mut list = clones();
    list[0] = clone("sign-in", Some("feat/login"), true);
    app.apply_data(data("/work/app", status(true, list.len()), list));
    assert_eq!(app.selected_clone().unwrap().name, "sign-in");
}

#[test]
fn rename_keeps_a_pushed_or_unrelated_branch() {
    let mut app = app();
    app.on_msg(Msg::Refs {
        root: "/work/app".into(),
        refs: refs(),
        candidates: candidates(),
    });
    let preview = |app: &App| {
        let Some(Modal::Rename(f)) = &app.modal else {
            panic!()
        };
        app.rename_preview(f).0.join("\n")
    };
    // fix/race is on origin.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('N'));
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("race");
    assert!(preview(&app).contains("branch fix/race stays: it was pushed"));
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
    // pierre-onboarding-flow is on pierre/onboarding-flow-v2: not named after it.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('N'));
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("onboarding");
    assert!(preview(&app).contains("isn't named after the clone"));
    // The same name is no rename; the button stays off.
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("pierre-onboarding-flow");
    let n = app.jobs.len();
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.jobs.len(), n);
}

#[test]
fn rename_buttons_are_clickable() {
    let mut app = app();
    key(&mut app, KeyCode::Char('N'));
    let Some(Modal::Rename(f)) = &mut app.modal else {
        panic!()
    };
    f.input.set("login");
    let (s, _) = render(&mut app, 120, 30);
    let (x, y) = find(&s, "force: rename even if in use");
    click(&mut app, x, y);
    let Some(Modal::Rename(f)) = &app.modal else {
        panic!()
    };
    assert!(f.force && f.focus == RenameItem::Force);
    let (s, _) = render(&mut app, 120, 30);
    let (x, y) = find(&s, "rename    cancel");
    let fx = click(&mut app, x, y);
    assert!(matches!(&fx[..], [Effect::Spawn { .. }]), "{fx:?}");
    assert!(matches!(
        &app.jobs.last().unwrap().task,
        Task::Rename { force: true, .. }
    ));
}

// ---- processes ---------------------------------------------------------

fn proc(
    pid: i32,
    label: &str,
    app: Option<&str>,
    via: Option<&str>,
    ports: &[u16],
    age: u64,
) -> clove_core::CloneProcess {
    clove_core::CloneProcess {
        pid,
        ppid: 1,
        command: label.split(' ').next().unwrap().into(),
        label: label.into(),
        args: format!("{label} --flag"),
        app: app.map(String::from),
        via: via.map(String::from),
        ports: ports.to_vec(),
        age_secs: Some(age),
        keep: None,
        helper: false,
    }
}

fn scanned(app: &mut App) {
    let mut fsm = proc(700, "git fsmonitor", None, None, &[], 86_400);
    fsm.args = "git fsmonitor--daemon run --detach".into();
    fsm.helper = true;
    let mut me = proc(4100, "zsh", Some("Ghostty"), None, &[], 7200);
    me.keep = Some("it runs clove".into());
    let procs: Procs = [
        (
            "feat-login".to_string(),
            vec![
                me,
                proc(4120, "zsh", Some("Ghostty"), Some("claude"), &[], 3600),
                proc(4188, "node", Some("Ghostty"), Some("claude"), &[3000, 9229], 600),
            ],
        ),
        ("fix-race".to_string(), vec![fsm]),
        ("detached".to_string(), vec![]),
    ]
    .into_iter()
    .collect();
    app.on_msg(Msg::Procs {
        root: "/work/app".into(),
        result: Ok(procs),
    });
}

#[test]
fn in_use_clones_show_their_processes() {
    let mut app = app();
    app.service = Some(true);
    scanned(&mut app);
    let (s, _) = render(&mut app, 160, 28);
    insta::assert_snapshot!("procs_in_detail", s);
    assert!(s.contains("◉ feat-login"), "in-use marker:\n{s}");
    assert!(s.contains("● pierre-onboarding-flow"), "idle clone keeps its dot");
    assert!(
        s.contains("● fix-race"),
        "only a helper (fsmonitor): not in use:\n{s}"
    );
    // "p lists" in the detail is a button.
    let (x, y) = find(&s, "p lists");
    click(&mut app, x, y);
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.name == "feat-login"));
}

#[test]
fn p_lists_processes_and_stops_one_after_asking() {
    let mut app = app();
    scanned(&mut app);
    // feat-login is selected: the scan's age is reset so the list opens fresh.
    let fx = key(&mut app, KeyCode::Char('p'));
    assert!(fx.is_empty());
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.name == "feat-login"));
    assert_eq!(app.poll.procs_ms, None);
    // The shell running clove is kept: x on it says so instead of asking.
    key(&mut app, KeyCode::Char('x'));
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm.is_none()));
    assert!(app.toasts.iter().any(|t| t.text.contains("it runs clove")));
    app.toasts.clear();
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!("procs_list", s);
    // Its keys are in the dialog, and clickable: X asks to stop them all.
    let (x, y) = find(&s, "X stop all");
    click(&mut app, x, y);
    assert!(
        matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm == Some(None)),
        "{:?}",
        app.modal
    );
    key(&mut app, KeyCode::Esc);
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm.is_none()));
    key(&mut app, KeyCode::Char('x'));
    let (s, _) = render(&mut app, 120, 28);
    insta::assert_snapshot!("procs_confirm", s);
    let fx = key(&mut app, KeyCode::Enter);
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::StopProcs { name, pids: Some(p), kill: false } if name == "feat-login" && p == &vec![4188]
    ));
    // Back on the list, which rescans once the stop is done.
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm.is_none()));
    app.poll.procs_ms = Some(app.now_ms);
    app.on_msg(Msg::Done(
        id,
        Ok(Outcome::Stopped(clove_core::Stopped {
            stopped: vec![4188],
            ..Default::default()
        })),
    ));
    assert_eq!(app.poll.procs_ms, None);
    assert!(app.toasts.iter().any(|t| t.text == "stopped 1 process"));
}

#[test]
fn stop_all_asks_and_k_forces() {
    let mut app = app();
    scanned(&mut app);
    key(&mut app, KeyCode::Char('p'));
    key(&mut app, KeyCode::Char('X'));
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm == Some(None)));
    // Esc backs out of the question, not the list.
    key(&mut app, KeyCode::Esc);
    assert!(matches!(&app.modal, Some(Modal::Procs(v)) if v.confirm.is_none()));
    key(&mut app, KeyCode::Char('X'));
    let fx = key(&mut app, KeyCode::Char('k'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(
        &app.job(id).unwrap().task,
        Task::StopProcs {
            pids: None,
            kill: true,
            ..
        }
    ));
    // An unmounted clone: nothing to list.
    key(&mut app, KeyCode::Esc);
    app.list.selected = 2;
    key(&mut app, KeyCode::Char('p'));
    assert!(app.modal.is_none());
}

#[test]
fn scans_only_while_focused_and_faster_with_the_list_open() {
    let mut app = app();
    assert!(app.needs_procs(), "first scan right away");
    app.poll.procs_ms = Some(app.now_ms);
    app.now_ms += crate::app::PROCS_OPEN_MS;
    assert!(!app.needs_procs(), "main view: every PROCS_MS");
    key(&mut app, KeyCode::Char('p'));
    app.poll.procs_ms = Some(app.now_ms);
    app.now_ms += crate::app::PROCS_OPEN_MS;
    assert!(app.needs_procs(), "list open: every PROCS_OPEN_MS");
    app.on_input(TermEvent::FocusLost);
    assert!(!app.needs_procs(), "paused without focus");
    app.on_input(TermEvent::FocusGained);
    assert!(app.needs_procs());
    // Other dialogs pause it too.
    app.modal = Some(Modal::Help);
    assert!(!app.needs_procs());
    // ctrl-r rescans now.
    app.modal = None;
    app.poll.procs_ms = Some(app.now_ms);
    app.on_input(TermEvent::Key(KeyEvent::new(
        KeyCode::Char('r'),
        KeyModifiers::CONTROL,
    )));
    assert!(app.needs_procs());
}

#[test]
fn a_clone_removing_when_free_says_what_it_waits_on() {
    let mut cl = clones();
    cl[0].removing_when_free = true;
    let mut app = app_with(true, cl);
    scanned(&mut app);
    let (s, _) = render(&mut app, 160, 28);
    assert!(s.contains("held by zsh, node in Ghostty · p stops"), "{s}");
    key(&mut app, KeyCode::Char('p'));
    let (s, _) = render(&mut app, 120, 28);
    assert!(s.contains("removing when free: it goes once these exit"), "{s}");
}

fn link(
    id: &str,
    source: &str,
    title: &str,
    strength: clove_core::sessions::Strength,
    ago: u64,
) -> clove_core::sessions::Link {
    let src = clove_core::sessions::source(source).unwrap();
    clove_core::sessions::Link {
        session: clove_core::sessions::Session {
            source: source.into(),
            source_label: src.label().into(),
            id: id.into(),
            kind: None,
            parent: None,
            title: title.into(),
            description: None,
            parent_title: None,
            cwd: Some("/work/app.clove/feat-login/app".into()),
            log: "/logs/x.jsonl".into(),
            first_at: 1_000,
            last_at: 1_700_000_000 - ago,
            prompts: 3,
            can_read: true,
            can_resume: true,
            live: None,
        },
        strength,
        why: "ran in it (12 lines)".into(),
    }
}

/// Synthetic sessions linked to feat-login: a maker, a subagent, a codex run.
fn linked(app: &mut App) {
    use clove_core::sessions::Strength;
    app.now_unix = 1_700_000_000;
    let mut sub = link(
        "agent-a1b2c3",
        "claude",
        "Wire the login form",
        Strength::Strong,
        600,
    );
    sub.session.kind = Some("subagent".into());
    sub.session.parent = Some("s-1".into());
    sub.session.description = Some("Wire the login form".into());
    sub.session.parent_title = Some("Login flow".into());
    let mut maker = link("s-1", "claude", "Login flow", Strength::Made, 60);
    maker.why = "ran clove new".into();
    maker.session.live = Some(clove_core::sessions::Live {
        pid: 4242,
        status: Some("busy".into()),
    });
    let codex = link(
        "0199-aaaa",
        "codex",
        "Review the login PR",
        Strength::Medium,
        7200,
    );
    let links: clove_core::sessions::Links = [
        ("feat-login".to_string(), vec![maker, sub, codex]),
        ("fix-race".to_string(), vec![]),
    ]
    .into_iter()
    .collect();
    app.on_msg(Msg::Sessions {
        root: "/work/app".into(),
        result: Ok(links),
    });
}

#[test]
fn a_clone_names_its_agent_sessions() {
    let mut app = app();
    app.service = Some(true);
    linked(&mut app);
    let (s, _) = render(&mut app, 160, 30);
    insta::assert_snapshot!("sessions_in_detail", s);
    // The subagent's description says what the clone is for.
    assert!(s.contains("✻ Wire the login"), "{s}");
    let (x, y) = find(&s, "J lists");
    click(&mut app, x, y);
    assert!(matches!(&app.modal, Some(Modal::Sessions(v)) if v.name == "feat-login"));
}

#[test]
fn j_lists_sessions_and_joins_one() {
    let mut app = app();
    linked(&mut app);
    key(&mut app, KeyCode::Char('J'));
    assert!(matches!(&app.modal, Some(Modal::Sessions(v)) if v.name == "feat-login"));
    assert_eq!(app.poll.sessions_ms, None, "relinks as it opens");
    // The first one still runs: joining it is refused with where it runs.
    let fx = key(&mut app, KeyCode::Enter);
    assert!(fx.is_empty());
    assert!(app.toasts.iter().any(|t| t.text.contains("pid 4242")));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    let (s, _) = render(&mut app, 120, 30);
    insta::assert_snapshot!("sessions_list", s);
    // Its keys are in the dialog, and clickable.
    let (x, y) = find(&s, "⏎ join it here");
    let fx = click(&mut app, x, y);
    assert!(
        matches!(fx.as_slice(), [Effect::Resume { id }] if id == "0199-aaaa"),
        "{fx:?}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

fn suggestions_report() -> clove_core::suggest::Report {
    use clove_core::suggest::*;
    let step = clove_core::Step {
        name: "prisma-generate-packages-api".into(),
        warm: Some("cd packages/api && npx prisma generate".into()),
        setup: Some("cd packages/api && npx prisma generate".into()),
        watch: vec!["packages/api/prisma".into()],
        ..Default::default()
    };
    Report {
        repo: "app".into(),
        sessions: 5,
        clones: 3,
        suggestions: vec![Suggestion {
            name: step.name.clone(),
            kind: classify::Kind::Codegen,
            dir: "packages/api".into(),
            toml: step_toml(&step),
            step,
            confidence: Confidence::High,
            score: 9,
            scope: Scope::Team,
            evidence: Evidence {
                clones: vec!["feat-a".into(), "feat-b".into()],
                sessions: vec![],
                runs: 3,
                early: 1,
                fixes: 2,
                confirmed: 1,
                commands: vec![Counted {
                    text: "npx prisma generate".into(),
                    count: 3,
                }],
                errors: vec![Counted {
                    text: "Error: Cannot find module '.prisma/client/default'".into(),
                    count: 2,
                }],
            },
        }],
        covered: vec![],
        partial: false,
    }
}

#[test]
fn setup_suggestions_list_with_evidence_and_ask_before_adding() {
    let mut app = app();
    assert!(app.needs_suggestions(), "read once at start");
    app.poll.suggest_ms = Some(app.now_ms);
    key(&mut app, KeyCode::Char('I'));
    assert!(matches!(app.modal, Some(Modal::Suggest(_))));
    assert!(app.needs_suggestions(), "opening reads them again");
    app.poll.suggest_loading = true;
    app.on_msg(Msg::Suggestions {
        root: "/work/app".into(),
        result: Ok(suggestions_report()),
    });
    assert!(!app.poll.suggest_loading);
    let (s, _) = render(&mut app, 110, 30);
    assert!(s.contains("prisma-generate-packages-api"), "{s}");
    assert!(s.contains("after ×2 Error: Cannot find module"), "{s}");
    assert!(s.contains("[[add_step]]"), "{s}");
    key(&mut app, KeyCode::Char('a'));
    let (s, _) = render(&mut app, 110, 30);
    assert!(s.contains("add prisma-generate-packages-api to"), "{s}");
    key(&mut app, KeyCode::Char('n'));
    assert!(matches!(&app.modal, Some(Modal::Suggest(v)) if !v.confirm));
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
    let (s, _) = render(&mut app, 140, 30);
    assert!(s.contains("1 suggestion"), "the sidebar shows the count: {s}");
}

#[test]
fn sessions_relink_slowly_and_only_while_focused() {
    let mut app = app();
    assert!(app.needs_sessions(), "first link right away");
    app.poll.sessions_ms = Some(app.now_ms);
    app.now_ms += crate::app::SESSIONS_OPEN_MS;
    assert!(!app.needs_sessions(), "main view: every SESSIONS_MS");
    linked(&mut app);
    key(&mut app, KeyCode::Char('J'));
    app.poll.sessions_ms = Some(app.now_ms);
    app.now_ms += crate::app::SESSIONS_OPEN_MS;
    assert!(app.needs_sessions(), "list open: every SESSIONS_OPEN_MS");
    app.on_input(TermEvent::FocusLost);
    assert!(!app.needs_sessions());
}

/// Whether the view showing now binds `k`, in the table its key handler reads.
fn bound(app: &App, k: KeyEvent) -> bool {
    use crate::keys::{ASK, find};
    use crate::modals::{
        close, doctor, fork, gc, help, job, log, new, procs, remove, rename, resolve, rewind, sessions,
        settings, stats, trash,
    };
    match &app.modal {
        None if app.list.filtering => find(crate::list::FILTER, k).is_some(),
        None => find(crate::list::MAIN, k).is_some(),
        Some(Modal::Help) => find(help::KEYS, k).is_some(),
        Some(Modal::New(_)) => find(new::KEYS, k).is_some(),
        Some(Modal::Remove(_)) => find(remove::KEYS, k).is_some(),
        Some(Modal::Rename(_)) => find(rename::KEYS, k).is_some(),
        Some(Modal::Close(_)) => find(close::KEYS, k).is_some(),
        Some(Modal::Deinit(_)) => find(crate::modals::deinit::KEYS, k).is_some(),
        Some(Modal::Adopt(_)) => find(ASK, k).is_some(),
        Some(Modal::Fork(_)) => find(fork::KEYS, k).is_some(),
        Some(Modal::Rewind(v)) if v.busy.is_some() => find(ASK, k).is_some(),
        Some(Modal::Rewind(_)) => find(rewind::KEYS, k).is_some(),
        Some(Modal::Procs(v)) if v.confirm.is_some() => find(procs::CONFIRM, k).is_some(),
        Some(Modal::Procs(_)) => find(procs::KEYS, k).is_some(),
        Some(Modal::Sessions(_)) => find(sessions::KEYS, k).is_some(),
        Some(Modal::Gc(_)) => find(gc::KEYS, k).is_some(),
        Some(Modal::Doctor(_)) => find(doctor::KEYS, k).is_some(),
        Some(Modal::Machines(_)) => find(crate::modals::machines::KEYS, k).is_some(),
        Some(Modal::Group(_)) => find(crate::modals::group::KEYS, k).is_some(),
        Some(Modal::Suggest(v)) if v.confirm => find(crate::modals::suggest::CONFIRM, k).is_some(),
        Some(Modal::Suggest(_)) => find(crate::modals::suggest::KEYS, k).is_some(),
        Some(Modal::Removals(_)) => find(log::KEYS, k).is_some(),
        Some(Modal::Trash(v)) if v.confirm.is_some() => find(trash::CONFIRM, k).is_some(),
        Some(Modal::Trash(_)) => find(trash::KEYS, k).is_some(),
        Some(Modal::Stats(_)) => find(stats::KEYS, k).is_some(),
        Some(Modal::Usage(v)) if v.inside.is_some() => find(crate::modals::usage::INSIDE, k).is_some(),
        Some(Modal::Usage(_)) => find(crate::modals::usage::KEYS, k).is_some(),
        Some(Modal::ResolveOffer(_)) => find(resolve::KEYS, k).is_some(),
        Some(Modal::Settings(v)) if v.editing.is_some() => find(settings::EDIT, k).is_some(),
        Some(Modal::Settings(_)) => find(settings::KEYS, k).is_some(),
        Some(Modal::Diff(_)) => find(crate::diffview::KEYS, k).is_some(),
        Some(Modal::Job(_)) => find(job::KEYS, k).is_some(),
        Some(Modal::Background) => find(crate::modals::background::KEYS, k).is_some(),
        Some(Modal::AddRepo(v)) if v.preview.is_some() => find(crate::add_repo::PREVIEW, k).is_some(),
        Some(Modal::AddRepo(_)) => find(crate::add_repo::PICK, k).is_some(),
    }
}

/// Clicks replay a hint's key, so each one shown must be one the view binds.
fn assert_hints_bound(app: &App, what: &str) {
    let mut hints = ui::hints(app);
    if app.modal.is_none() && !app.list.filtering {
        hints.extend(crate::list::tail());
    }
    assert!(!hints.is_empty(), "{what}: no hints");
    for h in hints {
        assert!(
            bound(app, KeyEvent::new(h.code, h.mods)),
            "{what}: the hint `{} {}` replays a key the view doesn't bind",
            h.key,
            h.label
        );
    }
}

#[test]
fn every_footer_hint_is_a_bound_key() {
    let mut seen = 0;
    let mut check = |app: &App, what: &str| {
        assert_hints_bound(app, what);
        seen += 1;
    };

    // The main view, by what is selected.
    let mut a = app();
    check(&a, "a mounted clone");
    a.list.selected = 2;
    check(&a, "an unmounted clone");
    let mut v = clones();
    v[0].operation = Some(clove_core::update::Strategy::Rebase);
    v[0].checkpoints = 2;
    v[1].forked_from = Some(v[0].name.clone());
    let a = app_with(true, v);
    check(&a, "a clone stopped on conflicts, with checkpoints and a fork");
    check(&app_with(false, vec![]), "no golden image");
    check(&App::new(vec![], 0), "no repo");
    let mut a = app_with_worktrees();
    a.list.selected = 5;
    check(&a, "a plain worktree");
    key(&mut a, KeyCode::Char(' '));
    check(&a, "marked rows");
    let mut a = app();
    key(&mut a, KeyCode::Char('/'));
    typed(&mut a, "zz");
    check(&a, "typing a filter");
    key(&mut a, KeyCode::Enter);
    check(&a, "a filter matching nothing");

    // Each modal, opened the way the keys open it, in its states.
    let mut a = app();
    for (k, what) in [
        ('n', "new clone"),
        ('f', "fork"),
        ('?', "help"),
        ('L', "log"),
        ('T', "trash"),
        ('t', "timings"),
        ('D', "doctor"),
        ('g', "cleanup, scanning"),
        ('v', "diff"),
        ('r', "refresh progress"),
        ('A', "add repo"),
        ('p', "processes"),
        ('J', "sessions"),
    ] {
        a.modal = None;
        key(&mut a, KeyCode::Char(k));
        assert!(a.modal.is_some(), "{what}: {k} opened nothing");
        check(&a, what);
    }
    a.modal = None;
    key(&mut a, KeyCode::Char('d'));
    for i in 0..4 {
        check(&a, &format!("remove, row {i}"));
        key(&mut a, KeyCode::Down);
    }
    a.modal = None;
    key(&mut a, KeyCode::Char('N'));
    for i in 0..5 {
        check(&a, &format!("rename, row {i}"));
        key(&mut a, KeyCode::Tab);
    }
    a.modal = None;
    key(&mut a, KeyCode::Char('s'));
    let rows = a.settings_actions().len();
    for i in 0..rows {
        check(&a, &format!("settings, row {i}"));
        if let Some(Modal::Settings(sv)) = &a.modal
            && matches!(a.settings_actions()[sv.cursor], SettingsAction::Field(_))
        {
            let mut b = App::new(repos(), 0);
            std::mem::swap(&mut a, &mut b);
            key(&mut b, KeyCode::Enter);
            if matches!(&b.modal, Some(Modal::Settings(sv)) if sv.editing.is_some()) {
                check(&b, &format!("settings, editing row {i}"));
                key(&mut b, KeyCode::Esc);
            }
            std::mem::swap(&mut a, &mut b);
        }
        key(&mut a, KeyCode::Down);
    }

    let mut a = app();
    a.modal = Some(Modal::Procs(crate::modals::procs::ProcsView {
        name: "feat-login".into(),
        cursor: 0,
        confirm: Some(None),
        focus_cancel: true,
    }));
    check(&a, "processes, asking");
    a.modal = Some(Modal::Rewind(crate::modals::rewind::RewindView {
        name: "feat-login".into(),
        list: Some(Ok(vec![])),
        cursor: 0,
        busy: None,
        focus_cancel: false,
    }));
    check(&a, "rewind");
    if let Some(Modal::Rewind(v)) = &mut a.modal {
        v.busy = Some(("cp-1".into(), vec!["zsh".into()]));
    }
    check(&a, "rewind, in use");
    a.modal = Some(Modal::Adopt(crate::modals::adopt::AdoptForm {
        name: "app-docs".into(),
        path: "/work/app-docs".into(),
        branch: None,
        blocker: None,
        changes: 0,
        focus_cancel: false,
    }));
    check(&a, "make a clone");
    a.modal = Some(Modal::ResolveOffer(crate::modals::resolve::ResolveOffer {
        root: "/work/app".into(),
        name: "feat-login".into(),
        strategy: clove_core::update::Strategy::Rebase,
        files: vec![],
        who: "Claude".into(),
        focus_no: false,
    }));
    check(&a, "resolve offer");
    a.modal = Some(Modal::Gc(GcView {
        result: Some(Cleanup {
            leftovers: vec!["old image".into()],
            ..Default::default()
        }),
        ..Default::default()
    }));
    check(&a, "cleanup, with work");
    a.modal = None;
    key(&mut a, KeyCode::Char('A'));
    a.on_msg(Msg::ReposFound(vec![]));
    typed(&mut a, "/tmp/x");
    key(&mut a, KeyCode::Enter);
    check(&a, "add repo, previewing");
    let mut a = app();
    key(&mut a, KeyCode::Char('B'));
    check(&a, "disk usage, loading");
    a.on_msg(Msg::Usage {
        root: "/work/app".into(),
        result: Ok(Box::new(sample_usage(a.now_unix))),
    });
    check(&a, "disk usage");
    key(&mut a, KeyCode::Down);
    check(&a, "disk usage, a clone");
    key(&mut a, KeyCode::Enter);
    check(&a, "disk usage, inside a clone");
    assert!(seen > 40, "only {seen} states checked");
}

fn trashed(name: &str, at: u64, bytes: u64) -> clove_core::TrashItem {
    clove_core::TrashItem {
        entry: clove_core::TrashEntry {
            id: format!("{name}-{at}"),
            name: name.into(),
            path: format!("/work/app.clove/{name}/app").into(),
            branch: Some(name.replace('-', "/")),
            head: Some("0123456789abcdef".into()),
            branch_deleted: true,
            slot: Some(1),
            at,
            by: clove_core::history::By::Hand,
            reason: None,
            restoring: None,
        },
        bytes,
        checkpoints: 0,
        expires_at: at + 7 * 86_400,
    }
}

fn app_with_trash(items: Vec<clove_core::TrashItem>) -> App {
    let mut app = app_with(true, vec![]);
    let mut d = data("/work/app", status(true, 0), vec![]);
    d.config.trash.keep_secs = 7 * 86_400;
    d.trash = items;
    app.apply_data(d);
    app
}

#[test]
fn a_removal_to_the_trash_offers_undo() {
    let mut app = app();
    for d in app.data.values_mut() {
        d.config.trash.keep_secs = 7 * 86_400;
    }
    let task = Task::Remove {
        name: "feat-login".into(),
        opts: clove_core::RemoveOptions::default(),
    };
    let Some(Effect::Spawn { id, .. }) = app.spawn(task, After::Nothing).first().cloned() else {
        panic!()
    };
    app.on_msg(Msg::Done(id, Ok(Outcome::Removed)));
    let t = app
        .toasts
        .iter()
        .find(|t| t.undo.is_some())
        .expect("an undo toast");
    assert_eq!(t.text, "moved feat-login to the trash");
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("z undo"), "{s}");
    let fx = key(&mut app, KeyCode::Char('z'));
    let Some(Effect::Spawn { id, root }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert_eq!(root, Some(PathBuf::from("/work/app")));
    assert!(matches!(&app.job(id).unwrap().task, Task::Restore { query } if query == "feat-login"));
    assert!(app.undo_offer().is_none(), "one undo per toast");
    assert!(key(&mut app, KeyCode::Char('z')).is_empty());

    // A purge, or the trash off, keeps the old words and offers nothing.
    let task = Task::Remove {
        name: "feat-login".into(),
        opts: clove_core::RemoveOptions {
            purge: true,
            ..Default::default()
        },
    };
    let Some(Effect::Spawn { id, .. }) = app.spawn(task, After::Nothing).first().cloned() else {
        panic!()
    };
    app.on_msg(Msg::Done(id, Ok(Outcome::Removed)));
    assert!(
        app.toasts
            .iter()
            .any(|t| t.text == "removed feat-login" && t.undo.is_none())
    );
}

#[test]
fn t_lists_the_trash_and_restores_or_deletes() {
    let mut app = app_with_trash(vec![
        trashed("feat-login", NOW - 7200, 48 << 20),
        clove_core::TrashItem {
            checkpoints: 2,
            ..trashed("old-spike", NOW - 3 * 86_400, 1 << 30)
        },
    ]);
    key(&mut app, KeyCode::Char('T'));
    assert!(matches!(app.modal, Some(Modal::Trash(_))));
    let (s, _) = render(&mut app, 110, 20);
    insta::assert_snapshot!("trash", s);
    for want in [
        "feat-login",
        "48M",
        "2h ago",
        "old-spike",
        "3d ago",
        "removed",
        "feat/login",
        "2 checkpoints",
    ] {
        assert!(s.contains(want), "{want}:\n{s}");
    }
    assert_hints_bound(&app, "trash");

    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('d'));
    assert_hints_bound(&app, "trash, asking");
    let (s, _) = render(&mut app, 110, 20);
    assert!(s.contains("delete old-spike for good?"), "{s}");
    key(&mut app, KeyCode::Esc);
    assert!(
        matches!(&app.modal, Some(Modal::Trash(v)) if v.confirm.is_none()),
        "esc keeps it"
    );
    key(&mut app, KeyCode::Char('d'));
    let fx = key(&mut app, KeyCode::Char('y'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(
        matches!(&app.job(id).unwrap().task, Task::PurgeTrash { ids } if ids == &[format!("old-spike-{}", NOW - 3 * 86_400)])
    );

    key(&mut app, KeyCode::Char('E'));
    let fx = key(&mut app, KeyCode::Char('y'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(&app.job(id).unwrap().task, Task::PurgeTrash { ids } if ids.is_empty()));

    key(&mut app, KeyCode::Up);
    let fx = key(&mut app, KeyCode::Char('r'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(
        matches!(&app.job(id).unwrap().task, Task::Restore { query } if query == &format!("feat-login-{}", NOW - 7200))
    );
    assert!(app.modal.is_none());

    // A taken name: the core's refusal shows, with the way out.
    app.on_msg(Msg::Done(
        id,
        Err(TaskError {
            message: "can't restore `feat-login` as `feat-login`: a clone named `feat-login` exists; `clove restore feat-login-1 --as <new-name>` brings it back under another name".into(),
            refusal: None,
        }),
    ));
    assert!(
        app.toasts
            .iter()
            .any(|t| t.kind == ToastKind::Err && t.text.contains("--as <new-name>"))
    );
}

#[test]
fn the_log_marks_clones_still_in_the_trash_and_r_restores_them() {
    use clove_core::history::{By, Kind, Removed};
    let item = trashed("feat-login", NOW - 7200, 1 << 20);
    let mut app = app_with_trash(vec![item.clone()]);
    let mut d = app.current().unwrap().clone();
    let gone = |name: &str, trash: Option<String>| Removed {
        at: NOW - 7200,
        kind: Kind::Clone,
        name: name.into(),
        path: "/x".into(),
        branch: Some("feat/x".into()),
        head: Some("0123456789abcdef".into()),
        by: By::Hand,
        reason: None,
        branch_deleted: true,
        trash,
        pr: None,
        made_by: vec![],
    };
    d.history = vec![
        gone("feat-gone", Some("feat-gone-1".into())),
        gone("feat-login", Some(item.entry.id.clone())),
    ];
    app.apply_data(d);
    key(&mut app, KeyCode::Char('L'));
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("in the trash"), "{s}");
    assert!(
        s.contains("branch back git branch feat/x"),
        "purged since: the branch command\n{s}"
    );
    let fx = key(&mut app, KeyCode::Char('r'));
    assert!(fx.is_empty(), "the first one is gone from the trash");
    key(&mut app, KeyCode::Down);
    assert_hints_bound(&app, "log on a restorable entry");
    let fx = key(&mut app, KeyCode::Char('r'));
    let Some(Effect::Spawn { id, .. }) = fx.first().cloned() else {
        panic!("{fx:?}")
    };
    assert!(matches!(&app.job(id).unwrap().task, Task::Restore { query } if query == &item.entry.id));
}

fn sample_usage(now: u64) -> clove_core::RepoUsage {
    use clove_core::usage::{CheckpointUsage, Split, UsageItem, UsageKind};
    const G: u64 = 1 << 30;
    const M: u64 = 1 << 20;
    let item = |kind, name: &str, bytes, shared, freed| UsageItem {
        kind,
        name: name.into(),
        bytes,
        referenced_bytes: bytes + shared,
        shared_with_golden: shared,
        freed_bytes: freed,
        path: matches!(kind, UsageKind::Clone).then(|| format!("/work/app.clove/{name}/app").into()),
        id: None,
        checkpoints: vec![],
    };
    let mut login = item(
        UsageKind::Clone,
        "feat-login",
        3 * G + 700 * M,
        12 * G,
        Some(3 * G + 700 * M),
    );
    login.checkpoints = vec![CheckpointUsage {
        id: "cp-1".into(),
        own_bytes: 120 * M,
    }];
    let items = vec![
        item(
            UsageKind::Golden,
            "golden image (gen-3)",
            15 * G,
            0,
            Some(527 * M),
        ),
        login,
        item(UsageKind::Clone, "fix-race", 2 * G, 8 * G, Some(2 * G)),
        item(UsageKind::Spare, "spare", 284 * M, 14 * G, Some(284 * M)),
        item(UsageKind::Trash, "old-spike", 1100 * M, 11 * G, Some(1100 * M)),
        item(
            UsageKind::Shared,
            "shared by clones, not in the golden image",
            194 * M,
            0,
            None,
        ),
        item(UsageKind::State, "records and git state", 632 << 10, 0, None),
    ];
    clove_core::RepoUsage {
        repo: "app".into(),
        root: "/work/app".into(),
        backend: None,
        total_bytes: items.iter().map(|i| i.bytes).sum(),
        naive_bytes: 99 * G,
        split: Split::Exact,
        method: "each image file's physical blocks on the APFS volume (F_LOG2PHYS_EXT), merged so a block shared by clones counts once".into(),
        items,
        state: "/home/me/.clove/repos/app".into(),
        measured_at: now - 30,
        took_ms: 120.0,
        key: String::new(),
    }
}

#[test]
fn disk_usage_view() {
    let mut app = app();
    let fx = key(&mut app, KeyCode::Char('B'));
    assert!(matches!(&fx[..], [Effect::LoadUsage { .. }]), "{fx:?}");
    assert!(app.needs_usage());
    app.on_msg(Msg::Usage {
        root: "/work/app".into(),
        result: Ok(Box::new(sample_usage(app.now_unix))),
    });
    let (s, _) = render(&mut app, 110, 30);
    insta::assert_snapshot!(s);

    // Enter on a clone looks inside it, Esc comes back.
    key(&mut app, KeyCode::Down);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::LoadUsageInside { what, .. }] if what == "feat-login"),
        "{fx:?}"
    );
    let e = |name: &str, bytes: u64, files| clove_core::InsideEntry {
        name: name.into(),
        bytes,
        files,
    };
    app.on_msg(Msg::UsageInside {
        root: "/work/app".into(),
        what: "feat-login".into(),
        result: Ok(Box::new(clove_core::Inside {
            what: "feat-login".into(),
            path: "/work/app.clove/feat-login/app".into(),
            bytes: 4 << 30,
            files: 182_000,
            volume_used: Some(5 << 30),
            entries: vec![e("node_modules", 3 << 30, 150_000), e("src", 600 << 20, 30_000)],
            kinds: vec![e("dependencies", 3 << 30, 150_000), e("source", 1 << 30, 32_000)],
            note: None,
            took_ms: 800.0,
        })),
    });
    let (s, _) = render(&mut app, 110, 30);
    insta::assert_snapshot!("disk_usage_inside", s);
    key(&mut app, KeyCode::Esc);
    assert!(matches!(&app.modal, Some(Modal::Usage(v)) if v.inside.is_none()));
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

// ---- groups ------------------------------------------------------------

fn grouped() -> App {
    let mut cl = clones();
    cl[0].group = Some("auth".into());
    cl[3].group = Some("auth".into());
    cl[1].group = Some("perf".into());
    let mut kid = clone("fix-race-a", Some("fix/race-a"), true);
    kid.forked_from = Some("fix-race".into());
    kid.group = Some("auth".into());
    cl.push(kid);
    cl.push(clone("feat-billing-retry", Some("feat/billing-retry"), true));
    cl.push(clone("fix-billing-rounding", Some("fix/billing-rounding"), true));
    let mut app = app_with(true, cl);
    let root = app.current().unwrap().root.clone();
    let d = app.data.get_mut(&root).unwrap();
    d.group_colors.insert("auth".into(), "blue".into());
    app
}

#[test]
fn grouped_list() {
    let mut app = grouped();
    let (s, _) = render(&mut app, 120, 24);
    insta::assert_snapshot!(s);
    assert!(
        s.contains("fix-race-a in auth"),
        "a fork filed apart says where: {s}"
    );
    let order: Vec<&str> = app.visible().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        order,
        [
            "feat-login",
            "pierre-onboarding-flow",
            "fix-race",
            "fix-race-a",
            "spike-cache",
            "detached",
            "feat-billing-retry",
            "fix-billing-rounding"
        ],
        "groups by name, forks under their parent, the ungrouped last"
    );
}

#[test]
fn g_moves_a_clone_to_a_group() {
    use crate::modals::group::Choice;
    let mut app = grouped();
    let i = app
        .visible()
        .iter()
        .position(|c| c.name == "feat-billing-retry")
        .unwrap();
    app.list.selected = i;
    key(&mut app, KeyCode::Char('G'));
    let Some(Modal::Group(p)) = &app.modal else {
        panic!("G opens the picker")
    };
    let choices = p.choices();
    assert_eq!(
        choices[0],
        Choice::Group("billing".into()),
        "the suggestion first"
    );
    assert!(
        matches!(&choices[1], Choice::All(g, all) if g == "billing" && all.len() == 2),
        "{choices:?}"
    );
    assert!(choices.contains(&Choice::Group("auth".into())));
    assert!(!choices.contains(&Choice::Clear), "it is in no group");
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("group these 2 clones as billing"), "{s}");
    assert_hints_bound(&app, "group picker");

    typed(&mut app, "docs");
    let Some(Modal::Group(p)) = &app.modal else {
        panic!()
    };
    assert_eq!(p.choices(), vec![Choice::New("docs".into())]);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    assert_eq!(
        fx,
        vec![Effect::SetGroup {
            root: "/work/app".into(),
            clones: vec!["feat-billing-retry".into()],
            group: Some("docs".into()),
        }]
    );

    app.list.selected = 0;
    key(&mut app, KeyCode::Char('G'));
    let Some(Modal::Group(p)) = &app.modal else {
        panic!()
    };
    assert_eq!(p.current.as_deref(), Some("auth"));
    assert_eq!(p.choices().last(), Some(&Choice::Clear));
    key(&mut app, KeyCode::Up);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::SetGroup { group: None, .. }]),
        "{fx:?}"
    );

    // A clone with forks: they move with it unless tab says not to.
    let i = app.visible().iter().position(|c| c.name == "fix-race").unwrap();
    app.list.selected = i;
    key(&mut app, KeyCode::Char('G'));
    let Some(Modal::Group(p)) = &app.modal else {
        panic!()
    };
    assert_eq!(p.forks, ["fix-race-a"]);
    assert!(p.with_forks);
    let (s, _) = render(&mut app, 120, 30);
    assert!(s.contains("also move its 1 fork"), "{s}");
    assert_hints_bound(&app, "group picker with forks");
    let fx = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::SetGroup { clones, .. }] if clones == &["fix-race", "fix-race-a"]),
        "{fx:?}"
    );
    key(&mut app, KeyCode::Char('G'));
    key(&mut app, KeyCode::Tab);
    let fx = key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&fx[..], [Effect::SetGroup { clones, .. }] if clones == &["fix-race"]),
        "{fx:?}"
    );
}
