// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::emu_api::FrameOutput;
use std::collections::VecDeque;

/// Fixed-capacity in-memory ring buffer storing recent `FrameOutput` records.
#[derive(Debug, Clone)]
pub struct FrameArchive {
    capacity: usize,
    frames: VecDeque<FrameOutput>,
}

impl FrameArchive {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            frames: VecDeque::with_capacity(capacity.min(256)),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }

    pub fn push(&mut self, frame: FrameOutput) {
        if self.capacity == 0 {
            return;
        }
        if self.frames.len() >= self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    pub fn latest(&self) -> Option<&FrameOutput> {
        self.frames.back()
    }

    pub fn iter(&self) -> impl Iterator<Item = &FrameOutput> {
        self.frames.iter()
    }

    /// Returns the `n`-th oldest archived frame (`0` = oldest, `len() - 1` = latest).
    pub fn get(&self, index: usize) -> Option<&FrameOutput> {
        self.frames.get(index)
    }
}
