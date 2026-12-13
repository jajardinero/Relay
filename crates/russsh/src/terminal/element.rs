//! Paints the terminal grid: merged background rectangles, text shaped in runs that share a
//! style (snapped to the cell grid), the cursor and IME pre-edit text.

use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use gpui_kit::{prelude::*, *};

use super::colors::{self, Scheme};
use super::view::{TermLayout, TerminalView};
use super::{Geometry, Snapshot, resize};

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

pub struct Prepainted {
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<CursorPaint>,
    ime: Option<(Bounds<Pixels>, ShapedLine, Hsla)>,
    line_height: Pixels,
}

enum CursorPaint {
    Filled(
        Bounds<Pixels>,
        Hsla,
        Option<Box<(Point<Pixels>, ShapedLine)>>,
    ),
    Hollow(Bounds<Pixels>, Hsla),
}

pub fn hsla(color: Rgb) -> Hsla {
    Rgba {
        r: color.r as f32 / 255.0,
        g: color.g as f32 / 255.0,
        b: color.b as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

/// Cell width and line height for a monospace font.
pub fn cell_size(font: &Font, font_size: Pixels, window: &Window) -> Size<Pixels> {
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(font);
    let width = text_system
        .advance(font_id, font_size, 'm')
        .map(|size| size.width)
        .or_else(|_| text_system.em_width(font_id, font_size))
        .unwrap_or(font_size * 0.6);
    let ascent = text_system.ascent(font_id, font_size);
    let descent = text_system.descent(font_id, font_size);
    let natural = f32::from(ascent) + f32::from(descent).abs();
    let height = natural.max(f32::from(font_size) * 1.2).ceil();
    size(width, px(height))
}

#[derive(Clone, PartialEq)]
struct RunStyle {
    fg: Rgb,
    flags: Flags,
    underline: Option<Rgb>,
}

fn decoration_flags(flags: Flags) -> Flags {
    flags & (Flags::BOLD | Flags::ITALIC | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

fn text_run(len: usize, style: &RunStyle, base: &Font) -> TextRun {
    let mut font = base.clone();
    if style.flags.contains(Flags::BOLD) {
        font.weight = FontWeight::BOLD;
    }
    if style.flags.contains(Flags::ITALIC) {
        font.style = FontStyle::Italic;
    }
    let color = hsla(style.fg);
    let underline = style
        .flags
        .intersects(Flags::ALL_UNDERLINES)
        .then(|| UnderlineStyle {
            thickness: px(1.0),
            color: Some(style.underline.map(hsla).unwrap_or(color)),
            wavy: style.flags.contains(Flags::UNDERCURL),
        });
    let strikethrough = style
        .flags
        .contains(Flags::STRIKEOUT)
        .then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: Some(color),
        });
    TextRun {
        len,
        font,
        color,
        background_color: None,
        underline,
        strikethrough,
    }
}

/// A stretch of cells drawn with one `shape_line` call.
struct Segment {
    col: usize,
    text: String,
    runs: Vec<TextRun>,
    style: Option<RunStyle>,
}

impl Segment {
    fn new(col: usize) -> Self {
        Self {
            col,
            text: String::new(),
            runs: Vec::new(),
            style: None,
        }
    }

    fn push(&mut self, cell_text: &str, style: RunStyle, font: &Font) {
        let same = self.style.as_ref() == Some(&style);
        if same && let Some(run) = self.runs.last_mut() {
            run.len += cell_text.len();
        } else {
            self.runs.push(text_run(cell_text.len(), &style, font));
            self.style = Some(style);
        }
        self.text.push_str(cell_text);
    }
}

struct Painter<'a> {
    snapshot: &'a Snapshot,
    scheme: &'static Scheme,
    font: Font,
    font_size: Pixels,
    cell: Size<Pixels>,
    origin: Point<Pixels>,
}

impl Painter<'_> {
    fn cell_origin(&self, row: usize, col: usize) -> Point<Pixels> {
        point(
            self.origin.x + self.cell.width * col as f32,
            self.origin.y + self.cell.height * row as f32,
        )
    }

    fn shape(
        &self,
        segment: Segment,
        row: usize,
        window: &mut Window,
    ) -> Option<(Point<Pixels>, ShapedLine)> {
        if segment.text.is_empty() {
            return None;
        }
        let line = window.text_system().shape_line(
            segment.text.into(),
            self.font_size,
            &segment.runs,
            Some(self.cell.width),
        );
        Some((self.cell_origin(row, segment.col), line))
    }

    fn row(
        &self,
        row: usize,
        rects: &mut Vec<(Bounds<Pixels>, Hsla)>,
        lines: &mut Vec<(Point<Pixels>, ShapedLine)>,
        window: &mut Window,
    ) {
        let snap = self.snapshot;
        let selection_bg = hsla(self.scheme.selection);

        // Backgrounds: merge neighbouring cells of the same color into one rectangle.
        let mut run: Option<(usize, usize, Hsla)> = None;
        let flush = |run: &mut Option<(usize, usize, Hsla)>, rects: &mut Vec<_>| {
            if let Some((start, end, color)) = run.take() {
                let origin = self.cell_origin(row, start);
                let width = self.cell.width * (end - start) as f32;
                rects.push((Bounds::new(origin, size(width, self.cell.height)), color));
            }
        };
        for col in 0..snap.cols {
            let cell = snap.cell(row, col);
            let (_, bg, default_bg) = colors::cell_colors(cell, &snap.colors, self.scheme);
            let color = if snap.is_selected(row, col) {
                Some(selection_bg)
            } else if default_bg {
                None
            } else {
                Some(hsla(bg))
            };
            match (color, &mut run) {
                (Some(c), Some((_, end, current))) if *current == c && *end == col => {
                    *end = col + 1
                }
                (Some(c), _) => {
                    flush(&mut run, rects);
                    run = Some((col, col + 1, c));
                }
                (None, _) => flush(&mut run, rects),
            }
        }
        flush(&mut run, rects);

        // Text: skip trailing blank cells, split at wide characters (each drawn on its own).
        let last = (0..snap.cols).rev().find(|&col| {
            let cell = snap.cell(row, col);
            (cell.c != ' ' && cell.c != '\0')
                || cell
                    .flags
                    .intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        });
        let Some(last) = last else { return };

        let mut segment = Segment::new(0);
        let mut buf = [0u8; 4];
        for col in 0..=last {
            let cell = snap.cell(row, col);
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                if let Some(line) = self.shape(
                    std::mem::replace(&mut segment, Segment::new(col + 1)),
                    row,
                    window,
                ) {
                    lines.push(line);
                }
                continue;
            }
            let (fg, _, _) = colors::cell_colors(cell, &snap.colors, self.scheme);
            let style = RunStyle {
                fg,
                flags: decoration_flags(cell.flags),
                underline: cell
                    .underline_color()
                    .map(|c| colors::resolve(c, &snap.colors, self.scheme)),
            };
            let mut text = String::from(if cell.c == '\0' {
                " "
            } else {
                cell.c.encode_utf8(&mut buf)
            });
            if let Some(extra) = cell.zerowidth() {
                text.extend(extra);
            }

            if cell.flags.contains(Flags::WIDE_CHAR) {
                if let Some(line) = self.shape(
                    std::mem::replace(&mut segment, Segment::new(col)),
                    row,
                    window,
                ) {
                    lines.push(line);
                }
                segment.push(&text, style, &self.font);
                if let Some(line) = self.shape(
                    std::mem::replace(&mut segment, Segment::new(col + 2)),
                    row,
                    window,
                ) {
                    lines.push(line);
                }
            } else {
                segment.push(&text, style, &self.font);
            }
        }
        if let Some(line) = self.shape(segment, row, window) {
            lines.push(line);
        }
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let term = view.term.clone();
        let style = view.style.clone();
        let focused = view.focus.is_focused(window) && window.is_window_active();
        let blink_on = view.blink_on;
        let marked = view.marked.clone();
        let previous = view.geometry;

        let font = font(style.font_family.clone());
        let cell = cell_size(&font, style.font_size, window);
        let cols = (f32::from(bounds.size.width) / f32::from(cell.width))
            .floor()
            .max(2.0) as usize;
        let rows = (f32::from(bounds.size.height) / f32::from(cell.height))
            .floor()
            .max(1.0) as usize;
        let geometry = Geometry {
            cols: cols.min(u16::MAX as usize) as u16,
            rows: rows.min(u16::MAX as usize) as u16,
            cell_width: f32::from(cell.width).round() as u16,
            cell_height: f32::from(cell.height).round() as u16,
        };

        let snapshot = {
            let mut term = term.lock();
            if geometry != previous {
                resize(&mut term, geometry);
            }
            Snapshot::take(&term)
        };
        self.view.update(cx, |view, _| {
            if geometry != previous {
                view.resized(geometry);
            }
            view.layout = Some(TermLayout {
                origin: bounds.origin,
                cell,
                cols: snapshot.cols,
                rows: snapshot.rows,
            });
        });

        let scheme = colors::by_id(&style.color_scheme);
        let painter = Painter {
            snapshot: &snapshot,
            scheme,
            font: font.clone(),
            font_size: style.font_size,
            cell,
            origin: bounds.origin,
        };
        let mut rects = Vec::new();
        let mut lines = Vec::new();
        for row in 0..snapshot.rows {
            painter.row(row, &mut rects, &mut lines, window);
        }

        let mut cursor = None;
        let mut ime = None;
        if let Some((at, shape)) = snapshot.cursor
            && at.line < snapshot.rows
            && at.column.0 < snapshot.cols
        {
            let cell_at = snapshot.cell(at.line, at.column.0);
            let wide = cell_at.flags.contains(Flags::WIDE_CHAR);
            let origin = painter.cell_origin(at.line, at.column.0);
            let width = cell.width * if wide { 2.0 } else { 1.0 };
            let color = hsla(colors::named(
                alacritty_terminal::vte::ansi::NamedColor::Cursor,
                &snapshot.colors,
                scheme,
            ));
            let visible = !style.blink || !focused || blink_on;

            if let Some(text) = marked.filter(|t| !t.is_empty()) {
                let run = TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: hsla(scheme.foreground),
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let line =
                    window
                        .text_system()
                        .shape_line(text.into(), style.font_size, &[run], None);
                let bounds = Bounds::new(origin, size(line.width().max(cell.width), cell.height));
                ime = Some((bounds, line, hsla(scheme.background)));
            } else if visible {
                cursor = match (shape, focused) {
                    (CursorShape::Block, true) => {
                        let glyph = (cell_at.c != ' ' && cell_at.c != '\0').then(|| {
                            let run = text_run(
                                cell_at.c.len_utf8(),
                                &RunStyle {
                                    fg: scheme.background,
                                    flags: decoration_flags(cell_at.flags),
                                    underline: None,
                                },
                                &font,
                            );
                            let line = window.text_system().shape_line(
                                cell_at.c.to_string().into(),
                                style.font_size,
                                &[run],
                                None,
                            );
                            Box::new((origin, line))
                        });
                        Some(CursorPaint::Filled(
                            Bounds::new(origin, size(width, cell.height)),
                            color,
                            glyph,
                        ))
                    }
                    (CursorShape::Beam, _) => Some(CursorPaint::Filled(
                        Bounds::new(origin, size(px(2.0), cell.height)),
                        color,
                        None,
                    )),
                    (CursorShape::Underline, _) => Some(CursorPaint::Filled(
                        Bounds::new(
                            point(origin.x, origin.y + cell.height - px(2.0)),
                            size(width, px(2.0)),
                        ),
                        color,
                        None,
                    )),
                    (CursorShape::Hidden, _) => None,
                    _ => Some(CursorPaint::Hollow(
                        Bounds::new(origin, size(width, cell.height)),
                        color,
                    )),
                };
            }
        }

        Prepainted {
            rects,
            lines,
            cursor,
            ime,
            line_height: cell.height,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepainted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (rect, color) in &prepainted.rects {
                window.paint_quad(fill(*rect, *color));
            }
            for (origin, line) in &prepainted.lines {
                let _ = line.paint(
                    *origin,
                    prepainted.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            match &prepainted.cursor {
                Some(CursorPaint::Filled(rect, color, glyph)) => {
                    window.paint_quad(fill(*rect, *color));
                    if let Some(glyph) = glyph {
                        let (origin, line) = &**glyph;
                        let _ = line.paint(
                            *origin,
                            prepainted.line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
                Some(CursorPaint::Hollow(rect, color)) => {
                    window.paint_quad(outline(*rect, *color, BorderStyle::Solid));
                }
                None => {}
            }
            if let Some((rect, line, background)) = &prepainted.ime {
                window.paint_quad(fill(*rect, *background));
                let _ = line.paint(
                    rect.origin,
                    prepainted.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        });
    }
}
