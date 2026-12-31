// SPDX-License-Identifier: GPL-2.0-or-later

use eframe::egui;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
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

/// Normalizes an existing directory path into a clean absolute `PathBuf` suitable for
/// `rfd::AsyncFileDialog::set_directory` across macOS, Linux, and Windows.
///
/// - On Unix/macOS, `fs::canonicalize` resolves relative paths and `.` / `..` components
///   that `NSOpenPanel::setDirectoryURL:` can otherwise reject or ignore.
/// - On Windows, `std::path::absolute` resolves relative paths and `.` / `..` without
///   introducing the `\\?\` verbatim prefix that `IFileDialog` does not accept.
pub fn normalize_dialog_dir(dir: &Path) -> Option<PathBuf> {
    if dir.as_os_str().is_empty() || !dir.is_dir() {
        return None;
    }
    #[cfg(windows)]
    let normalized = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    #[cfg(not(windows))]
    let normalized = fs::canonicalize(dir)
        .or_else(|_| std::path::absolute(dir))
        .unwrap_or_else(|_| dir.to_path_buf());
    normalized.is_dir().then_some(normalized)
}

/// Returns the normalized parent directory of a file path, or `None` if the parent
/// does not exist as a directory.
pub fn existing_parent_dialog_dir(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).ok()?
    };
    let parent = abs.parent()?;
    normalize_dialog_dir(parent)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use qutebee_core::types::generate_temp_path_in;

    #[test]
    fn normalize_dialog_dir_handles_valid_dot_and_missing_dirs() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "dialog_norm");
        let sub = root.join("disks");
        fs::create_dir_all(&sub).unwrap();

        let with_dot = root.join(".").join("disks");
        let normalized = normalize_dialog_dir(&with_dot).expect("existing dir should normalize");
        assert!(normalized.is_absolute());
        assert_eq!(normalized, normalize_dialog_dir(&sub).unwrap());

        assert_eq!(normalize_dialog_dir(Path::new("")), None);
        assert_eq!(normalize_dialog_dir(&root.join("missing")), None);

        let file_path = sub.join("disk.fdi");
        fs::write(&file_path, b"test").unwrap();
        assert_eq!(normalize_dialog_dir(&file_path), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_parent_dialog_dir_extracts_and_validates_parent() {
        let root = generate_temp_path_in(&std::env::temp_dir(), "dialog_parent");
        let sub = root.join("game");
        fs::create_dir_all(&sub).unwrap();

        let expected = normalize_dialog_dir(&sub).unwrap();
        let file_with_dot = root.join(".").join("game").join("disk1.fdi");
        assert_eq!(
            existing_parent_dialog_dir(&file_with_dot),
            Some(expected.clone())
        );

        let missing_dir_file = root.join("nonexistent").join("disk1.fdi");
        assert_eq!(existing_parent_dialog_dir(&missing_dir_file), None);
        assert_eq!(existing_parent_dialog_dir(Path::new("")), None);

        let _ = fs::remove_dir_all(&root);
    }
}
