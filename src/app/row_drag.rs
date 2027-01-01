//! Drag-and-drop reordering of track rows, with the library sidebar's
//! motion: neighbours slide aside, the row follows the pointer above the
//! list, a blue line marks the drop slot and the list scrolls at its edges.
use super::*;

/// The sidebar's slide time, so both lists move alike.
const REORDER_SECONDS: f32 = 0.16;
use crate::ui::scrolling::{GLIDE_DECAY, GLIDE_REST, GLIDE_START, GLIDE_STOP};
pub(in crate::app) use crate::ui::scrolling::{
    TOUCH_HOLD_SLOP, TOUCH_MENU_HOLD, TOUCH_REORDER_HOLD,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoldPhase {
    /// Touch is down inside the slop, not yet held long enough to move.
    Holding,
    /// Held a second: moving now drags the row.
    Armed,
    /// Moved before it was held: the list scrolls, not a row.
    Scrolled,
    /// Held two seconds without moving: the row's menu takes over.
    Menu,
}

#[derive(Clone)]
struct TouchHold {
    origin: egui::Pos2,
    last_pos: egui::Pos2,
    pressed_at: f64,
    phase: HoldPhase,
    /// Recent finger heights, for the speed at which it lifts.
    samples: Vec<(f64, f32)>,
    /// This touch only stopped a glide: its lift is not a tap.
    stopped_glide: bool,
}

impl TouchHold {
    fn sample(&mut self, time: f64, y: f32) {
        if let Some((last_time, last_y)) = self.samples.last_mut()
            && *last_time == time
        {
            *last_y = y;
            return;
        }
        self.samples.push((time, y));
        let cutoff = time - GLIDE_REST;
        while self.samples.len() > 1 && self.samples[0].0 < cutoff {
            self.samples.remove(0);
        }
    }

    /// The finger's vertical speed when it lifts, over the last moment
    /// before the lift, points per second. A finger that rested first lifts
    /// at rest.
    fn release_speed(&self, now: f64) -> f32 {
        let Some(&(last_time, last_y)) = self.samples.last() else {
            return 0.0;
        };
        if now - last_time > GLIDE_REST {
            return 0.0;
        }
        let Some(&(first_time, first_y)) = self.samples.first() else {
            return 0.0;
        };
        let dt = last_time - first_time;
        if dt < 0.008 {
            return 0.0;
        }
        (last_y - first_y) / dt as f32
    }
}

#[derive(Clone)]
struct Drag {
    key: u64,
    from: usize,
    to: usize,
    /// The rows this drag may reach: its own group.
    slots: std::ops::RangeInclusive<usize>,
    grab_y: f32,
    pointer: egui::Pos2,
}

#[derive(Clone, Default)]
struct Memory {
    active: Option<Drag>,
    /// The press that started a drag must not also click on release.
    suppress_release: bool,
    /// Rows drawn in the frame below; only they keep moving. A row that
    /// was hidden for a while starts in place instead of flying in from
    /// wherever it was last seen.
    drawn: HashSet<u64>,
    frame: u64,
    /// The list those rows belonged to: a track in two playlists does not
    /// fly from one list's place to the other's.
    scope: u64,
    /// The finger resting on a row, if any.
    touch: Option<TouchHold>,
    /// Speed still carrying the list after a finger lifted, points per
    /// second.
    touch_glide: Option<f32>,
    /// A finger lifted on this frame after holding a row: that lift is not a
    /// tap and must not play the row.
    touch_lift: Option<egui::Pos2>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// Let go over the list.
    Dropped,
    /// Let go away from the list, or Escape.
    Canceled,
}

/// A finished drag: the row at `from` goes to `to`, both in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Move {
    pub from: usize,
    pub to: usize,
}

impl Move {
    /// The neighbour VK needs: behind the row now before it, or in front of
    /// the first row when it becomes first.
    pub(super) fn neighbour<K>(self, key_at: impl Fn(usize) -> K) -> Option<Neighbour<K>> {
        if self.to > self.from {
            Some(Neighbour::After(key_at(self.to)))
        } else if self.to < self.from {
            Some(if self.to == 0 {
                Neighbour::Before(key_at(0))
            } else {
                Neighbour::After(key_at(self.to - 1))
            })
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Neighbour<K> {
    After(K),
    Before(K),
}

/// Moves the item `key` next to its neighbour; rows that are hidden from
/// the view keep their places.
pub(super) fn apply<T, K: PartialEq + Copy>(
    items: &mut Vec<T>,
    key: impl Fn(&T) -> K,
    moved: K,
    neighbour: Neighbour<K>,
) -> bool {
    let Some(from) = items.iter().position(|item| key(item) == moved) else {
        return false;
    };
    let other = match neighbour {
        Neighbour::After(other) | Neighbour::Before(other) => other,
    };
    if other == moved || !items.iter().any(|item| key(item) == other) {
        return false;
    }
    let item = items.remove(from);
    let at = items.iter().position(|item| key(item) == other).unwrap();
    items.insert(
        match neighbour {
            Neighbour::After(_) => at + 1,
            Neighbour::Before(_) => at,
        },
        item,
    );
    true
}

/// Where an item sits now, for undoing a move later.
pub(super) fn current_neighbour<T, K: Copy>(
    items: &[T],
    key: impl Fn(&T) -> K,
    index: usize,
) -> Option<Neighbour<K>> {
    if index > 0 {
        Some(Neighbour::After(key(&items[index - 1])))
    } else {
        items.get(1).map(|item| Neighbour::Before(key(item)))
    }
}

/// One frame of a reorderable list of equally tall rows.
pub(super) struct Lane {
    id: egui::Id,
    origin_y: f32,
    stride: f32,
    height: f32,
    left: f32,
    width: f32,
    clip: egui::Rect,
    memory: Memory,
    pointer: Option<egui::Pos2>,
    held: bool,
    escape: bool,
    /// The dragged row is carried away from the list, to a playlist or the
    /// queue: it waits in its own place meanwhile.
    away: bool,
    /// How a drag ended this frame.
    ended: Option<Ended>,
    settled: Option<Drag>,
    pub(super) moved: Option<Move>,
    previous: HashSet<u64>,
    drawn: HashSet<u64>,
    /// A held finger has moved far enough to lift its armed row.
    touch_drag: bool,
    /// How far the list under a moving finger scrolls this frame.
    touch_scroll: f32,
    /// Where a finger just lifted after holding a row, for one frame.
    touch_lift: Option<egui::Pos2>,
    /// How far the row above still is from its place, so a row entering
    /// below it moves along instead of waiting in its final place.
    carry: f32,
}

impl Lane {
    /// `origin_y` is the top of row 0, `scope` names the list shown (rows of
    /// another list start in place) and `place` finds a dragged row again
    /// after the list changed, with the rows it may reach now.
    pub(super) fn begin(
        ui: &mut egui::Ui,
        id: egui::Id,
        origin_y: f32,
        stride: f32,
        height: f32,
        scope: u64,
        place: impl Fn(u64) -> Option<(usize, std::ops::RangeInclusive<usize>)>,
    ) -> Self {
        let ctx = ui.ctx().clone();
        let mut memory = ctx
            .data_mut(|data| data.get_temp::<Memory>(id))
            .unwrap_or_default();
        let left = ui.max_rect().left();
        let width = ui.available_width();
        let clip = ui.clip_rect().intersect(egui::Rect::from_min_max(
            egui::pos2(left, ui.clip_rect().top()),
            egui::pos2(left + width, ui.clip_rect().bottom()),
        ));
        let pointer = ui
            .input(|input| input.pointer.interact_pos())
            .or_else(|| memory.active.as_ref().map(|drag| drag.pointer));
        let (released, held) = ui.input(|input| {
            (
                input.pointer.button_released(egui::PointerButton::Primary),
                input.pointer.primary_down(),
            )
        });
        let escape = memory.active.is_some()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut lane = Self {
            id,
            origin_y,
            stride,
            height,
            left,
            width,
            clip,
            memory: Memory::default(),
            pointer,
            held,
            escape,
            away: false,
            ended: None,
            settled: None,
            moved: None,
            previous: HashSet::new(),
            drawn: HashSet::new(),
            touch_drag: false,
            touch_scroll: 0.0,
            touch_lift: None,
            carry: 0.0,
        };
        let frame = ctx.cumulative_frame_nr();
        if frame.saturating_sub(memory.frame) <= 1 && memory.scope == scope {
            lane.previous = std::mem::take(&mut memory.drawn);
        } else {
            // Another list: no row carries its old place, and no drag
            // started in the old list goes on.
            memory.active = None;
            memory.touch = None;
            memory.touch_glide = None;
            memory.touch_lift = None;
        }
        memory.scope = scope;
        memory.touch_lift = None;
        lane.update_touch(&mut memory, ui);
        lane.touch_lift = memory.touch_lift;
        let inside = pointer
            .is_some_and(|point| point.x >= clip.left() - 8.0 && point.x <= clip.right() + 8.0);
        if let Some(drag) = &mut memory.active {
            match place(drag.key) {
                Some((from, slots)) => {
                    drag.from = from;
                    drag.slots = slots;
                    if !inside {
                        drag.to = from;
                        lane.away = true;
                    } else if let Some(pointer) = pointer {
                        drag.pointer = pointer;
                        lane.target(drag);
                        // The source follows the pointer, so release
                        // settles it smoothly into its slot.
                        ctx.animate_value_with_time(
                            id.with(("row-y", drag.key)),
                            lane.ghost_top(drag) - origin_y,
                            0.0,
                        );
                    }
                }
                None => memory.active = None,
            }
        }
        if (escape || !held)
            && let Some(drag) = memory.active.take()
        {
            let dropped = released && !escape && inside;
            lane.ended = Some(if dropped {
                Ended::Dropped
            } else {
                Ended::Canceled
            });
            if dropped && drag.from != drag.to {
                lane.moved = Some(Move {
                    from: drag.from,
                    to: drag.to,
                });
                lane.settled = Some(drag);
            }
        }
        lane.memory = memory;
        lane
    }

    /// Follows a finger resting on the list: one second arms its row for
    /// moving, a second more without moving leaves the row to its menu.
    fn update_touch(&mut self, memory: &mut Memory, ui: &egui::Ui) {
        let (pressed, down, released, touches, origin, start, pos, now) = ui.input(|input| {
            (
                input.pointer.primary_pressed(),
                input.pointer.primary_down(),
                input.pointer.primary_released(),
                input.any_touches(),
                input.pointer.press_origin(),
                input.pointer.press_start_time(),
                input.pointer.interact_pos(),
                input.time,
            )
        });
        let mut lifted_speed = None;
        if pressed && touches {
            if let Some(origin) = origin.or(pos) {
                // A finger put down anywhere while the list glides stops it.
                let stopped_glide = memory.touch_glide.take().is_some();
                let mut touch = TouchHold {
                    origin,
                    last_pos: origin,
                    pressed_at: start.unwrap_or(now),
                    phase: HoldPhase::Holding,
                    samples: vec![(start.unwrap_or(now), origin.y)],
                    stopped_glide,
                };
                if let Some(pos) = pos {
                    touch.sample(now, pos.y);
                }
                memory.touch = Some(touch);
            }
        } else if !down || (pos.is_none() && !released) {
            if released && let Some(mut touch) = memory.touch.take() {
                if let Some(pos) = pos {
                    touch.sample(now, pos.y);
                }
                match touch.phase {
                    HoldPhase::Armed | HoldPhase::Menu => {
                        // The finger lifted after holding the row: let it go
                        // without also taking the lift for a tap.
                        memory.touch_lift = Some(touch.origin);
                    }
                    HoldPhase::Scrolled if self.clip.contains(touch.origin) => {
                        let speed = touch.release_speed(now);
                        if speed.abs() >= GLIDE_START {
                            lifted_speed = Some(speed);
                        }
                    }
                    HoldPhase::Holding if touch.stopped_glide => {
                        // A tap that stopped the glide is not a tap on a row.
                        memory.touch_lift = Some(touch.origin);
                    }
                    HoldPhase::Scrolled | HoldPhase::Holding => {}
                }
            }
            memory.touch = None;
        }
        if memory.active.is_some() {
            memory.touch = None;
            memory.touch_glide = None;
            return;
        }
        if let Some(speed) = lifted_speed {
            memory.touch_glide = Some(speed);
        }
        if let Some(touch) = &mut memory.touch {
            let moved = pos.is_some_and(|pos| pos.distance(touch.origin) > TOUCH_HOLD_SLOP);
            let age = (now - touch.pressed_at).max(0.0);
            let mut scroll = 0.0_f32;
            match touch.phase {
                HoldPhase::Holding => {
                    if age >= TOUCH_REORDER_HOLD {
                        touch.phase = if age >= TOUCH_MENU_HOLD && !moved {
                            HoldPhase::Menu
                        } else {
                            HoldPhase::Armed
                        };
                    } else if moved {
                        touch.phase = HoldPhase::Scrolled;
                        if let Some(pos) = pos {
                            scroll = pos.y - touch.origin.y;
                        }
                    }
                }
                HoldPhase::Armed => {
                    if moved {
                        self.touch_drag = true;
                    } else if age >= TOUCH_MENU_HOLD {
                        touch.phase = HoldPhase::Menu;
                    }
                }
                HoldPhase::Scrolled => {
                    if let Some(pos) = pos {
                        scroll = pos.y - touch.last_pos.y;
                    }
                }
                HoldPhase::Menu => {}
            }
            if let Some(pos) = pos {
                touch.sample(now, pos.y);
                touch.last_pos = pos;
            }
            if touch.phase == HoldPhase::Scrolled
                && self.clip.contains(touch.origin)
                && scroll != 0.0
            {
                self.touch_scroll = scroll;
            }
            match touch.phase {
                HoldPhase::Holding if !moved => {
                    ui.ctx().request_repaint_after(Duration::from_secs_f64(
                        (TOUCH_REORDER_HOLD - age).max(0.0),
                    ));
                }
                HoldPhase::Armed if !moved => {
                    ui.ctx().request_repaint_after(Duration::from_secs_f64(
                        (TOUCH_MENU_HOLD - age).max(0.0),
                    ));
                }
                _ => {}
            }
            return;
        }
        let Some(speed) = memory.touch_glide else {
            return;
        };
        let dt = ui.input(|input| input.stable_dt).clamp(0.001, 0.05);
        self.touch_scroll = speed * dt;
        let slower = speed * (-dt / GLIDE_DECAY).exp();
        memory.touch_glide = (slower.abs() > GLIDE_STOP).then_some(slower);
        ui.ctx().request_repaint();
    }

    /// Scrolls a list that leaves its touch scrolling to `update_touch`.
    pub(super) fn apply_touch_scroll(&self, ui: &egui::Ui) {
        if self.touch_scroll == 0.0 {
            return;
        }
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, self.touch_scroll),
            egui::style::ScrollAnimation::none(),
        );
    }

    fn ghost_top(&self, drag: &Drag) -> f32 {
        (drag.pointer.y - drag.grab_y).clamp(
            self.clip.top(),
            (self.clip.bottom() - self.height).max(self.clip.top()),
        )
    }

    fn target(&self, drag: &mut Drag) {
        let top = self.ghost_top(drag);
        let slot = ((top - self.origin_y) / self.stride).round().max(0.0) as usize;
        drag.to = slot.clamp(*drag.slots.start(), *drag.slots.end());
    }

    pub(super) fn dragging(&self) -> bool {
        self.memory.active.is_some()
    }

    /// The dragged row is carried away from the list.
    pub(super) fn away(&self) -> bool {
        self.away
    }

    /// The finger is still on the row at `rect` and has held it long enough
    /// to move it.
    pub(super) fn touch_armed_at(&self, rect: egui::Rect) -> bool {
        self.memory
            .touch
            .as_ref()
            .is_some_and(|touch| touch.phase == HoldPhase::Armed && rect.contains(touch.origin))
    }

    /// Where the finger went down when moving should now lift its row.
    pub(super) fn touch_drag_origin(&self) -> Option<egui::Pos2> {
        self.touch_drag
            .then(|| self.memory.touch.as_ref().map(|touch| touch.origin))
            .flatten()
    }

    /// A finger lifted from this row after holding it long enough to move:
    /// that lift must not play the row like a tap.
    pub(super) fn touch_lift_at(&self, rect: egui::Rect) -> bool {
        self.touch_lift.is_some_and(|origin| rect.contains(origin))
    }

    /// How a drag ended this frame: let go over the list, or not.
    pub(super) fn ended(&self) -> Option<Ended> {
        self.ended
    }

    /// Ends the drag without a move, as when another list takes the row
    /// over; the press still held starts nothing new.
    pub(super) fn cancel(&mut self) {
        self.memory.active = None;
        self.memory.touch = None;
        self.away = false;
    }

    /// Takes over a row that just joined the list under a press begun
    /// elsewhere: it is dragged from here on, among `slots`.
    pub(super) fn adopt(&mut self, index: usize, key: u64, slots: std::ops::RangeInclusive<usize>) {
        if self.memory.active.is_some() || !slots.contains(&index) {
            return;
        }
        let mut drag = Drag {
            key,
            from: index,
            to: index,
            slots,
            grab_y: self.height * 0.5,
            pointer: self.pointer.unwrap_or_default(),
        };
        self.target(&mut drag);
        self.memory.active = Some(drag);
        self.memory.suppress_release = true;
    }

    /// The display row being dragged, if any.
    pub(super) fn dragged(&self) -> Option<usize> {
        self.memory.active.as_ref().map(|drag| drag.from)
    }

    /// The list's visible area.
    pub(super) fn clip(&self) -> egui::Rect {
        self.clip
    }

    /// The press of a finished drag is still held or just released.
    pub(super) fn suppressing(&self) -> bool {
        self.memory.suppress_release
    }

    /// The dragged row is painted by `finish`, not in the list.
    pub(super) fn hides(&self, key: u64) -> bool {
        !self.away
            && self
                .memory
                .active
                .as_ref()
                .is_some_and(|drag| drag.key == key)
    }

    /// Where row `index` is drawn now, sliding to its slot. Call it for the
    /// drawn rows from top to bottom.
    pub(super) fn rect(&mut self, ctx: &egui::Context, index: usize, key: u64) -> egui::Rect {
        let slot = match self.memory.active.as_ref().or(self.settled.as_ref()) {
            Some(drag) if index == drag.from => drag.to,
            Some(drag) if drag.from < drag.to && index > drag.from && index <= drag.to => index - 1,
            Some(drag) if drag.to < drag.from && index >= drag.to && index < drag.from => index + 1,
            _ => index,
        };
        let id = self.id.with(("row-y", key));
        let target = slot as f32 * self.stride;
        if !self.previous.contains(&key) {
            ctx.animate_value_with_time(id, target + self.carry, 0.0);
        }
        let y = ctx.animate_value_with_time(id, target, REORDER_SECONDS);
        self.carry = y - target;
        self.drawn.insert(key);
        egui::Rect::from_min_size(
            egui::pos2(self.left, self.origin_y + y),
            egui::vec2(self.width, self.height),
        )
    }

    /// A row's own response reports that a drag began on it; `slots` are
    /// the rows of its group.
    pub(super) fn start(
        &mut self,
        ui: &egui::Ui,
        index: usize,
        key: u64,
        rect: egui::Rect,
        slots: std::ops::RangeInclusive<usize>,
    ) {
        if self.memory.active.is_some()
            || self.memory.suppress_release
            || self.escape
            || !slots.contains(&index)
        {
            return;
        }
        let grab_y = ui
            .input(|input| input.pointer.press_origin())
            .map_or(self.height * 0.5, |point| {
                (point.y - rect.top()).clamp(0.0, self.height)
            });
        let mut drag = Drag {
            key,
            from: index,
            to: index,
            slots,
            grab_y,
            pointer: self.pointer.unwrap_or(rect.center()),
        };
        self.target(&mut drag);
        self.memory.active = Some(drag);
        self.memory.touch = None;
        self.memory.touch_glide = None;
        self.memory.suppress_release = true;
    }

    /// Paints the drop line and the lifted row's shadow, scrolls at the
    /// edges and returns the dragged row's index and rect for its content.
    pub(super) fn finish(mut self, ui: &mut egui::Ui) -> Option<(usize, egui::Rect)> {
        let ctx = ui.ctx().clone();
        let mut ghost = None;
        if let Some(drag) = &self.memory.active
            && let Some(pointer) = self.pointer
            && !self.away
        {
            let target = self.origin_y + drag.to as f32 * self.stride;
            let gap = (self.stride - self.height) * 0.5;
            let marker = egui::Rect::from_min_size(
                egui::pos2(self.left + 6.0, target - gap - 1.0),
                egui::vec2((self.width - 12.0).max(0.0), 2.0),
            );
            ui.painter().rect_filled(marker, 1.0, theme::accent());
            let rect = egui::Rect::from_min_size(
                egui::pos2(self.left, self.ghost_top(drag)),
                egui::vec2(self.width, self.height),
            );
            ctx.animate_value_with_time(
                self.id.with(("row-y", drag.key)),
                rect.top() - self.origin_y,
                0.0,
            );
            ui.painter().rect_filled(
                rect.translate(egui::vec2(0.0, 2.0)).expand(1.0),
                9.0,
                Color32::from_black_alpha(90),
            );
            ui.painter()
                .rect_filled(rect, 8.0, theme::tone(Color32::from_rgb(31, 38, 49)));
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            let clip = self.clip;
            let edge = 32.0_f32.min(clip.height() * 0.25);
            let inside = pointer.x >= clip.left() - 8.0 && pointer.x <= clip.right() + 8.0;
            if edge > 0.0 && inside {
                let speed = if pointer.y < clip.top() + edge {
                    ((clip.top() + edge - pointer.y) / edge).clamp(0.0, 1.0) * 360.0
                } else if pointer.y > clip.bottom() - edge {
                    -((pointer.y - clip.bottom() + edge) / edge).clamp(0.0, 1.0) * 360.0
                } else {
                    0.0
                };
                if speed != 0.0 {
                    let dt = ui.input(|input| input.stable_dt).min(0.05);
                    ui.scroll_with_delta_animation(
                        egui::vec2(0.0, speed * dt),
                        egui::style::ScrollAnimation::none(),
                    );
                }
            }
            ctx.request_repaint();
            ghost = Some((drag.from, rect));
        }
        if !self.held {
            self.memory.suppress_release = false;
        }
        if let Some(drag) = &self.memory.active {
            self.drawn.insert(drag.key);
        }
        self.memory.drawn = std::mem::take(&mut self.drawn);
        self.memory.frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|data| data.insert_temp(self.id, self.memory));
        ghost
    }
}

/// A list's identity for `Lane::begin`.
pub(super) fn scope_key(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

/// A stable row identity for animation, from a track key.
pub(super) fn track_key(key: (i64, i64)) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_name_the_neighbour_and_apply_keeps_hidden_rows_in_place() {
        let keys = [1, 2, 3, 4];
        let at = |index: usize| keys[index];
        assert_eq!(
            Move { from: 0, to: 2 }.neighbour(at),
            Some(Neighbour::After(3))
        );
        assert_eq!(
            Move { from: 3, to: 1 }.neighbour(at),
            Some(Neighbour::After(1))
        );
        assert_eq!(
            Move { from: 2, to: 0 }.neighbour(at),
            Some(Neighbour::Before(1))
        );
        assert_eq!(Move { from: 1, to: 1 }.neighbour(at), None);
        // 9 is hidden from the view between 2 and 3.
        let mut items = vec![1, 2, 9, 3, 4];
        assert!(apply(&mut items, |item| *item, 1, Neighbour::After(3)));
        assert_eq!(items, [2, 9, 3, 1, 4]);
        let back = current_neighbour(&[1, 2, 9, 3, 4], |item| *item, 0).unwrap();
        assert_eq!(back, Neighbour::Before(2));
        assert!(apply(&mut items, |item| *item, 1, back));
        assert_eq!(items, [1, 2, 9, 3, 4]);
        assert!(!apply(&mut items, |item| *item, 7, Neighbour::After(3)));
        assert!(!apply(&mut items, |item| *item, 1, Neighbour::After(1)));
    }
}
