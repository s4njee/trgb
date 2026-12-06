//! The working copy and the last confirmed daemon configuration.

use std::collections::VecDeque;

use trgb_core::config::{Config, Curve};

#[derive(Debug)]
pub struct Document {
    pub edited: Config,
    pub baseline: Config,
    pub daemon_confirmed: bool,
    undo: VecDeque<Curve>,
    redo: Vec<Curve>,
    gesture_start: Option<Curve>,
}

impl Document {
    pub fn new(config: Config) -> Self {
        Self {
            baseline: config.clone(),
            edited: config,
            daemon_confirmed: false,
            undo: VecDeque::new(),
            redo: Vec::new(),
            gesture_start: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.edited != self.baseline
    }

    pub fn receive_active(&mut self, config: Config) {
        if !self.dirty() {
            if self.edited.curve != config.curve {
                self.undo.clear();
                self.redo.clear();
            }
            self.edited = config.clone();
        }
        self.baseline = config;
        self.daemon_confirmed = true;
    }

    pub fn begin_curve_gesture(&mut self) {
        self.gesture_start
            .get_or_insert_with(|| self.edited.curve.clone());
    }

    pub fn end_curve_gesture(&mut self) {
        if let Some(before) = self.gesture_start.take()
            && before != self.edited.curve
        {
            self.record(before);
        }
    }

    pub fn edit_curve(&mut self, edit: impl FnOnce(&mut Curve)) -> bool {
        let before = self.edited.curve.clone();
        edit(&mut self.edited.curve);
        if before == self.edited.curve {
            return false;
        }
        if self.gesture_start.is_none() {
            self.record(before);
        }
        true
    }

    fn record(&mut self, before: Curve) {
        if self.undo.len() == 50 {
            self.undo.pop_front();
        }
        self.undo.push_back(before);
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        self.end_curve_gesture();
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.edited.curve, previous));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back(std::mem::replace(&mut self.edited.curve, next));
        true
    }

    pub fn revert(&mut self, config: Config) {
        self.edited = config;
        self.undo.clear();
        self.redo.clear();
        self.gesture_start = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trgb_core::config::Preset;

    #[test]
    fn drag_marks_custom_and_is_a_single_undo_step() {
        let mut doc = Document::new(Config::default());
        doc.begin_curve_gesture();
        for t in [77.0, 76.0, 75.5] {
            doc.edit_curve(|curve| {
                curve.move_point(1, t, 0.5);
            });
        }
        doc.end_curve_gesture();
        assert!(doc.dirty());
        assert_eq!(doc.edited.curve.preset, Preset::Custom);
        assert!(doc.undo());
        assert!(!doc.dirty());
        assert!(!doc.undo());
        assert!(doc.redo());
        assert_eq!(doc.edited.curve.points[1].tctl_c, 75.5);
    }

    #[test]
    fn daemon_refresh_never_overwrites_unapplied_edits() {
        let mut doc = Document::new(Config::default());
        doc.edit_curve(|c| {
            c.move_point(1, 76.0, 0.5);
        });
        let mut config = Config::default();
        config.headers.jrgb1 = false;
        doc.receive_active(config);
        assert!(doc.dirty());
        assert!(doc.edited.headers.jrgb1);
        assert!(!doc.baseline.headers.jrgb1);
    }
}
