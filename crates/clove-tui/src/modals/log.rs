//! What clove removed in this repo, and why (`clove log`).

use crate::app::{App, Effect};
use crate::fmt::{self, pad, width};
use crate::keys::{Binding, Hint, Key::Any, bind, find, hint};
use crate::layout::{inner_width, modal_block, modal_width, open_modal, scrollbar, tall_modal_rect};
use crate::model::*;
use crate::theme::*;
use crate::tooltip::{SpanTips, cut};
use crate::ui::Drawn;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode::*, KeyEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// What clove removed in this repo (`clove log`).
#[derive(Debug, Clone, Default)]
pub struct RemovalsView {
    pub scroll: Smooth,
    /// The log's selected entry (the timings, which share this, have none).
    pub cursor: usize,
}

impl RemovalsView {
    /// Scrolls by the key's binding in `keys`; false when it closes the view.
    pub fn key(&mut self, keys: &[Binding<Scroll>], k: KeyEvent) -> bool {
        match find(keys, k) {
            Some(Scroll::Close) => return false,
            Some(Scroll::Lines(n)) => self.scroll.set(self.scroll.target().saturating_add_signed(n)),
            Some(Scroll::Page(n)) => self
                .scroll
                .set(self.scroll.target().saturating_add_signed(10 * n)),
            None => {}
        }
        true
    }
}

impl App {
    pub(crate) fn removals_key(&mut self, mut v: RemovalsView, k: KeyEvent) -> (Option<Modal>, Vec<Effect>) {
        let history = self.current().map(|d| d.history.clone()).unwrap_or_default();
        match find(KEYS, k) {
            Some(LogKey::Close) => return (None, vec![]),
            Some(LogKey::Move(n)) => {
                v.cursor = v
                    .cursor
                    .saturating_add_signed(n)
                    .min(history.len().saturating_sub(1));
            }
            Some(LogKey::Restore) => {
                let Some(e) = history.get(v.cursor) else {
                    return (Some(Modal::Removals(v)), vec![]);
                };
                match e.trash.clone().filter(|id| self.in_trash(id)) {
                    Some(query) => return (None, self.spawn(Task::Restore { query }, After::Nothing)),
                    None => self.toast(ToastKind::Info, format!("{} is no longer in the trash", e.name)),
                }
            }
            Some(LogKey::Trash) => {
                self.open_trash();
                return (None, vec![]);
            }
            None => {}
        }
        (Some(Modal::Removals(v)), vec![])
    }

    /// Whether trash entry `id` is in the current repo's trash, as last loaded.
    pub(crate) fn in_trash(&self, id: &str) -> bool {
        self.current()
            .is_some_and(|d| d.trash.iter().any(|t| t.entry.id == id))
    }

    /// The wheel over the log or the timings: both scroll the same way.
    pub(crate) fn removals_wheel(&mut self, d: isize) {
        let rows = self.current().map_or(0, |x| x.trash.len());
        match &mut self.modal {
            Some(Modal::Removals(v) | Modal::Stats(v)) => {
                let t = v.scroll.target() as isize + d * 2;
                v.scroll.set(t.max(0) as usize);
            }
            Some(Modal::Trash(v)) => {
                v.cursor = v.cursor.saturating_add_signed(d).min(rows.saturating_sub(1));
            }
            _ => {}
        }
    }
}

// ---- drawing -----------------------------------------------------------

/// What a key does in a view that only scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scroll {
    Close,
    Lines(isize),
    Page(isize),
}

/// What a key does in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKey {
    Close,
    Move(isize),
    /// Brings the selected clone back, while it is in the trash.
    Restore,
    Trash,
}

pub const KEYS: &[Binding<LogKey>] = &[
    bind(&[Any(Down), Any(Char('j'))], "↑↓", "move", LogKey::Move(1)),
    bind(&[Any(Up), Any(Char('k'))], "↑", "move", LogKey::Move(-1)),
    bind(&[Any(PageDown), Any(Char(' '))], "pgdn", "page", LogKey::Move(10)),
    bind(&[Any(PageUp)], "pgup", "page", LogKey::Move(-10)),
    bind(&[Any(Char('r'))], "r", "restore", LogKey::Restore),
    bind(&[Any(Char('T'))], "T", "trash", LogKey::Trash),
    bind(
        &[Any(Esc), Any(Char('q')), Any(Char('L')), Any(Enter)],
        "esc",
        "close",
        LogKey::Close,
    ),
];

pub fn hints(app: &App) -> Vec<Hint> {
    let mut v = vec![hint(KEYS, LogKey::Move(1))];
    let restorable = match &app.modal {
        Some(Modal::Removals(r)) => app
            .current()
            .and_then(|d| d.history.get(r.cursor))
            .and_then(|e| e.trash.as_deref())
            .is_some_and(|id| app.in_trash(id)),
        _ => false,
    };
    if restorable {
        v.push(hint(KEYS, LogKey::Restore));
    }
    v.extend([hint(KEYS, LogKey::Trash), hint(KEYS, LogKey::Close)]);
    v
}

/// `clove log` for this repo: when, by what, what, why, and how to get the
/// branch back.
/// The view's width, when the terminal has room.
const W: u16 = 96;

pub fn draw(f: &mut Frame, app: &App, out: &mut Drawn, area: Rect, v: &RemovalsView) {
    use clove_core::history::{By, Kind};
    let w = modal_width(area, W);
    let iw = inner_width(w);
    let mut lines: Vec<Line> = vec![];
    let mut tips = SpanTips::default();
    let history = app.current().map(|d| d.history.clone()).unwrap_or_default();
    if history.is_empty() {
        for line in fmt::wrap(
            "nothing removed yet. Removals by hand, by prune, by auto-prune and by coding agents land here.",
            iw,
        ) {
            lines.push(Line::from(Span::styled(line, muted())));
        }
    }
    let nw = history.iter().map(|e| width(&e.name)).max().unwrap_or(4).min(28);
    let cursor = v.cursor.min(history.len().saturating_sub(1));
    let mut cursor_lines = (0, 0);
    for (i, e) in history.iter().enumerate() {
        let on = i == cursor;
        if on {
            cursor_lines.0 = lines.len();
        }
        let when = clove_core::history::ago(app.now_unix.saturating_sub(e.at));
        let what = match e.by {
            By::Hand => "removed",
            By::Prune => "pruned",
            By::AutoPrune => "auto-pruned",
            By::ClaudeHook => "by Claude",
            By::OpencodeHook => "by OpenCode",
            By::Git => "by git",
        };
        let (name, t) = cut(&e.name, nw);
        tips.add(lines.len(), 3, t);
        let mut s = vec![
            Span::styled(pad(&when, 9), muted()),
            Span::styled(
                pad(what, 12),
                if e.by == By::AutoPrune { fg(AMBER) } else { muted() },
            ),
            Span::styled(pad(&name, nw), if on { selected() } else { bold() }),
        ];
        if e.kind == Kind::Worktree {
            s.push(Span::styled(" worktree", muted()));
        }
        let rest = iw.saturating_sub(9 + 12 + nw + 2);
        let why = match (&e.reason, &e.branch) {
            (Some(r), _) => r.clone(),
            (None, Some(b)) => b.clone(),
            (None, None) => "detached".into(),
        };
        let (why, t) = cut(&why, rest);
        tips.add(lines.len(), s.len() + 1, t);
        s.push(Span::raw("  "));
        s.push(Span::styled(why, muted()));
        lines.push(Line::from(s));
        if e.trash.as_deref().is_some_and(|id| app.in_trash(id)) {
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(21)),
                Span::styled("in the trash ", muted()),
                Span::styled(
                    if on {
                        "r restores it"
                    } else {
                        "select it, r restores it"
                    },
                    key(),
                ),
            ]));
        } else if let Some(cmd) = e.restore() {
            let (c, t) = cut(&cmd, iw.saturating_sub(23));
            tips.add(lines.len(), 2, t);
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(21)),
                Span::styled("branch back ", muted()),
                Span::styled(c, key()),
            ]));
        }
        if on {
            cursor_lines.1 = lines.len();
        }
    }
    let rect = tall_modal_rect(area, w, lines.len());
    open_modal(f, &mut out.hits, area, rect);
    let block = modal_block(vec![Span::styled("removed · clove log", title())]);
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let view = inner.height as usize;
    let len = lines.len();
    let mut scroll = v.scroll;
    if cursor_lines.0 < scroll.target() {
        scroll.set(cursor_lines.0);
    } else if cursor_lines.1 > scroll.target() + view {
        scroll.set(cursor_lines.1.saturating_sub(view));
    }
    scroll.clamp(view, len);
    let off = scroll.offset().min(len.saturating_sub(view));
    out.scrolled.modal = Some(scroll);
    tips.place(&lines, inner, off, &mut out.tips);
    let visible: Vec<Line> = lines.into_iter().skip(off).take(view).collect();
    f.render_widget(Paragraph::new(visible), inner);
    out.hits.push((rect, Hit::ScrollRemovals));
    scrollbar(
        f,
        Rect::new(rect.right() - 1, inner.y, 1, inner.height),
        off,
        view,
        len,
    );
}
