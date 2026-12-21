//! Message boxes of ours: a title, a text and a few answers, awaited in a
//! task. NSH 0.10.1's `alert_dialog` always has Windows' own colors and
//! accent on Windows, so these are drawn in the window, in the app's.
//!
//! They work as Windows' do: the default answer (the last plain one) has
//! the keyboard, Enter presses the one that has it, Tab and the arrows go to
//! the others, and Escape cancels.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};

use nsh_base::theme;
use nsh_core::element::modal;
use nsh_core::prelude::*;

use crate::dialogs::{button, card, primary, shade};
use crate::grid::{Grid, bind_ok};

/// How many boxes wait for an answer, the one shown too.
static WAITING: AtomicU32 = AtomicU32::new(0);

/// Whether a box shows: the app's shortcuts wait until it is answered.
pub fn is_open() -> bool {
    WAITING.load(Ordering::Relaxed) > 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    Cancel,
    Destructive,
}

/// An answer: what its button says, and what [`Question::show`] gives.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Answer {
    id: &'static str,
    label: &'static str,
    role: Role,
}

/// The answer given, and who waits for it.
#[derive(Debug, Default)]
struct Given {
    answer: Option<Option<&'static str>>,
    waker: Option<Waker>,
}

/// A box to show.
#[derive(Debug, Clone)]
pub struct Question {
    title: String,
    text: String,
    answers: Vec<Answer>,
    given: Rc<RefCell<Given>>,
}

impl PartialEq for Question {
    /// The very same box.
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.given, &other.given)
    }
}

/// A box with `title`.
pub fn message(title: impl Into<String>) -> Question {
    Question {
        title: title.into(),
        text: String::new(),
        answers: Vec::new(),
        given: Rc::default(),
    }
}

impl Question {
    /// The text under the title.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    fn answer(mut self, id: &'static str, label: &'static str, role: Role) -> Self {
        self.answers.push(Answer { id, label, role });
        self
    }

    /// A plain answer; the last one is what Enter gives.
    pub fn action(self, id: &'static str, label: &'static str) -> Self {
        self.answer(id, label, Role::Plain)
    }

    /// One that throws something away.
    pub fn destructive(self, id: &'static str, label: &'static str) -> Self {
        self.answer(id, label, Role::Destructive)
    }

    /// The one Escape gives too.
    pub fn cancel(self, id: &'static str, label: &'static str) -> Self {
        self.answer(id, label, Role::Cancel)
    }

    /// Which answer has the keyboard at first.
    fn default_answer(&self) -> usize {
        let last = |role| self.answers.iter().rposition(|a| a.role == role);
        last(Role::Plain).or(last(Role::Cancel)).unwrap_or(0)
    }

    /// Escape's answer.
    fn escape_answer(&self) -> Option<&'static str> {
        self.answers
            .iter()
            .find(|a| a.role == Role::Cancel)
            .map(|a| a.id)
    }

    /// Shows the box (after those already waiting) and gives the id of the
    /// answer, `None` for an Escape without a cancel button.
    pub fn show(self, grid: Grid) -> Shown {
        WAITING.fetch_add(1, Ordering::Relaxed);
        let given = self.given.clone();
        grid.messages.update(|m| m.push(self));
        Shown { grid, given }
    }
}

/// A box on the screen; it goes when this does.
pub struct Shown {
    grid: Grid,
    given: Rc<RefCell<Given>>,
}

impl Future for Shown {
    type Output = Option<&'static str>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut given = self.given.borrow_mut();
        match given.answer {
            Some(answer) => Poll::Ready(answer),
            None => {
                given.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::Relaxed);
        if self.given.borrow().answer.is_none() {
            take(self.grid, &self.given);
        }
    }
}

/// Takes the box `given` belongs to off the screen.
fn take(grid: Grid, given: &Rc<RefCell<Given>>) {
    grid.messages
        .update(|m| m.retain(|q| !Rc::ptr_eq(&q.given, given)));
}

/// Answers a box; only its first answer counts.
fn give(grid: Grid, given: &Rc<RefCell<Given>>, answer: Option<&'static str>) {
    let waker = {
        let mut given = given.borrow_mut();
        if given.answer.is_some() {
            return;
        }
        given.answer = Some(answer);
        given.waker.take()
    };
    take(grid, given);
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// The box that shows, if any. Put it last in the window: it lies over
/// everything.
pub fn messages(grid: Grid) -> impl IntoElement {
    dynamic(move || {
        grid.messages
            .with(|m| m.first().cloned())
            .map(|q| question_box(grid, &q).into_element())
            .into_iter()
            .collect::<Vec<_>>()
    })
}

fn question_box(grid: Grid, q: &Question) -> impl IntoElement {
    let default = q.default_answer();
    let count = q.answers.len();
    let refs: Rc<Vec<ElementRef>> = Rc::new(q.answers.iter().map(|_| element_ref()).collect());
    // The answer that has the keyboard.
    let at = stored(default);
    let focusing = stored(None::<Spawned<()>>);
    focusing.replace(Some(request_animation_frame({
        let refs = refs.clone();
        move |_| {
            if let Some(r) = refs.get(default) {
                r.focus();
            }
        }
    })));
    for (key, step) in [("left", count.saturating_sub(1)), ("right", 1)] {
        let refs = refs.clone();
        on_key(key, move |_| {
            let to = (at.with(|i| *i) + step) % count.max(1);
            if let Some(r) = refs.get(to) {
                r.focus();
            }
        });
    }
    let answer = {
        let given = q.given.clone();
        move |id: Option<&'static str>| give(grid, &given, id)
    };
    // After a click beside the buttons none of them has the keyboard.
    let enter = q.answers.get(default).map(|a| a.id);
    bind_ok(grid, {
        let answer = answer.clone();
        move || answer(enter)
    });
    let escape = q.escape_answer();
    let cancel = {
        let answer = answer.clone();
        move || {
            if !grid.menu_took_key() {
                answer(escape);
            }
        }
    };
    let mut buttons = view().flex_row().flex_wrap().justify_end().gap_2();
    for (i, (a, r)) in q.answers.iter().zip(refs.iter()).enumerate() {
        let id = a.id;
        let press = {
            let answer = answer.clone();
            move || answer(Some(id))
        };
        let shown = match a.role {
            Role::Plain if i == default => primary(a.label, press),
            Role::Destructive => button(a.label, press).text_color(move || theme().destructive),
            _ => button(a.label, press),
        };
        r.on_focus_in(move || {
            at.replace(i);
        });
        // Enter presses the one that has the keyboard, so it always shows.
        buttons = buttons.child(
            shown
                .min_w(px(76.0))
                .focus(|s| s.border_color(theme().foreground))
                .element_ref(r),
        );
    }
    let mut lines = view().flex_col().gap_2().child(
        text(q.title.clone())
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD),
    );
    if !q.text.is_empty() {
        lines = lines.child(text(q.text.clone()).text_sm());
    }
    modal().on_cancel(cancel).child(
        shade().child(
            card(440.0)
                .child(
                    scroll()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .child(view().flex_col().child(lines)),
                )
                .child(buttons.flex_shrink_0()),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_and_escape_give_what_windows_boxes_do() {
        let save = message("Save?")
            .action("save", "Save")
            .destructive("discard", "Don't Save")
            .cancel("cancel", "Cancel");
        assert_eq!(
            (save.default_answer(), save.escape_answer()),
            (0, Some("cancel"))
        );
        let sort = message("Sort")
            .action("only", "Continue")
            .action("expand", "Expand")
            .cancel("cancel", "Cancel");
        assert_eq!(sort.default_answer(), 1);
        // What throws something away is never Enter's.
        let delete = message("Delete?")
            .destructive("delete", "Delete")
            .cancel("cancel", "Cancel");
        assert_eq!(delete.default_answer(), 1);
        let told = message("No").action("ok", "OK");
        assert_eq!((told.default_answer(), told.escape_answer()), (0, None));
    }
}
