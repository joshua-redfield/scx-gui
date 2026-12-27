//! Window sizing, opening, and page changes.

use super::{Message, Page, ScxApp};
use crate::kernel::read_kernel_status;
use crate::state::UiMode;
use iced::{Task, window};

/// Width of every page.
const WINDOW_WIDTH: f32 = 620.0;

/// Tallest a window sized from its content gets; beyond this it scrolls.
const MAX_HEIGHT: f32 = 800.0;

/// Starting window size and minimum size of a page in the given interface mode.
///
/// Main, Settings and Presets then take their height from their content.
pub(super) fn window_limits(page: Page, ui_mode: UiMode) -> (iced::Size, iced::Size) {
    let ((w, h), (min_w, min_h)) = match (page, ui_mode) {
        (Page::Main, UiMode::Advanced) => ((WINDOW_WIDTH, 600.0), (WINDOW_WIDTH, 600.0)),
        (Page::Main, UiMode::Minimal) => ((WINDOW_WIDTH, 250.0), (WINDOW_WIDTH, 250.0)),
        (Page::Settings, _) => ((WINDOW_WIDTH, 350.0), (WINDOW_WIDTH, 350.0)),
        (Page::Error, _) => ((WINDOW_WIDTH, 300.0), (WINDOW_WIDTH, 300.0)),
        (Page::Presets, _) => ((WINDOW_WIDTH, 350.0), (WINDOW_WIDTH, 350.0)),
        (Page::Journal, _) => ((WINDOW_WIDTH, 600.0), (WINDOW_WIDTH, 600.0)),
    };
    (iced::Size::new(w, h), iced::Size::new(min_w, min_h))
}

/// Opens the main window, sized for the page and mode, and returns its id and open task.
pub(super) fn open_main_window(
    (size, min_size): (iced::Size, iced::Size),
) -> (window::Id, Task<Message>) {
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
        let (id, open_task) = open_main_window(self.limits(Page::Main, self.ui_mode));
        // Record the id right away so a rapid second request sees the
        // window as open instead of opening another one.
        self.main_window = Some(id);
        self.page = Page::Main;
        // The poll was paused while hidden; show current values at once.
        self.snapshot.kernel_status = read_kernel_status();
        open_task
    }

    /// The size limits of a page, using its measured height once one is known.
    fn limits(&self, page: Page, ui_mode: UiMode) -> (iced::Size, iced::Size) {
        let (mut size, mut min_size) = window_limits(page, ui_mode);
        if let Some(&(.., height)) = self
            .heights
            .iter()
            .find(|(p, m, _)| (*p, *m) == (page, ui_mode))
        {
            size.height = height;
            min_size.height = height;
        }
        (size, min_size)
    }

    /// Remembers how tall a page's content is and resizes the window to match.
    pub(super) fn fit_content(&mut self, page: Page, ui_mode: UiMode, height: f32) -> Task<Message> {
        // A measurement can arrive after the page or mode has already changed.
        if (page, ui_mode) != (self.page, self.ui_mode) {
            return Task::none();
        }
        let height = height.ceil().min(MAX_HEIGHT);
        if self.limits(page, ui_mode).0.height == height {
            return Task::none();
        }
        self.heights.retain(|(p, m, _)| (*p, *m) != (page, ui_mode));
        self.heights.push((page, ui_mode, height));
        self.fit_window()
    }

    /// Resizes the open window to fit the current page and interface mode.
    fn fit_window(&self) -> Task<Message> {
        let Some(id) = self.main_window else {
            return Task::none();
        };
        let (size, min_size) = self.limits(self.page, self.ui_mode);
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
        let before = self.limits(self.page, self.ui_mode);
        change(self);
        if self.limits(self.page, self.ui_mode) == before {
            Task::none()
        } else {
            self.fit_window()
        }
    }
}