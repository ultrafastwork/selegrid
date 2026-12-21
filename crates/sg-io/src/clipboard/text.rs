//! Tab-separated text, as Excel puts it on the clipboard: what the cells
//! show, rows ended by CRLF, fields holding a tab, a line break or a
//! leading quote put in quotes.

use sg_calc::{BlockData, ForeignBlock, ForeignCell, ForeignInput};

use super::{shown, used_size};

/// The block as text.
pub fn write_text(data: &BlockData) -> String {
    let (rows, cols) = used_size(data);
    // The cells come row by row; any out of order are sorted first.
    let in_order = data
        .cells
        .windows(2)
        .all(|w| (w[0].row, w[0].col) < (w[1].row, w[1].col));
    let mut order: Vec<usize> = (0..data.cells.len()).collect();
    if !in_order {
        order.sort_by_key(|&i| (data.cells[i].row, data.cells[i].col));
    }
    let mut out = String::with_capacity(data.cells.len() * 8 + rows as usize * 2);
    let mut next = order.iter().map(|&i| &data.cells[i]).peekable();
    for r in 0..rows {
        for c in 0..cols {
            if c > 0 {
                out.push('\t');
            }
            while next
                .peek()
                .is_some_and(|cell| (cell.row, cell.col) < (r, c))
            {
                next.next();
            }
            let Some(cell) = next.next_if(|cell| cell.row == r && cell.col == c) else {
                continue;
            };
            let t = shown(cell, data.looks.get(&cell.style));
            if t.contains(['\t', '\n', '\r']) || t.starts_with('"') {
                out.push('"');
                out.push_str(&t.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(&t);
            }
        }
        out.push_str("\r\n");
    }
    out
}

/// Text from any program: rows by line, cells by tab, each typed into its
/// cell.
pub fn read_text(text: &str) -> ForeignBlock {
    let mut block = ForeignBlock::default();
    let b = text.as_bytes();
    let (mut row, mut col) = (0u32, 0u32);
    let mut i = 0;
    let mut field = String::new();
    let mut any_in_row = false;
    let push = |block: &mut ForeignBlock, row: u32, col: u32, field: &mut String| {
        if !field.is_empty() {
            block.cells.push(ForeignCell {
                row,
                col,
                input: ForeignInput::Typed(std::mem::take(field)),
                look: None,
            });
        }
        block.cols = block.cols.max(col + 1);
    };
    while i < b.len() {
        let at_start = field.is_empty();
        match b[i] {
            b'"' if at_start => {
                // A quoted field: to the next lone quote.
                let mut j = i + 1;
                let mut quoted = String::new();
                let mut closed = false;
                while j < b.len() {
                    if b[j] == b'"' {
                        if b.get(j + 1) == Some(&b'"') {
                            quoted.push('"');
                            j += 2;
                            continue;
                        }
                        closed = true;
                        j += 1;
                        break;
                    }
                    let len = utf8_len(b[j]);
                    quoted.push_str(text.get(j..j + len).unwrap_or(""));
                    j += len;
                }
                if closed && matches!(b.get(j), None | Some(b'\t' | b'\r' | b'\n')) {
                    field = quoted.replace("\r\n", "\n");
                    i = j;
                } else {
                    // Not a quoted field after all: the quote is text.
                    field.push('"');
                    i += 1;
                }
                any_in_row = true;
            }
            b'\t' => {
                push(&mut block, row, col, &mut field);
                col += 1;
                i += 1;
                any_in_row = true;
            }
            b'\r' | b'\n' => {
                push(&mut block, row, col, &mut field);
                if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                i += 1;
                row += 1;
                col = 0;
                any_in_row = false;
            }
            c => {
                let len = utf8_len(c);
                field.push_str(text.get(i..i + len).unwrap_or(""));
                i += len;
                any_in_row = true;
            }
        }
    }
    if any_in_row {
        push(&mut block, row, col, &mut field);
        row += 1;
    }
    block.rows = row;
    if block.cells.is_empty() {
        block.cols = block.cols.min(1);
    }
    block
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(block: &ForeignBlock, row: u32, col: u32) -> Option<String> {
        block
            .cells
            .iter()
            .find(|c| c.row == row && c.col == col)
            .and_then(|c| match &c.input {
                ForeignInput::Typed(t) => Some(t.clone()),
                _ => None,
            })
    }

    #[test]
    fn reads_excels_text() {
        let text = include_str!("../../tests/clipboard/excel/text.txt");
        let block = read_text(text);
        assert_eq!((block.rows, block.cols), (5, 4));
        assert_eq!(typed(&block, 1, 1).as_deref(), Some("1,234.50"));
        assert_eq!(typed(&block, 2, 0).as_deref(), Some("Line one\nline two"));
        assert_eq!(typed(&block, 3, 0).as_deref(), Some("tab\there"));
        assert_eq!(typed(&block, 4, 3).as_deref(), Some("Big"));
        assert_eq!(typed(&block, 4, 1), None);
        // A quote inside a field is text.
        let block = read_text("5\" pipe\tx\n");
        assert_eq!(typed(&block, 0, 0).as_deref(), Some("5\" pipe"));
        assert_eq!(block.rows, 1);
    }
}
