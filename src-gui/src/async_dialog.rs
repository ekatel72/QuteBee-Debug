// SPDX-License-Identifier: GPL-2.0-or-later

use eframe::egui;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

struct RepaintWaker(egui::Context);

impl Wake for RepaintWaker {
    fn wake(self: Arc<Self>) {
        self.0.request_repaint();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.request_repaint();
    }
}

type DialogFuture = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>>>>;

/// Applies file-type filters to an open dialog.
///
/// On macOS, `rfd` 0.17 flattens all filters into deprecated `NSOpenPanel::setAllowedFileTypes`
/// without a format switcher dropdown, turns `"*"` into a literal dynamic UTI (`prefExt=*`)
/// instead of a wildcard, and `openAndSavePanelService` can spuriously gray out `.img` files
/// due to UTI/cache mismatches after atomic writes. Omitting filters on macOS lets the user
/// pick any file while QuteBee validates the image format on load.
pub fn apply_open_dialog_filters(
    dialog: rfd::AsyncFileDialog,
    filter_name: &str,
    extensions: &[&str],
    all_files_label: &str,
) -> rfd::AsyncFileDialog {
    #[cfg(target_os = "macos")]
    {
        let _ = (filter_name, extensions, all_files_label);
        dialog
    }
    #[cfg(not(target_os = "macos"))]
    {
        dialog
            .add_filter(filter_name, extensions)
            .add_filter(all_files_label, &["*"])
    }
}

/// Applies file-type filters to a save dialog.
///
/// On macOS, omits the `"*"` fallback filter because `rfd` 0.17 passes it verbatim to
/// `NSSavePanel::setAllowedFileTypes`, which treats `"*"` as a literal `.*` extension
/// rather than a wildcard.
pub fn apply_save_dialog_filters(
    dialog: rfd::AsyncFileDialog,
    filter_name: &str,
    extensions: &[&str],
    all_files_label: Option<&str>,
) -> rfd::AsyncFileDialog {
    let dialog = dialog.add_filter(filter_name, extensions);
    #[cfg(target_os = "macos")]
    {
        let _ = all_files_label;
        dialog
    }
    #[cfg(not(target_os = "macos"))]
    {
        match all_files_label {
            Some(label) => dialog.add_filter(label, &["*"]),
            None => dialog,
        }
    }
}

/// Non-blocking wrapper around `rfd::AsyncFileDialog` polled from `eframe::App::ui()`.
///
/// Using `rfd::AsyncFileDialog` avoids synchronous `NSOpenPanel::runModal()` on macOS,
/// which otherwise spins a nested Cocoa event loop inside `winit::EventHandler::handle_event`
/// and triggers a re-entrancy panic when repaint or window events arrive.
pub struct PendingFileDialog<T> {
    active: Option<(T, DialogFuture)>,
    ready: Option<(T, Option<PathBuf>)>,
}

impl<T> Default for PendingFileDialog<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> PendingFileDialog<T> {
    pub fn new() -> Self {
        Self {
            active: None,
            ready: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn clear(&mut self) {
        self.active = None;
        self.ready = None;
    }

    /// Starts an async file-open dialog if none is currently open, polling once immediately
    /// so macOS presents the non-modal panel without blocking `winit`.
    pub fn start_pick(&mut self, ctx: &egui::Context, tag: T, dialog: rfd::AsyncFileDialog) {
        if self.active.is_some() || self.ready.is_some() {
            return;
        }
        self.start_future(ctx, tag, Box::pin(dialog.pick_file()));
    }

    /// Starts an async file-save dialog if none is currently open.
    pub fn start_save(&mut self, ctx: &egui::Context, tag: T, dialog: rfd::AsyncFileDialog) {
        if self.active.is_some() || self.ready.is_some() {
            return;
        }
        self.start_future(ctx, tag, Box::pin(dialog.save_file()));
    }

    /// Polls the active dialog; returns `Some((tag, picked_path))` when the dialog completes
    /// (with `None` path if the user cancelled).
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<(T, Option<PathBuf>)> {
        if let Some(res) = self.ready.take() {
            return Some(res);
        }
        let (tag, mut fut) = self.active.take()?;
        let waker = Waker::from(Arc::new(RepaintWaker(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(handle) => Some((tag, handle.map(|h| h.path().to_path_buf()))),
            Poll::Pending => {
                self.active = Some((tag, fut));
                None
            }
        }
    }

    fn start_future(&mut self, ctx: &egui::Context, tag: T, mut fut: DialogFuture) {
        let waker = Waker::from(Arc::new(RepaintWaker(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(handle) => {
                self.ready = Some((tag, handle.map(|h| h.path().to_path_buf())));
                ctx.request_repaint();
            }
            Poll::Pending => {
                self.active = Some((tag, fut));
            }
        }
    }
}
