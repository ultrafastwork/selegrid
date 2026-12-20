//! `--scroll-bench`: fills a sheet, scrolls it by itself for a few seconds
//! and writes what each frame cost, then quits. The M1 performance check.
//! With a file on the command line it scrolls that instead.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fs_calc::{CalcError, Engine, IronCalcEngine};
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
    /// Formats on every cell (`--bench-formatted`).
    pub formatted: bool,
    /// Conditional formats over every cell (`--bench-rules`).
    pub rules: bool,
    /// Draw the pictures of a file scrolled (`--bench-no-pictures`: don't).
    pub pictures: bool,
    /// Percent (`--bench-zoom`).
    pub zoom: u32,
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
pub fn filled_engine(
    rows: u32,
    cols: u32,
    formatted: bool,
) -> Result<(IronCalcEngine, Duration), String> {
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
    if formatted {
        format_cells(&mut engine, rows, cols).map_err(|e| e.to_string())?;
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
    grid.update(|m| {
        m.set_zoom(bench.zoom);
        // A file may open scrolled.
        m.scroll_by(0.0, -1e12);
        m.stats = Some(DrawStats::default());
    });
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
            // Which frames came late, if any: a pause at the start of a
            // phase isn't one in the middle of scrolling.
            let late: Vec<String> = gaps
                .iter()
                .enumerate()
                .filter(|(_, gap)| **gap > Duration::from_millis(25))
                .map(|(at, gap)| format!("#{at} {:.0}", gap.as_secs_f64() * 1e3))
                .collect();
            let _ = writeln!(out, "  frame gap ms  {}", stats(gaps));
            if !late.is_empty() {
                let _ = writeln!(out, "  late frames   {}", late.join(", "));
            }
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

/// Writes a picture of every chart of the workbook into `folder`, as
/// `<sheet>-<n>-<name>.png`, one pixel to a point of the grid.
pub async fn chart_images(grid: Grid, folder: &std::path::Path) -> Result<(), String> {
    // Some files recalculate when they open.
    while grid.model.with(|m| m.workbook.is_calculating()) {
        timer(Duration::from_millis(20)).await;
    }
    let sheets = grid.model.with(|m| m.workbook.engine().sheet_names());
    for (sheet, name) in (0u32..).zip(sheets) {
        grid.update(|m| m.show_sheet(sheet));
        for (n, id) in grid.model.with(|m| m.chart_ids()).into_iter().enumerate() {
            let made = grid.model.with(|m| {
                let (chart, items, (w, h)) = m.chart_picture(id)?;
                let looks = &m.looks;
                let palette = crate::paint::Palette::current();
                let painter = crate::paint::chart_painter(&items, &palette, &mut |key, size| {
                    looks.borrow_mut().css(key, size).to_owned()
                });
                Some((chart, painter, w, h))
            });
            let Some((chart, painter, w, h)) = made else {
                continue;
            };
            let size = nsh_core::geometry::size(Points(w.ceil() as f32), Points(h.ceil() as f32));
            let mut options = nsh_core::canvas::render::RenderOptions::default();
            options.scale = Some(1.0);
            let png = painter.render(size, options).await;
            let png = png.map_err(|e| format!("{chart} could not be drawn: {e:?}"))?;
            let to = folder.join(format!("{name}-{}-{chart}.png", n + 1));
            std::fs::write(&to, png).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    Ok(())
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

/// Conditional formats of every costly sort over the filled cells: a color
/// scale, a data bar, duplicates and top 10% on a column each, and a value
/// rule and a formula rule (with relative references) over them all.
pub fn rule_cells(engine: &mut IronCalcEngine, rows: u32, cols: u32) -> Result<(), CalcError> {
    use crate::rules::{SCALES, named_format, scale};
    use fs_calc::cond::{BarStyle, CellOp};
    use fs_calc::{CellArea, CondFormats, CondKind, CondRule};
    let area = |left: u32, right: u32| {
        vec![CellArea {
            top: 1,
            left,
            bottom: rows,
            right: right.min(cols).max(left),
        }]
    };
    let formats = [0, 1, 2, 4].map(|i| engine.add_dxf(named_format(i)));
    let top = CondKind::Top {
        top: true,
        percent: true,
        rank: 10,
    };
    let large = CondKind::Cell {
        op: CellOp::Greater,
        a: (rows / 2).to_string(),
        b: None,
    };
    let formula = CondKind::Formula("MOD(ROW(A1)+COLUMN(A1),7)=0".to_owned());
    let bar = CondKind::Bar(BarStyle::preset(0x63_8EC6, true));
    let rules = vec![
        CondRule::new(area(1, 1), scale(SCALES[0].1), None),
        CondRule::new(area(2, 2), CondKind::Duplicate, Some(formats[0])),
        CondRule::new(area(3, 3), bar, None),
        CondRule::new(area(4, 4), top, Some(formats[1])),
        CondRule::new(area(5, cols), formula, Some(formats[2])),
        CondRule::new(area(5, cols), large, Some(formats[3])),
    ];
    engine.set_cond_formats(0, Some(std::sync::Arc::new(CondFormats { rules })))
}

/// Gives every filled cell a format, as a formatted report has: per column
/// a font, alignment, number format and border, banded fills every fifth
/// row, and a merged title over two empty columns every 1,000 rows.
fn format_cells(engine: &mut IronCalcEngine, rows: u32, cols: u32) -> Result<(), CalcError> {
    use fs_calc::style::{Color, Edge, FormatChange as F, HAlign, LineStyle};
    let edge = |style| {
        Some(Edge {
            style,
            color: Some(Color::Argb(0xFF40_4040)),
        })
    };
    let columns: [Vec<F>; 4] = [
        vec![
            F::NumberFormat("#,##0.00".to_owned()),
            F::Edges {
                left: None,
                top: None,
                right: None,
                bottom: edge(LineStyle::Dashed),
            },
        ],
        vec![
            F::Bold(true),
            F::Edges {
                left: edge(LineStyle::Thin),
                top: edge(LineStyle::Thin),
                right: edge(LineStyle::Thin),
                bottom: edge(LineStyle::Thin),
            },
        ],
        vec![
            F::Italic(true),
            F::FontColor(Color::Argb(0xFFC0_0000)),
            F::HAlign(HAlign::Center),
        ],
        vec![
            F::NumberFormat("\"$\"#,##0_);(\"$\"#,##0)".to_owned()),
            F::FontName("Arial".to_owned()),
        ],
    ];
    let mut styles = [[0u32; 2]; 4];
    for (kind, changes) in columns.iter().enumerate() {
        let mut s = 0;
        for change in changes {
            s = engine.style_with(s, change)?;
        }
        let banded = engine.style_with(s, &F::Fill(Some(Color::Argb(0xFFDD_EBF7))))?;
        styles[kind] = [s, banded];
    }
    for row in 1..=rows {
        let banded = usize::from(row % 5 == 0);
        for col in 1..=cols {
            let kind = usize::try_from(col % 4).unwrap_or(0);
            engine.set_style_index(0, row, col, styles[kind][banded])?;
        }
        if row % 1000 == 1 && cols + 2 <= fs_calc::MAX_COLS {
            engine.set_input(0, row, cols + 1, &format!("Block {}", row / 1000 + 1))?;
            engine.merge(
                0,
                fs_calc::CellArea {
                    top: row,
                    left: cols + 1,
                    bottom: row,
                    right: cols + 2,
                },
            )?;
        }
    }
    Ok(())
}
