//! The interactive terminal: keyboard, IME, mouse, selection and clipboard. Painting is done by
//! [`TerminalElement`](super::element::TerminalElement).

use std::ops::Range;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Direction, Point as GridPoint};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{
    ClearMode, CursorShape, CursorStyle as TermCursorStyle, Handler as _,
};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::{prelude::*, *};
use tokio::sync::mpsc::UnboundedSender;

use super::element::TerminalElement;
use super::keys::{self, Mods};
use super::mouse::{self, Action as MouseAction, Button as MouseBtn};
use super::{Geometry, SharedTerm};
use crate::ssh::SessionCmd;
use crate::store::settings::CursorPref;

gpui_kit::actions!(
    terminal,
    [
        Copy,
        Paste,
        SendTab,
        SendBackTab,
        SendInterrupt,
        ScrollPageUp,
        ScrollPageDown,
        ClearScrollback
    ]
);

pub const CONTEXT: &str = "Terminal";
const BLINK_INTERVAL: Duration = Duration::from_millis(530);

/// Keys the terminal must receive even though GPUI Kit's root binds them (Tab moves focus and
/// Ctrl+C copies everywhere else), plus the terminal's own shortcuts.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", SendTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SendBackTab, Some(CONTEXT)),
        KeyBinding::new("ctrl-c", SendInterrupt, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-c", Copy, Some(CONTEXT)),
        KeyBinding::new("ctrl-shift-v", Paste, Some(CONTEXT)),
        KeyBinding::new("shift-insert", Paste, Some(CONTEXT)),
        KeyBinding::new("shift-pageup", ScrollPageUp, Some(CONTEXT)),
        KeyBinding::new("shift-pagedown", ScrollPageDown, Some(CONTEXT)),
    ]
}

#[derive(Clone, Debug, PartialEq)]
pub struct TermStyle {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub color_scheme: SharedString,
    pub cursor: CursorPref,
    pub blink: bool,
    pub copy_on_select: bool,
}

impl TermStyle {
    pub fn term_cursor(&self) -> TermCursorStyle {
        TermCursorStyle {
            shape: match self.cursor {
                CursorPref::Block => CursorShape::Block,
                CursorPref::Bar => CursorShape::Beam,
                CursorPref::Underline => CursorShape::Underline,
            },
            blinking: self.blink,
        }
    }
}

/// Where the grid was laid out in the last frame, for mapping mouse positions to cells.
#[derive(Clone, Copy, Debug)]
pub struct TermLayout {
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub cols: usize,
    pub rows: usize,
}

pub struct TerminalView {
    pub(super) term: SharedTerm,
    sender: Option<UnboundedSender<SessionCmd>>,
    pub(super) focus: FocusHandle,
    pub(super) style: TermStyle,
    pub(super) layout: Option<TermLayout>,
    pub(super) geometry: Geometry,
    /// IME pre-edit text, drawn at the cursor until committed.
    pub(super) marked: Option<String>,
    pub(super) blink_on: bool,
    focused: bool,
    selecting: bool,
    /// The button being reported to a program that tracks the mouse.
    reporting: Option<MouseBtn>,
    scroll_px: f32,
    last_input: Instant,
    _subscriptions: Vec<Subscription>,
    _blink: Task<()>,
}

impl TerminalView {
    pub fn new(
        term: SharedTerm,
        style: TermStyle,
        scrollback: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, cx| this.focus_changed(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.focus_changed(false, cx)),
        ];
        let blink = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                if this.update(cx, |this, cx| this.blink_tick(cx)).is_err() {
                    break;
                }
            }
        });
        term.lock().set_options(alacritty_terminal::term::Config {
            default_cursor_style: style.term_cursor(),
            scrolling_history: scrollback,
            ..Default::default()
        });
        Self {
            term,
            sender: None,
            focus,
            style,
            layout: None,
            geometry: Geometry::default(),
            marked: None,
            blink_on: true,
            focused: false,
            selecting: false,
            reporting: None,
            scroll_px: 0.0,
            last_input: Instant::now(),
            _subscriptions: subscriptions,
            _blink: blink,
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    pub fn set_sender(&mut self, sender: Option<UnboundedSender<SessionCmd>>) {
        self.sender = sender;
    }

    pub fn set_style(&mut self, style: TermStyle, scrollback: usize, cx: &mut Context<Self>) {
        if self.style != style {
            self.style = style;
            cx.notify();
        }
        let mut term = self.term.lock();
        term.set_options(alacritty_terminal::term::Config {
            default_cursor_style: self.style.term_cursor(),
            scrolling_history: scrollback,
            ..Default::default()
        });
    }

    /// Called by the element when the grid size changes.
    pub(super) fn resized(&mut self, geometry: Geometry) {
        self.geometry = geometry;
        self.send(SessionCmd::Resize(geometry));
    }

    fn send(&self, cmd: SessionCmd) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(cmd);
        }
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Sends typed or pasted bytes: jumps back to the live screen and clears the selection.
    pub fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            term.selection = None;
        }
        self.blink_on = true;
        self.last_input = Instant::now();
        self.send(SessionCmd::Input(bytes));
        cx.notify();
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.focused = focused;
        self.blink_on = true;
        if self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.send(SessionCmd::Input(mouse::focus(focused).to_vec()));
        }
        cx.notify();
    }

    fn blink_tick(&mut self, cx: &mut Context<Self>) {
        let should_blink =
            self.style.blink && self.focused && self.last_input.elapsed() > BLINK_INTERVAL;
        if should_blink {
            self.blink_on = !self.blink_on;
            cx.notify();
        } else if !self.blink_on {
            self.blink_on = true;
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        if m.platform {
            return;
        }
        let mods = Mods {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
        };
        let app_cursor = self.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::encode(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            mods,
            app_cursor,
        ) {
            cx.stop_propagation();
            self.input(bytes, cx);
        }
        // Anything else is plain text: it arrives through `replace_text_in_range`.
    }

    fn send_tab(&mut self, _: &SendTab, _: &mut Window, cx: &mut Context<Self>) {
        self.input(b"\t".to_vec(), cx);
    }

    fn send_back_tab(&mut self, _: &SendBackTab, _: &mut Window, cx: &mut Context<Self>) {
        self.input(b"\x1b[Z".to_vec(), cx);
    }

    fn send_interrupt(&mut self, _: &SendInterrupt, _: &mut Window, cx: &mut Context<Self>) {
        self.input(vec![0x03], cx);
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.input(mouse::paste(text, bracketed), cx);
    }

    fn scroll_page(&mut self, up: bool, cx: &mut Context<Self>) {
        self.term
            .lock()
            .scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
        cx.notify();
    }

    fn clear_scrollback(&mut self, _: &ClearScrollback, _: &mut Window, cx: &mut Context<Self>) {
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        term.clear_screen(ClearMode::Saved);
        drop(term);
        cx.notify();
    }

    /// Maps a window position to a viewport cell and the half of the cell it falls in.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize, Direction)> {
        let layout = self.layout?;
        let x = f32::from(position.x - layout.origin.x).max(0.0);
        let y = f32::from(position.y - layout.origin.y).max(0.0);
        let cw = f32::from(layout.cell.width);
        let lh = f32::from(layout.cell.height);
        if cw <= 0.0 || lh <= 0.0 || layout.cols == 0 || layout.rows == 0 {
            return None;
        }
        let col = ((x / cw) as usize).min(layout.cols - 1);
        let row = ((y / lh) as usize).min(layout.rows - 1);
        let side = if x / cw - col as f32 > 0.5 {
            Direction::Right
        } else {
            Direction::Left
        };
        Some((row, col, side))
    }

    fn grid_point(&self, row: usize, col: usize) -> GridPoint {
        let offset = self.term.lock().grid().display_offset();
        alacritty_terminal::term::viewport_to_point(offset, GridPoint::new(row, Column(col)))
    }

    /// Whether mouse events go to the program instead of selecting text (Shift overrides).
    fn reports_mouse(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report(
        &mut self,
        button: MouseBtn,
        action: MouseAction,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) {
        let Some((row, col, _)) = self.cell_at(position) else {
            return;
        };
        let mods = Mods {
            ctrl: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
        };
        let sgr = self.mode().contains(TermMode::SGR_MOUSE);
        if let Some(bytes) = mouse::report(button, action, col, row, mods, sgr) {
            self.send(SessionCmd::Input(bytes));
        }
    }

    fn mouse_down(
        &mut self,
        button: MouseBtn,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        if self.reports_mouse(event.modifiers.shift) {
            self.reporting = Some(button);
            self.report(button, MouseAction::Press, event.position, event.modifiers);
            return;
        }
        match button {
            MouseBtn::Left => {
                let Some((row, col, side)) = self.cell_at(event.position) else {
                    return;
                };
                let ty = match event.click_count {
                    2 => SelectionType::Semantic,
                    n if n >= 3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let point = self.grid_point(row, col);
                self.term.lock().selection = Some(Selection::new(ty, point, side));
                self.selecting = true;
                cx.notify();
            }
            MouseBtn::Middle => {
                // Only X11 and Wayland have a primary selection; macOS terminals paste the
                // clipboard on a middle click instead.
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                let item = cx.read_from_primary();
                #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                let item = cx.read_from_clipboard();
                if let Some(text) = item.and_then(|item| item.text()) {
                    self.paste_text(&text, cx);
                }
            }
            _ => {}
        }
    }

    fn mouse_up(&mut self, button: MouseBtn, event: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.reporting == Some(button) {
            self.reporting = None;
            self.report(
                button,
                MouseAction::Release,
                event.position,
                event.modifiers,
            );
            return;
        }
        if button == MouseBtn::Left && self.selecting {
            self.selecting = false;
            let text = {
                let mut term = self.term.lock();
                if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    term.selection = None;
                }
                term.selection_to_string().filter(|t| !t.is_empty())
            };
            if let Some(text) = text {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                cx.write_to_primary(ClipboardItem::new_string(text.clone()));
                if self.style.copy_on_select {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            cx.notify();
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.reporting.is_some()
            || (event.pressed_button.is_none() && self.reports_mouse(event.modifiers.shift))
        {
            let mode = self.mode();
            let button = self.reporting.unwrap_or(MouseBtn::None);
            let wanted = if button == MouseBtn::None {
                mode.contains(TermMode::MOUSE_MOTION)
            } else {
                mode.intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG)
            };
            if wanted {
                self.report(button, MouseAction::Motion, event.position, event.modifiers);
            }
            return;
        }
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(layout) = self.layout else { return };
        // Drag above or below the grid to scroll the selection into history.
        let top = layout.origin.y;
        let bottom = layout.origin.y + layout.cell.height * layout.rows as f32;
        if event.position.y < top {
            self.term.lock().scroll_display(Scroll::Delta(1));
        } else if event.position.y > bottom {
            self.term.lock().scroll_display(Scroll::Delta(-1));
        }
        if let Some((row, col, side)) = self.cell_at(event.position) {
            let point = self.grid_point(row, col);
            if let Some(selection) = self.term.lock().selection.as_mut() {
                selection.update(point, side);
            }
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else { return };
        let line_height = layout.cell.height;
        self.scroll_px += f32::from(event.delta.pixel_delta(line_height).y);
        let lines = (self.scroll_px / f32::from(line_height)) as i32;
        if lines == 0 {
            return;
        }
        self.scroll_px -= lines as f32 * f32::from(line_height);

        let mode = self.mode();
        if self.reports_mouse(event.modifiers.shift) {
            let button = if lines > 0 {
                MouseBtn::WheelUp
            } else {
                MouseBtn::WheelDown
            };
            for _ in 0..lines.unsigned_abs() {
                self.report(button, MouseAction::Press, event.position, event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !event.modifiers.shift
        {
            self.send(SessionCmd::Input(mouse::alternate_scroll(
                lines,
                mode.contains(TermMode::APP_CURSOR),
            )));
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    /// Where the cursor cell is on screen, for placing IME candidate windows.
    fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        let layout = self.layout?;
        let term = self.term.lock();
        let content = term.renderable_content();
        let at = alacritty_terminal::term::point_to_viewport(
            content.display_offset,
            content.cursor.point,
        )?;
        Some(Bounds::new(
            point(
                layout.origin.x + layout.cell.width * at.column.0 as f32,
                layout.origin.y + layout.cell.height * at.line as f32,
            ),
            layout.cell,
        ))
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_deref()?;
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(utf16.len())..range.end.min(utf16.len());
        *adjusted_range = Some(range.clone());
        String::from_utf16(&utf16[range]).ok()
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.input(text.as_bytes().to_vec(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.cursor_bounds()
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reporting = self.mode().intersects(TermMode::MOUSE_MODE);
        let has_selection = self.term.lock().selection.is_some();
        let focus = self.focus.clone();
        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .when(reporting, |el| el.cursor(CursorStyle::Arrow))
            .when(!reporting, |el| el.cursor(CursorStyle::IBeam))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::send_tab))
            .on_action(cx.listener(Self::send_back_tab))
            .on_action(cx.listener(Self::send_interrupt))
            .on_action(cx.listener(Self::clear_scrollback))
            .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| this.scroll_page(true, cx)))
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| this.scroll_page(false, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    this.mouse_down(MouseBtn::Left, e, w, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    this.mouse_down(MouseBtn::Middle, e, w, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &MouseDownEvent, w, cx| {
                    if this.reports_mouse(e.modifiers.shift) {
                        this.mouse_down(MouseBtn::Right, e, w, cx);
                        cx.stop_propagation();
                    } else {
                        this.focus.focus(w, cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(MouseBtn::Left, e, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(MouseBtn::Left, e, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(MouseBtn::Middle, e, cx)),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(MouseBtn::Right, e, cx)),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement::new(cx.entity()))
            .context_menu(move |menu, _, _| {
                menu.action_context(focus.clone())
                    .menu_with_disabled("Copy", Box::new(Copy), !has_selection)
                    .menu("Paste", Box::new(Paste))
                    .separator()
                    .menu("Clear scrollback", Box::new(ClearScrollback))
            })
    }
}

#[cfg(test)]
mod tests {
    // GPUI's `test` macro expands to `#[test]`; keep that pointing at Rust's built-in one.
    use core::prelude::v1::test;

    use super::*;
    use crate::terminal::new_term;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    }

    fn open(
        cx: &mut TestAppContext,
    ) -> (
        AnyWindowHandle,
        Entity<TerminalView>,
        UnboundedReceiver<SessionCmd>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.bind_keys(key_bindings());
        });
        let (tx, rx) = unbounded_channel();
        let (window, view) = cx.update(|cx| {
            let bounds = Bounds::new(Point::default(), size(px(800.), px(600.)));
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let (term, _) = new_term(80, 24, 100);
                    let style = TermStyle {
                        font_family: gpui_kit::component::ActiveTheme::theme(&*cx)
                            .mono_font_family
                            .clone(),
                        font_size: px(14.),
                        color_scheme: crate::terminal::colors::DEFAULT_SCHEME.into(),
                        cursor: CursorPref::Block,
                        blink: false,
                        copy_on_select: false,
                    };
                    cx.new(|cx| {
                        let mut view = TerminalView::new(term, style, 100, window, cx);
                        view.set_sender(Some(tx));
                        view
                    })
                },
            )
            .expect("open test window")
        });
        cx.update_window(window, |_, window, cx| {
            let focus = view.read(cx).focus.clone();
            focus.focus(window, cx);
        })
        .unwrap();
        draw(window, cx);
        (window, view, rx)
    }

    /// Everything typed since the last call, ignoring resizes.
    fn typed(rx: &mut UnboundedReceiver<SessionCmd>) -> Vec<u8> {
        let mut bytes = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let SessionCmd::Input(input) = cmd {
                bytes.extend(input);
            }
        }
        bytes
    }

    #[gpui_kit::test]
    fn keys_reach_the_terminal_before_app_bindings(cx: &mut TestAppContext) {
        let (window, _view, mut rx) = open(cx);
        let _ = typed(&mut rx);
        for (key, expected) in [
            ("tab", b"\t".to_vec()),
            ("shift-tab", b"\x1b[Z".to_vec()),
            ("ctrl-c", vec![0x03]),
            ("ctrl-d", vec![0x04]),
            ("enter", b"\r".to_vec()),
            ("up", b"\x1b[A".to_vec()),
            ("escape", b"\x1b".to_vec()),
            ("alt-b", b"\x1bb".to_vec()),
        ] {
            cx.simulate_keystrokes(window, key);
            assert_eq!(typed(&mut rx), expected, "key {key}");
        }
    }

    #[gpui_kit::test]
    fn text_arrives_through_the_input_method(cx: &mut TestAppContext) {
        let (window, _view, mut rx) = open(cx);
        let _ = typed(&mut rx);
        cx.simulate_input(window, "ls é");
        assert_eq!(typed(&mut rx), "ls é".as_bytes());
    }

    #[gpui_kit::test]
    fn first_frame_reports_the_grid_size(cx: &mut TestAppContext) {
        let (_window, view, mut rx) = open(cx);
        let mut resized = None;
        while let Ok(cmd) = rx.try_recv() {
            if let SessionCmd::Resize(g) = cmd {
                resized = Some(g);
            }
        }
        let geometry = resized.expect("the first frame sends the terminal size");
        assert!(geometry.cols > 10 && geometry.rows > 5, "{geometry:?}");
        cx.update(|cx| assert_eq!(view.read(cx).geometry(), geometry));
    }
}
