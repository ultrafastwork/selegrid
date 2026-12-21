//! Printing (M11): the pages of sheets ([`pages`]), made on a worker for
//! the preview, the PDF and the printer; page setup ([`setup`], [`heads`])
//! and its window; the Print page and Windows' printers.

pub mod heads;
pub mod page;
pub mod pages;
pub mod printer;
pub mod setup;
pub mod window;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nsh_core::prelude::*;
use sg_calc::Engine;
use sg_core::Task;

use crate::document::Handoff;
use crate::editing::Input;
use crate::grid::Grid;

/// How often a task is asked whether it is done.
const ASK_EVERY: Duration = Duration::from_millis(8);

impl Grid {
    /// Runs `work` with the engine on its worker, after the input before
    /// it; `meanwhile` runs now and then until it is done. An error: it
    /// didn't run (an entry was refused, another workbook opened) or broke
    /// off. A task nobody waits for any more doesn't start.
    pub async fn with_engine<T: Send + 'static>(
        self,
        meanwhile: impl Fn() + 'static,
        work: impl FnOnce(&mut dyn Engine) -> T + Send + 'static,
    ) -> Result<T, String> {
        let result = Arc::new(Mutex::new(None));
        let out = result.clone();
        let task: Task = Box::new(move |engine| {
            if Arc::strong_count(&out) > 1 {
                let made = work(engine);
                *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(made);
            }
        });
        self.send(Input::Engine(Handoff::new(task)));
        loop {
            // Asked before looking: the task lets go after it wrote.
            let gone = Arc::strong_count(&result) == 1;
            let done = result.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(done) = done {
                return Ok(done);
            }
            if gone {
                return Err("the pages could not be made".to_owned());
            }
            meanwhile();
            timer(ASK_EVERY).await;
        }
    }
}
