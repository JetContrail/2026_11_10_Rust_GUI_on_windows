use paint_domain::{CanvasSize, DrawOp, PixelRect, Point};

use crate::{ToolKind, ToolSettings};

/// Minimum distance (canvas px) between recorded stroke points. Filters
/// redundant pointer samples without visibly changing the stroke.
const MIN_POINT_DISTANCE: f32 = 0.5;

/// What the application layer must do in response to an input event.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolEvent {
    /// Show `op` as an uncommitted preview (replaces any previous preview).
    Preview(DrawOp),
    /// Commit `op` to the drawing layer (undoable); removes the preview.
    Commit(DrawOp),
    /// Discard the preview without committing.
    CancelPreview,
    /// The selection rectangle changed (`None` = no selection).
    Selection(Option<PixelRect>),
    /// Preview the content of `from` moved by `(dx, dy)` (replaces any
    /// previous preview).
    MovePreview { from: PixelRect, dx: i32, dy: i32 },
    /// Commit moving the content of `from` by `(dx, dy)` as one undo step:
    /// `from` becomes transparent, the content is drawn at the destination.
    MoveCommit { from: PixelRect, dx: i32, dy: i32 },
}

#[derive(Debug, Clone, PartialEq)]
enum Gesture {
    Idle,
    /// Freehand stroke. `line_end` is set while Shift is held: the
    /// preview is a straight line from the last point to `line_end`.
    Stroke {
        points: Vec<Point>,
        line_end: Option<Point>,
    },
    /// Straight-line tool: press = start, release = end.
    Line {
        start: Point,
        end: Point,
    },
    Selecting {
        anchor: Point,
    },
    /// Right-button drag of the selected content.
    Moving {
        start: Point,
        from: PixelRect,
        dx: i32,
        dy: i32,
    },
}

/// State machine turning pointer input into [`ToolEvent`]s.
///
/// All points are in canvas pixel coordinates (the UI converts screen
/// coordinates using the zoom/scroll transform before calling).
#[derive(Debug, Clone)]
pub struct ToolController {
    tool: ToolKind,
    settings: ToolSettings,
    gesture: Gesture,
    selection: Option<PixelRect>,
    shift: bool,
    /// Canvas size of the last move gesture (to clip the moved selection).
    canvas: Option<CanvasSize>,
}

impl Default for ToolController {
    fn default() -> Self {
        Self::new(ToolSettings::default())
    }
}

impl ToolController {
    pub fn new(settings: ToolSettings) -> Self {
        Self {
            tool: ToolKind::default(),
            settings,
            gesture: Gesture::Idle,
            selection: None,
            shift: false,
            canvas: None,
        }
    }

    pub const fn tool(&self) -> ToolKind {
        self.tool
    }

    pub const fn settings(&self) -> ToolSettings {
        self.settings
    }

    pub fn settings_mut(&mut self) -> &mut ToolSettings {
        &mut self.settings
    }

    /// The selection; while its content is being moved, the rectangle at
    /// the current destination (clipped to the canvas).
    pub fn selection(&self) -> Option<PixelRect> {
        match self.gesture {
            Gesture::Moving { from, dx, dy, .. } => self.moved_rect(from, dx, dy),
            _ => self.selection,
        }
    }

    /// Replaces the selection (e.g. with the pasted area).
    pub fn select(&mut self, rect: Option<PixelRect>) -> Option<ToolEvent> {
        self.set_selection(rect.filter(|r| !r.is_empty()))
    }

    fn moved_rect(&self, from: PixelRect, dx: i32, dy: i32) -> Option<PixelRect> {
        let canvas = self.canvas?;
        Some(from.translated(dx, dy, canvas)).filter(|r| !r.is_empty())
    }

    /// `true` while a drag gesture is in progress.
    pub fn is_active(&self) -> bool {
        self.gesture != Gesture::Idle
    }

    /// Switches tool, cancelling any gesture in progress. The selection is
    /// kept so the user can still press Delete after switching.
    pub fn set_tool(&mut self, tool: ToolKind) -> Vec<ToolEvent> {
        let events = self.cancel();
        self.tool = tool;
        events
    }

    /// Updates the Shift modifier state. While Shift is held during a pen
    /// or eraser drag, the segment from the point where Shift was pressed to
    /// the cursor is previewed as a straight line; releasing Shift fixes the
    /// line and freehand drawing continues within the same stroke.
    pub fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
        if !shift
            && let Gesture::Stroke { points, line_end } = &mut self.gesture
            && let Some(end) = line_end.take()
        {
            push_point(points, end);
        }
    }

    /// Pointer button pressed at `p`.
    pub fn press(&mut self, p: Point, _canvas: CanvasSize) -> Vec<ToolEvent> {
        let mut events = self.cancel();
        if !p.is_finite() {
            return events;
        }
        match self.tool {
            ToolKind::Pen | ToolKind::Eraser => {
                self.gesture = Gesture::Stroke {
                    points: vec![p],
                    line_end: None,
                };
                events.extend(self.stroke_op().map(ToolEvent::Preview));
            }
            ToolKind::Line => {
                self.gesture = Gesture::Line { start: p, end: p };
                events.extend(self.stroke_op().map(ToolEvent::Preview));
            }
            ToolKind::Select => {
                self.gesture = Gesture::Selecting { anchor: p };
                events.extend(self.set_selection(None));
            }
            ToolKind::Text => {}
        }
        events
    }

    /// Secondary (right) button pressed at `p`: starts moving the selected
    /// content when `p` is inside the selection. Returns nothing otherwise
    /// (and while another gesture is in progress).
    pub fn secondary_press(&mut self, p: Point, canvas: CanvasSize) -> Vec<ToolEvent> {
        if self.is_active() || !p.is_finite() || p.x < 0.0 || p.y < 0.0 {
            return Vec::new();
        }
        if let Some(from) = self
            .selection
            .filter(|r| r.contains(p.x.floor() as u32, p.y.floor() as u32))
        {
            self.canvas = Some(canvas);
            self.gesture = Gesture::Moving {
                start: p,
                from,
                dx: 0,
                dy: 0,
            };
        }
        Vec::new()
    }

    /// Pointer moved to `p` while the button is held.
    pub fn drag(&mut self, p: Point, canvas: CanvasSize) -> Vec<ToolEvent> {
        if !p.is_finite() {
            return Vec::new();
        }
        let shift = self.shift;
        match &mut self.gesture {
            Gesture::Idle => Vec::new(),
            Gesture::Stroke { points, line_end } => {
                let changed = if shift {
                    let changed = *line_end != Some(p);
                    *line_end = Some(p);
                    changed
                } else {
                    let fixed = line_end.take().is_some_and(|end| push_point(points, end));
                    push_point(points, p) || fixed
                };
                if !changed {
                    return Vec::new();
                }
                self.preview()
            }
            Gesture::Line { end, .. } => {
                if *end == p {
                    return Vec::new();
                }
                *end = p;
                self.preview()
            }
            Gesture::Selecting { anchor } => {
                let rect = PixelRect::from_corners(*anchor, p, canvas);
                let rect = (!rect.is_empty()).then_some(rect);
                self.set_selection(rect).into_iter().collect()
            }
            Gesture::Moving {
                start,
                from,
                dx,
                dy,
            } => {
                let offset = (clamp_offset(p.x - start.x), clamp_offset(p.y - start.y));
                if offset == (*dx, *dy) {
                    return Vec::new();
                }
                (*dx, *dy) = offset;
                vec![ToolEvent::MovePreview {
                    from: *from,
                    dx: *dx,
                    dy: *dy,
                }]
            }
        }
    }

    /// Pointer button released at `p`. A press/release without movement
    /// commits a single-point stroke (a dot) for pen and eraser.
    pub fn release(&mut self, p: Point, canvas: CanvasSize) -> Vec<ToolEvent> {
        let mut events = self.drag(p, canvas);
        let gesture = std::mem::replace(&mut self.gesture, Gesture::Idle);
        if let Gesture::Moving { from, dx, dy, .. } = gesture {
            if (dx, dy) == (0, 0) {
                events.push(ToolEvent::CancelPreview);
            } else {
                events.push(ToolEvent::MoveCommit { from, dx, dy });
                let moved = self.moved_rect(from, dx, dy);
                events.extend(self.set_selection(moved));
            }
            return events;
        }
        if let Some(points) = gesture_points(gesture) {
            events.extend(self.make_stroke(points).map(ToolEvent::Commit));
        }
        events
    }

    /// Aborts the gesture in progress (e.g. pointer capture lost).
    pub fn cancel(&mut self) -> Vec<ToolEvent> {
        match std::mem::replace(&mut self.gesture, Gesture::Idle) {
            Gesture::Stroke { .. } | Gesture::Line { .. } | Gesture::Moving { .. } => {
                vec![ToolEvent::CancelPreview]
            }
            Gesture::Idle | Gesture::Selecting { .. } => Vec::new(),
        }
    }

    /// Delete key: range-erase the selection. The selection is kept so
    /// the result is visible in place; returns nothing without selection.
    pub fn delete_selection(&self) -> Option<ToolEvent> {
        self.selection
            .filter(|rect| !rect.is_empty())
            .map(|rect| ToolEvent::Commit(DrawOp::ClearRect { rect }))
    }

    /// Cancels a right-button move in progress (the selection stays where
    /// it was).
    pub fn cancel_move(&mut self) -> Vec<ToolEvent> {
        if matches!(self.gesture, Gesture::Moving { .. }) {
            self.cancel()
        } else {
            Vec::new()
        }
    }

    /// Clears the selection (Esc).
    pub fn clear_selection(&mut self) -> Option<ToolEvent> {
        self.set_selection(None)
    }

    fn set_selection(&mut self, rect: Option<PixelRect>) -> Option<ToolEvent> {
        (self.selection != rect).then(|| {
            self.selection = rect;
            ToolEvent::Selection(rect)
        })
    }

    fn stroke_op(&self) -> Option<DrawOp> {
        gesture_points(self.gesture.clone()).and_then(|points| self.make_stroke(points))
    }

    fn preview(&self) -> Vec<ToolEvent> {
        self.stroke_op()
            .map(ToolEvent::Preview)
            .into_iter()
            .collect()
    }

    fn make_stroke(&self, points: Vec<Point>) -> Option<DrawOp> {
        if points.is_empty() {
            return None;
        }
        Some(match self.tool {
            ToolKind::Pen | ToolKind::Line => DrawOp::Stroke {
                color: self.settings.color,
                width: self.settings.pen_width,
                points,
            },
            ToolKind::Eraser => DrawOp::Erase {
                width: self.settings.eraser_width,
                points,
            },
            ToolKind::Select | ToolKind::Text => return None,
        })
    }
}

/// Appends `p` unless it is within [`MIN_POINT_DISTANCE`] of the last
/// point. Returns whether the point was added.
fn push_point(points: &mut Vec<Point>, p: Point) -> bool {
    if points
        .last()
        .is_some_and(|last| last.distance(p) < MIN_POINT_DISTANCE)
    {
        return false;
    }
    points.push(p);
    true
}

/// The polyline a drawing gesture would commit (including any pending
/// Shift line segment); `None` for non-drawing gestures.
fn gesture_points(gesture: Gesture) -> Option<Vec<Point>> {
    match gesture {
        Gesture::Stroke {
            mut points,
            line_end,
        } => {
            if let Some(end) = line_end {
                push_point(&mut points, end);
            }
            Some(points)
        }
        Gesture::Line { start, end } => {
            let mut points = vec![start];
            push_point(&mut points, end);
            Some(points)
        }
        Gesture::Idle | Gesture::Selecting { .. } | Gesture::Moving { .. } => None,
    }
}

/// Rounds a move distance to whole pixels. Larger distances than the
/// maximum canvas size move the content off the canvas anyway.
fn clamp_offset(d: f32) -> i32 {
    let max = CanvasSize::MAX_DIMENSION as f32 * 2.0;
    d.round().clamp(-max, max) as i32
}

#[cfg(test)]
mod tests {
    use paint_domain::{Color, StrokeWidth};

    use super::*;

    const CANVAS: CanvasSize = CanvasSize {
        width: 100,
        height: 80,
    };

    fn pt(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn committed(events: &[ToolEvent]) -> Vec<&DrawOp> {
        events
            .iter()
            .filter_map(|e| match e {
                ToolEvent::Commit(op) => Some(op),
                _ => None,
            })
            .collect()
    }

    fn pen() -> ToolController {
        ToolController::new(ToolSettings {
            color: Color::rgb(255, 0, 0),
            pen_width: StrokeWidth::Px8,
            eraser_width: StrokeWidth::Px32,
        })
    }

    #[test]
    fn click_draws_a_dot() {
        let mut t = pen();
        let press = t.press(pt(10.0, 10.0), CANVAS);
        assert!(matches!(press.as_slice(), [ToolEvent::Preview(_)]));
        let events = t.release(pt(10.0, 10.0), CANVAS);
        assert_eq!(
            committed(&events),
            [&DrawOp::Stroke {
                color: Color::rgb(255, 0, 0),
                width: StrokeWidth::Px8,
                points: vec![pt(10.0, 10.0)],
            }]
        );
        assert!(!t.is_active());
    }

    #[test]
    fn drag_records_freehand_points_with_preview() {
        let mut t = pen();
        t.press(pt(0.0, 0.0), CANVAS);
        assert!(matches!(
            t.drag(pt(5.0, 5.0), CANVAS).as_slice(),
            [ToolEvent::Preview(op)] if op.points().len() == 2
        ));
        assert!(
            t.drag(pt(5.1, 5.1), CANVAS).is_empty(),
            "sub-pixel jitter is ignored"
        );
        let events = t.release(pt(9.0, 3.0), CANVAS);
        assert_eq!(
            committed(&events)[0].points(),
            [pt(0.0, 0.0), pt(5.0, 5.0), pt(9.0, 3.0)]
        );
    }

    #[test]
    fn shift_drag_previews_straight_line_from_shift_point() {
        let mut t = pen();
        t.press(pt(0.0, 0.0), CANVAS);
        t.drag(pt(10.0, 0.0), CANVAS);
        t.set_shift(true);
        t.drag(pt(30.0, 7.0), CANVAS);
        let events = t.drag(pt(40.0, 20.0), CANVAS);
        assert!(matches!(
            events.as_slice(),
            [ToolEvent::Preview(op)]
                if op.points() == [pt(0.0, 0.0), pt(10.0, 0.0), pt(40.0, 20.0)]
        ));
        let events = t.release(pt(50.0, 30.0), CANVAS);
        assert_eq!(
            committed(&events)[0].points(),
            [pt(0.0, 0.0), pt(10.0, 0.0), pt(50.0, 30.0)],
            "intermediate cursor positions are not recorded while Shift is held"
        );
    }

    #[test]
    fn releasing_shift_fixes_line_and_continues_freehand() {
        let mut t = pen();
        t.press(pt(0.0, 0.0), CANVAS);
        t.set_shift(true);
        t.drag(pt(5.0, 5.0), CANVAS);
        t.drag(pt(20.0, 0.0), CANVAS);
        t.set_shift(false);
        t.drag(pt(25.0, 3.0), CANVAS);
        let events = t.release(pt(30.0, 1.0), CANVAS);
        assert_eq!(
            committed(&events),
            [&DrawOp::Stroke {
                color: Color::rgb(255, 0, 0),
                width: StrokeWidth::Px8,
                points: vec![pt(0.0, 0.0), pt(20.0, 0.0), pt(25.0, 3.0), pt(30.0, 1.0)],
            }],
            "one stroke = one undo step"
        );
    }

    #[test]
    fn shift_line_works_with_eraser() {
        let mut t = pen();
        t.set_tool(ToolKind::Eraser);
        t.set_shift(true);
        t.press(pt(0.0, 0.0), CANVAS);
        t.drag(pt(3.0, 9.0), CANVAS);
        let events = t.release(pt(40.0, 0.0), CANVAS);
        assert_eq!(
            committed(&events),
            [&DrawOp::Erase {
                width: StrokeWidth::Px32,
                points: vec![pt(0.0, 0.0), pt(40.0, 0.0)],
            }]
        );
    }

    #[test]
    fn line_tool_draws_from_press_to_release() {
        let mut t = pen();
        t.set_tool(ToolKind::Line);
        assert!(matches!(
            t.press(pt(1.0, 2.0), CANVAS).as_slice(),
            [ToolEvent::Preview(op)] if op.points() == [pt(1.0, 2.0)]
        ));
        assert!(matches!(
            t.drag(pt(30.0, 5.0), CANVAS).as_slice(),
            [ToolEvent::Preview(op)] if op.points() == [pt(1.0, 2.0), pt(30.0, 5.0)]
        ));
        let events = t.release(pt(60.0, 40.0), CANVAS);
        assert_eq!(
            committed(&events),
            [&DrawOp::Stroke {
                color: Color::rgb(255, 0, 0),
                width: StrokeWidth::Px8,
                points: vec![pt(1.0, 2.0), pt(60.0, 40.0)],
            }]
        );
    }

    #[test]
    fn line_tool_click_draws_a_dot_and_cancel_discards() {
        let mut t = pen();
        t.set_tool(ToolKind::Line);
        t.press(pt(5.0, 5.0), CANVAS);
        assert_eq!(
            committed(&t.release(pt(5.0, 5.0), CANVAS))[0].points(),
            [pt(5.0, 5.0)]
        );
        t.press(pt(5.0, 5.0), CANVAS);
        t.drag(pt(9.0, 9.0), CANVAS);
        assert_eq!(t.cancel(), [ToolEvent::CancelPreview]);
        assert!(!t.is_active());
    }

    #[test]
    fn eraser_uses_eraser_width() {
        let mut t = pen();
        t.set_tool(ToolKind::Eraser);
        t.press(pt(1.0, 1.0), CANVAS);
        t.drag(pt(20.0, 1.0), CANVAS);
        let events = t.release(pt(20.0, 1.0), CANVAS);
        assert_eq!(
            committed(&events),
            [&DrawOp::Erase {
                width: StrokeWidth::Px32,
                points: vec![pt(1.0, 1.0), pt(20.0, 1.0)],
            }]
        );
    }

    #[test]
    fn settings_changes_apply_to_next_stroke() {
        let mut t = pen();
        t.settings_mut().color = Color::rgb(0, 0, 255);
        t.settings_mut().pen_width = StrokeWidth::Px1;
        t.press(pt(1.0, 1.0), CANVAS);
        let events = t.release(pt(1.0, 1.0), CANVAS);
        assert!(matches!(
            committed(&events)[0],
            DrawOp::Stroke { color, width: StrokeWidth::Px1, .. } if *color == Color::rgb(0, 0, 255)
        ));
    }

    #[test]
    fn cancel_and_tool_switch_discard_the_stroke() {
        let mut t = pen();
        t.press(pt(1.0, 1.0), CANVAS);
        assert_eq!(t.set_tool(ToolKind::Eraser), [ToolEvent::CancelPreview]);
        assert!(t.release(pt(2.0, 2.0), CANVAS).is_empty());
        t.press(pt(1.0, 1.0), CANVAS);
        assert_eq!(t.cancel(), [ToolEvent::CancelPreview]);
        assert!(t.cancel().is_empty());
    }

    #[test]
    fn moves_without_press_are_ignored() {
        let mut t = pen();
        assert!(t.drag(pt(3.0, 3.0), CANVAS).is_empty());
        assert!(t.release(pt(3.0, 3.0), CANVAS).is_empty());
    }

    #[test]
    fn non_finite_points_are_ignored() {
        let mut t = pen();
        assert!(t.press(pt(f32::NAN, 0.0), CANVAS).is_empty());
        t.press(pt(1.0, 1.0), CANVAS);
        assert!(t.drag(pt(f32::INFINITY, 0.0), CANVAS).is_empty());
        let events = t.release(pt(1.0, f32::NAN), CANVAS);
        assert_eq!(committed(&events)[0].points(), [pt(1.0, 1.0)]);
    }

    #[test]
    fn selection_drag_then_delete_clears_rect() {
        let mut t = pen();
        t.set_tool(ToolKind::Select);
        assert!(t.press(pt(30.0, 20.0), CANVAS).is_empty());
        let rect = PixelRect::new(10, 5, 20, 15);
        assert_eq!(
            t.drag(pt(10.2, 5.7), CANVAS),
            [ToolEvent::Selection(Some(rect))]
        );
        assert!(t.release(pt(10.2, 5.7), CANVAS).is_empty());
        assert_eq!(t.selection(), Some(rect));
        assert_eq!(
            t.delete_selection(),
            Some(ToolEvent::Commit(DrawOp::ClearRect { rect }))
        );
        assert_eq!(t.selection(), Some(rect), "selection stays after delete");
    }

    #[test]
    fn selection_is_clamped_to_canvas() {
        let mut t = pen();
        t.set_tool(ToolKind::Select);
        t.press(pt(-50.0, -50.0), CANVAS);
        t.release(pt(500.0, 500.0), CANVAS);
        assert_eq!(t.selection(), Some(PixelRect::new(0, 0, 100, 80)));
    }

    #[test]
    fn click_without_drag_clears_selection() {
        let mut t = pen();
        t.set_tool(ToolKind::Select);
        t.press(pt(1.0, 1.0), CANVAS);
        t.release(pt(10.0, 10.0), CANVAS);
        assert!(t.selection().is_some());
        assert_eq!(
            t.press(pt(50.0, 50.0), CANVAS),
            [ToolEvent::Selection(None)]
        );
        t.release(pt(50.0, 50.0), CANVAS);
        assert_eq!(t.selection(), None);
        assert_eq!(t.delete_selection(), None);
    }

    #[test]
    fn esc_clears_selection() {
        let mut t = pen();
        t.set_tool(ToolKind::Select);
        t.press(pt(1.0, 1.0), CANVAS);
        t.release(pt(10.0, 10.0), CANVAS);
        assert!(matches!(
            t.clear_selection(),
            Some(ToolEvent::Selection(None))
        ));
        assert_eq!(t.clear_selection(), None);
    }

    #[test]
    fn selection_survives_tool_switch() {
        let mut t = pen();
        t.set_tool(ToolKind::Select);
        t.press(pt(1.0, 1.0), CANVAS);
        t.release(pt(10.0, 10.0), CANVAS);
        t.set_tool(ToolKind::Pen);
        assert!(t.delete_selection().is_some());
    }

    #[test]
    fn long_stroke_keeps_all_points() {
        let mut t = pen();
        t.press(pt(0.0, 0.0), CANVAS);
        for i in 1..=1000 {
            t.drag(pt(i as f32 * 0.1, (i % 7) as f32), CANVAS);
        }
        let events = t.release(pt(99.0, 0.0), CANVAS);
        assert!(committed(&events)[0].points().len() > 500);
    }

    fn selected(rect: PixelRect) -> ToolController {
        let mut t = pen();
        t.select(Some(rect));
        t
    }

    #[test]
    fn right_drag_inside_selection_moves_content() {
        let rect = PixelRect::new(10, 10, 20, 20);
        let mut t = selected(rect);
        assert!(t.secondary_press(pt(15.0, 15.0), CANVAS).is_empty());
        assert!(t.is_active());
        assert_eq!(
            t.drag(pt(20.4, 12.6), CANVAS),
            [ToolEvent::MovePreview {
                from: rect,
                dx: 5,
                dy: -2
            }]
        );
        assert!(t.drag(pt(20.2, 12.8), CANVAS).is_empty(), "same offset");
        assert_eq!(t.selection(), Some(PixelRect::new(15, 8, 20, 20)));
        let events = t.release(pt(25.0, 12.6), CANVAS);
        let moved = PixelRect::new(20, 8, 20, 20);
        assert_eq!(
            events,
            [
                ToolEvent::MovePreview {
                    from: rect,
                    dx: 10,
                    dy: -2
                },
                ToolEvent::MoveCommit {
                    from: rect,
                    dx: 10,
                    dy: -2
                },
                ToolEvent::Selection(Some(moved)),
            ]
        );
        assert_eq!(t.selection(), Some(moved));
        assert!(!t.is_active());
    }

    #[test]
    fn moved_selection_is_clipped_to_canvas() {
        let mut t = selected(PixelRect::new(80, 60, 20, 20));
        t.secondary_press(pt(85.0, 65.0), CANVAS);
        let events = t.release(pt(95.0, 65.0), CANVAS);
        assert!(events.contains(&ToolEvent::Selection(Some(PixelRect::new(90, 60, 10, 20)))));
        let mut t = selected(PixelRect::new(0, 0, 10, 10));
        t.secondary_press(pt(5.0, 5.0), CANVAS);
        t.release(pt(500.0, 5.0), CANVAS);
        assert_eq!(t.selection(), None, "moved completely off the canvas");
    }

    #[test]
    fn right_drag_outside_selection_or_without_movement_does_nothing() {
        let rect = PixelRect::new(10, 10, 20, 20);
        let mut t = selected(rect);
        assert!(t.secondary_press(pt(40.0, 40.0), CANVAS).is_empty());
        assert!(!t.is_active());
        assert!(t.drag(pt(50.0, 50.0), CANVAS).is_empty());
        assert!(committed(&t.release(pt(50.0, 50.0), CANVAS)).is_empty());

        t.secondary_press(pt(15.0, 15.0), CANVAS);
        assert_eq!(
            t.release(pt(15.2, 15.2), CANVAS),
            [ToolEvent::CancelPreview]
        );
        assert_eq!(t.selection(), Some(rect));

        let mut none = pen();
        assert!(none.secondary_press(pt(15.0, 15.0), CANVAS).is_empty());
        assert!(!none.is_active());
    }

    #[test]
    fn move_can_be_cancelled_and_ignores_busy_gestures() {
        let rect = PixelRect::new(10, 10, 20, 20);
        let mut t = selected(rect);
        t.secondary_press(pt(15.0, 15.0), CANVAS);
        t.drag(pt(30.0, 30.0), CANVAS);
        assert_eq!(t.cancel(), [ToolEvent::CancelPreview]);
        assert_eq!(t.selection(), Some(rect));

        t.press(pt(50.0, 50.0), CANVAS); // pen stroke in progress
        assert!(t.secondary_press(pt(15.0, 15.0), CANVAS).is_empty());
        let events = t.release(pt(50.0, 50.0), CANVAS);
        assert_eq!(committed(&events).len(), 1, "pen stroke unaffected");
    }

    #[test]
    fn cancel_move_only_cancels_moves() {
        let mut t = selected(PixelRect::new(10, 10, 20, 20));
        t.press(pt(50.0, 50.0), CANVAS);
        assert!(t.cancel_move().is_empty(), "pen stroke continues");
        t.cancel();
        t.secondary_press(pt(15.0, 15.0), CANVAS);
        assert_eq!(t.cancel_move(), [ToolEvent::CancelPreview]);
        assert!(!t.is_active());
    }
}
