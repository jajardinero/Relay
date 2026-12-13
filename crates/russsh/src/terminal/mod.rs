//! Terminal emulation on top of `alacritty_terminal`.
//!
//! The SSH session task parses remote output into the [`Term`] on a tokio thread; the UI only
//! locks it briefly to take a [`Snapshot`] for painting or to apply selection and scrolling.

pub mod colors;
pub mod element;
pub mod keys;
pub mod mouse;
pub mod view;

use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Point;
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Config;
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::vte::ansi::CursorShape;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Forwards terminal events (replies to queries, title changes, bells) to the SSH session.
///
/// `send_event` runs while the terminal is locked, so it must never lock it again.
#[derive(Clone)]
pub struct Listener(UnboundedSender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub type Term = alacritty_terminal::Term<Listener>;
pub type SharedTerm = Arc<FairMutex<Term>>;

pub fn new_term(
    cols: usize,
    rows: usize,
    scrollback: usize,
) -> (SharedTerm, UnboundedReceiver<Event>) {
    let (tx, rx) = unbounded_channel();
    let config = Config {
        scrolling_history: scrollback,
        ..Config::default()
    };
    let size = TermSize::new(cols.max(2), rows.max(1));
    let term = alacritty_terminal::Term::new(config, &size, Listener(tx));
    (Arc::new(FairMutex::new(term)), rx)
}

/// The terminal size in cells plus the cell size in pixels (reported to the server and to
/// programs that ask with `CSI 14 t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        }
    }
}

impl Geometry {
    pub fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }

    pub fn pixel_width(self) -> u32 {
        self.cols as u32 * self.cell_width as u32
    }

    pub fn pixel_height(self) -> u32 {
        self.rows as u32 * self.cell_height as u32
    }
}

pub fn resize(term: &mut Term, geometry: Geometry) {
    term.resize(TermSize::new(
        geometry.cols.max(2) as usize,
        geometry.rows.max(1) as usize,
    ));
}

/// Everything needed to paint one frame, copied out of the terminal so the lock is held briefly.
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    /// `rows * cols` cells of the visible viewport, row-major.
    pub cells: Vec<Cell>,
    /// Cursor position in viewport coordinates, if it is visible.
    pub cursor: Option<(Point<usize>, CursorShape)>,
    pub selection: Option<SelectionRange>,
    pub display_offset: usize,
    pub colors: Colors,
}

impl Snapshot {
    pub fn take(term: &Term) -> Self {
        let content = term.renderable_content();
        let cols = term.columns();
        let rows = term.screen_lines();
        let display_offset = content.display_offset;
        let mut cells = vec![Cell::default(); cols * rows];
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + display_offset as i32;
            let col = indexed.point.column.0;
            if line >= 0 && (line as usize) < rows && col < cols {
                cells[line as usize * cols + col] = indexed.cell.clone();
            }
        }

        let cursor =
            alacritty_terminal::term::point_to_viewport(display_offset, content.cursor.point)
                .filter(|p| p.line < rows && content.cursor.shape != CursorShape::Hidden)
                .map(|p| (p, content.cursor.shape));

        Self {
            cols,
            rows,
            cells,
            cursor,
            selection: content.selection,
            display_offset,
            colors: *content.colors,
        }
    }

    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.cells[row * self.cols + col]
    }

    /// Whether the viewport cell is selected.
    pub fn is_selected(&self, row: usize, col: usize) -> bool {
        let Some(selection) = &self.selection else {
            return false;
        };
        let point = alacritty_terminal::term::viewport_to_point(
            self.display_offset,
            Point::new(row, alacritty_terminal::index::Column(col)),
        );
        selection.contains(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn feed(term: &SharedTerm, bytes: &[u8]) {
        let mut processor: Processor<StdSyncHandler> = Processor::new();
        processor.advance(&mut *term.lock(), bytes);
    }

    #[test]
    fn snapshots_visible_text_and_cursor() {
        let (term, _events) = new_term(20, 5, 100);
        feed(&term, b"hello\r\n\x1b[31mred\x1b[0m");
        let snap = Snapshot::take(&term.lock());
        assert_eq!((snap.cols, snap.rows), (20, 5));
        assert_eq!(snap.cell(0, 0).c, 'h');
        assert_eq!(snap.cell(1, 2).c, 'd');
        let (cursor, _) = snap.cursor.unwrap();
        assert_eq!((cursor.line, cursor.column.0), (1, 3));
    }

    #[test]
    fn device_status_queries_produce_replies() {
        let (term, mut events) = new_term(20, 5, 100);
        feed(&term, b"\x1b[6n");
        match events.try_recv().unwrap() {
            Event::PtyWrite(reply) => assert_eq!(reply, "\x1b[1;1R"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn resizes_and_scrolls_back() {
        let (term, _events) = new_term(10, 3, 100);
        feed(&term, b"1\r\n2\r\n3\r\n4\r\n5");
        {
            let mut term = term.lock();
            term.scroll_display(alacritty_terminal::grid::Scroll::Delta(2));
        }
        let snap = Snapshot::take(&term.lock());
        assert_eq!(snap.display_offset, 2);
        assert_eq!(snap.cell(0, 0).c, '1');

        resize(
            &mut term.lock(),
            Geometry {
                cols: 30,
                rows: 8,
                ..Default::default()
            },
        );
        let snap = Snapshot::take(&term.lock());
        assert_eq!((snap.cols, snap.rows), (30, 8));
    }
}
