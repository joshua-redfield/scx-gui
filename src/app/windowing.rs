//! Window sizing, opening, and page changes.

use super::{Message, Page, ScxApp};
use crate::kernel::read_kernel_status;
use crate::state::UiMode;
use iced::{Task, window};

/// Window size and minimum size that fit a page in the given interface mode.
fn window_limits(page: Page, ui_mode: UiMode) -> (iced::Size, iced::Size) {
    let ((w, h), (min_w, min_h)) = match (page, ui_mode) {
        (Page::Main, UiMode::Advanced) => ((620.0, 600.0), (620.0, 600.0)),
        (Page::Main, UiMode::Minimal) => ((620.0, 250.0), (620.0, 250.0)),
        (Page::Settings, _) => ((560.0, 350.0), (560.0, 350.0)),
        (Page::Error, _) => ((560.0, 300.0), (560.0, 300.0)),
        (Page::Journal, _) => ((620.0, 600.0), (620.0, 600.0)),
    };
    (iced::Size::new(w, h), iced::Size::new(min_w, min_h))
}

/// Opens the main window, sized for the page and mode, and returns its id and open task.
pub(super) fn open_main_window(page: Page, ui_mode: UiMode) -> (window::Id, Task<Message>) {
    let (size, min_size) = window_limits(page, ui_mode);
    let (id, task) = window::open(window::Settings {
        size,
        min_size: Some(min_size),
        max_size: Some(size),
        ..Default::default()
    });
    (id, task.discard())
}

impl ScxApp {
    /// Opens the main window and records its id straight away.
    pub(super) fn show_window(&mut self) -> Task<Message> {
        let (id, open_task) = open_main_window(Page::Main, self.ui_mode);
        // Record the id right away so a rapid second request sees the
        // window as open instead of opening another one.
        self.main_window = Some(id);
        self.page = Page::Main;
        // The poll was paused while hidden; show current values at once.
        self.snapshot.kernel_status = read_kernel_status();
        open_task
    }

    /// Resizes the open window to fit the current page and interface mode.
    fn fit_window(&self) -> Task<Message> {
        let Some(id) = self.main_window else {
            return Task::none();
        };
        let (size, min_size) = window_limits(self.page, self.ui_mode);
        // On Wayland a plain resize request is invisible to iced, but a window that is
        // outside its size limits is resized by the compositor, which iced does see.
        // So cap the window at the new size. The cap is lifted first so the minimum
        // never exceeds the maximum while the limits are being changed.
        window::set_max_size(id, None)
            .chain(window::set_min_size(id, Some(min_size)))
            .chain(window::set_max_size(id, Some(size)))
            .chain(window::resize(id, size))
    }

    /// Applies a page or mode change, resizing the window only if its size changes.
    pub(super) fn change_view(&mut self, change: impl FnOnce(&mut Self)) -> Task<Message> {
        let before = window_limits(self.page, self.ui_mode);
        change(self);
        if window_limits(self.page, self.ui_mode) == before {
            Task::none()
        } else {
            self.fit_window()
        }
    }
}