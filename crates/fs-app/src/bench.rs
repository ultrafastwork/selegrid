//! `--scroll-bench`: fills a sheet, scrolls it by itself for a few seconds
//! and writes what each frame cost, then quits. The M1 performance check.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fs_calc::{Engine, IronCalcEngine};
use nsh_core::element::desktop::quit;
use nsh_core::prelude::*;

use crate::grid::Grid;
use crate::model::DrawStats;

/// What `--scroll-bench` was asked to do.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollBench {
    /// Where the results go.
    pub out: PathBuf,
    /// Filled rows and columns.
    pub rows: u32,
    pub cols: u32,
}

/// The phases: how many points each frame scrolls, and for how long.
const PHASES: [(&str, f64, Duration); 3] = [
    (
        "wheel speed (3 rows per frame)",
        60.0,
        Duration::from_secs(3),
    ),
    ("fast (40 rows per frame)", 800.0, Duration::from_secs(3)),
    (
        "jumps (25,000 rows per frame)",
        500_000.0,
        Duration::from_secs(2),
    ),
];

/// A workbook with `rows` × `cols` filled cells: numbers, text and
/// decimals, as a large data sheet has. Returns it and how long filling took.
pub fn filled_engine(rows: u32, cols: u32) -> Result<(IronCalcEngine, Duration), String> {
    let started = Instant::now();
    let mut engine = IronCalcEngine::new_empty().map_err(|e| e.to_string())?;
    for row in 1..=rows {
        for col in 1..=cols {
            let input = match col % 4 {
                1 => row.to_string(),
                2 => format!("Item {row}"),
                3 => format!("{:.2}", f64::from(row) * 1.25),
                _ => format!("{}", u64::from(row) * u64::from(col)),
            };
            engine
                .set_input(0, row, col, &input)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok((engine, started.elapsed()))
}

/// The results so far, per phase.
#[derive(Default)]
struct Results {
    /// Frame times seen by the animation-frame callback, per phase.
    gaps: Vec<Vec<Duration>>,
    /// The grid's own costs, per phase.
    draws: Vec<DrawStats>,
}

/// Starts scrolling `grid` on the next frames, then writes the results to
/// `bench.out` with `header` on top and quits.
pub fn run(grid: Grid, bench: ScrollBench, header: String) {
    let results = stored(Results::default());
    let task = stored(None::<Spawned<()>>);
    grid.model.with(|m| m.stats = Some(DrawStats::default()));
    tick(grid, bench, header, results, task, 0, None, None);
}

#[allow(clippy::too_many_arguments)]
fn tick(
    grid: Grid,
    bench: ScrollBench,
    header: String,
    results: Stored<Results>,
    task: Stored<Option<Spawned<()>>>,
    phase: usize,
    phase_start: Option<Instant>,
    last: Option<Instant>,
) {
    let next = request_animation_frame(move |at| {
        let phase_start = phase_start.unwrap_or(at);
        if let Some(last) = last {
            results.with(|r| {
                r.gaps.resize_with(phase + 1, Vec::new);
                r.gaps[phase].push(at.saturating_duration_since(last));
            });
        }
        let (_, step, length) = PHASES[phase];
        if at.saturating_duration_since(phase_start) >= length {
            // Close the phase: keep its draw stats, start the next one at
            // the top of the sheet.
            let draws = grid
                .model
                .with(|m| m.stats.replace(DrawStats::default()).unwrap_or_default());
            results.with(|r| {
                r.draws.resize_with(phase + 1, DrawStats::default);
                r.draws[phase] = draws;
            });
            if phase + 1 == PHASES.len() {
                finish(&grid, &bench, &header, results);
                return;
            }
            grid.update(|m| m.scroll_by(0.0, -1e12));
            tick(grid, bench, header, results, task, phase + 1, None, None);
            return;
        }
        grid.update(|m| {
            // Jumps wrap around at the end of the sheet.
            let (_, max_y) = m.layout.max_scroll(&m.fitted_viewport());
            if m.viewport.scroll_y + step > max_y {
                m.scroll_by(0.0, -1e12);
            } else {
                m.scroll_by(0.0, step);
            }
        });
        tick(
            grid,
            bench,
            header,
            results,
            task,
            phase,
            Some(phase_start),
            Some(at),
        );
    });
    task.replace(Some(next));
}

fn finish(grid: &Grid, bench: &ScrollBench, header: &str, results: Stored<Results>) {
    let mut out = String::new();
    let _ = writeln!(out, "{header}");
    let (width, height) = grid.model.with(|m| (m.viewport.width, m.viewport.height));
    let _ = writeln!(out, "view {width:.0} x {height:.0} pt");
    results.with(|r| {
        for (i, (name, _, _)) in PHASES.iter().enumerate() {
            let gaps = r.gaps.get(i).cloned().unwrap_or_default();
            let draws = r.draws.get(i).cloned().unwrap_or_default();
            let items = if draws.items.is_empty() {
                0
            } else {
                draws.items.iter().sum::<usize>() / draws.items.len()
            };
            let _ = writeln!(out, "phase: {name}");
            let _ = writeln!(out, "  frame gap ms  {}", stats(gaps));
            let _ = writeln!(
                out,
                "  grid ms       {} ({} drawings, {items} items each)",
                stats(draws.record.clone()),
                draws.record.len()
            );
        }
    });
    if let Err(err) = std::fs::write(&bench.out, out) {
        log::error!("could not write {}: {err}", bench.out.display());
    }
    quit();
}

/// `mean/p50/p95/max` in milliseconds, and the count.
fn stats(mut samples: Vec<Duration>) -> String {
    if samples.is_empty() {
        return "no samples".to_owned();
    }
    samples.sort_unstable();
    let n = samples.len();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let mean = samples.iter().sum::<Duration>() / n as u32;
    format!(
        "mean {:.2} p50 {:.2} p95 {:.2} max {:.2} (n={n})",
        ms(mean),
        ms(samples[n / 2]),
        ms(samples[(n * 95 / 100).min(n - 1)]),
        ms(samples[n - 1])
    )
}
