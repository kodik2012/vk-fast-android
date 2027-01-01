//! Phone layout: the navigation/settings drawer and the queue/lyrics page
//! shown over the content when the window is narrow or short (see
//! `phone_layout`).
use super::*;

impl MusicApp {
    /// Slides the left sidebar (or the settings sections) over the page from
    /// the left. Tapping the dimmed page or choosing an item closes it.
    pub(super) fn phone_drawer(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        if !self.phone_drawer_open || !bounds.is_positive() {
            return;
        }
        let mut close = false;
        egui::Area::new(egui::Id::new("phone-drawer-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(bounds.min)
            .constrain(false)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(bounds.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_black_alpha(140));
                if response.clicked() {
                    close = true;
                }
            });
        let width = (bounds.width() * 0.84)
            .clamp(240.0, 320.0)
            .min(bounds.width());
        let height = bounds.height();
        let margin = egui::Margin {
            left: 16,
            right: 12,
            top: 14,
            bottom: 14,
        };
        let inner = egui::vec2(
            (width - f32::from(margin.left) - f32::from(margin.right)).max(0.0),
            (height - f32::from(margin.top) - f32::from(margin.bottom)).max(0.0),
        );
        egui::Area::new(egui::Id::new("phone-drawer"))
            .order(egui::Order::Middle)
            .fixed_pos(bounds.min)
            .constrain(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::panel())
                    .stroke(theme::panel_line().unwrap_or(egui::Stroke::NONE))
                    .inner_margin(margin)
                    .corner_radius(egui::CornerRadius {
                        nw: 0,
                        ne: 16,
                        sw: 0,
                        se: 16,
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        ui.set_clip_rect(ui.clip_rect().intersect(bounds));
                        // The drawer always shows full labels, even if the
                        // desktop sidebar was left collapsed to icons.
                        let collapsed = self.left_sidebar_collapsed;
                        self.left_sidebar_collapsed = false;
                        let page = self.page.clone();
                        let settings_open = self.settings_open;
                        let section = self.settings_section;
                        let chosen = egui::ScrollArea::vertical()
                            .id_salt("phone-drawer-scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.settings_open {
                                    self.settings_sidebar(ui)
                                } else {
                                    self.sidebar(ui)
                                }
                            })
                            .inner;
                        self.left_sidebar_collapsed = collapsed;
                        close |= chosen
                            || self.page != page
                            || self.settings_open != settings_open
                            || (self.settings_open && self.settings_section != section);
                    });
            });
        if close {
            self.phone_drawer_open = false;
            ctx.request_repaint();
        }
    }

    /// Phone layout: the queue and/or lyrics fill the area given (`bounds`):
    /// the page above the player, or everything under the header in a short
    /// window. Their own close buttons (and the player's toggles) close them.
    pub(super) fn phone_right_panel(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        let lyrics = self.lyrics.active && self.lyrics.open;
        if (!lyrics && !self.queue_ui.open) || !bounds.is_positive() {
            return;
        }
        let margin = 12;
        let inset = 2.0 * f32::from(margin);
        let inner = egui::vec2(
            (bounds.width() - inset).max(0.0),
            (bounds.height() - inset).max(0.0),
        );
        egui::Area::new(egui::Id::new("phone-right-panel"))
            .order(egui::Order::Middle)
            .fixed_pos(bounds.min)
            .constrain(false)
            .show(ctx, |ui| {
                // Clicks on the panel's empty space must not reach the page
                // (or the player bar) underneath.
                let panel = egui::Rect::from_min_size(bounds.min, bounds.size());
                let _ = ui.interact(panel, ui.id().with("backdrop"), Sense::click());
                Frame::new()
                    .fill(theme::panel())
                    .inner_margin(egui::Margin::same(margin))
                    .show(ui, |ui| {
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        ui.set_clip_rect(ui.clip_rect().intersect(bounds));
                        let lyrics = self.lyrics.active && self.lyrics.open;
                        if lyrics && self.queue_ui.open {
                            let (close_queue, action) = self.queue_and_lyrics_contents(ui);
                            self.queue_ui.open &= !close_queue;
                            if let Some(action) = action {
                                self.handle_lyrics_action(ui.ctx(), action);
                            }
                        } else if self.queue_ui.open || !self.lyrics.active {
                            if self.queue_contents(ui) {
                                self.queue_ui.open = false;
                            }
                        } else if let Some(action) = self.lyrics_contents(ui, false, true, None) {
                            self.handle_lyrics_action(ui.ctx(), action);
                        }
                    });
            });
    }
}
