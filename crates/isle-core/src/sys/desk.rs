//! Desktop activity: clipboard, notifications, progress scraped from other apps.

use crate::image::SharedImage;

#[derive(Clone, Debug, PartialEq)]
pub enum ClipContent {
    /// At most 500 characters; `chars` is the full length.
    Text { preview: String, chars: usize },
    Files(Vec<String>),
    Image { thumb: SharedImage, width: u32, height: u32 },
    Other,
}

/// The clipboard changed. Content marked private by its source app is never reported.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipItem {
    /// Increases with every change; pass to `Command::ClipboardRestore`.
    pub seq: u32,
    pub content: ClipContent,
    /// False for what the provider does not keep: it can be shown, not put back.
    pub restorable: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToastInfo {
    pub id: u32,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub icon: Option<SharedImage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessState {
    Allowed,
    Denied,
    /// The user has not been asked yet.
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressSource {
    /// A percentage found in a window title.
    #[default]
    Title,
    /// An Explorer copy/move/delete dialog.
    FileOperation,
}

/// Another app's window that is showing progress.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowProgress {
    /// HWND value; pass to `Command::FocusWindow`.
    pub window: u64,
    pub source: ProgressSource,
    pub app_name: String,
    /// Window title with the percentage removed.
    pub title: String,
    /// 0..=1.
    pub fraction: f32,
    pub icon: Option<SharedImage>,
}

/// A picture of another app's window, for previews. Lives in memory only.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowPeek {
    /// HWND value, as given to `Command::PeekWindow`.
    pub window: u64,
    /// None when the window is gone, minimized, or cannot be captured.
    pub image: Option<SharedImage>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DownloadPhase {
    #[default]
    Active,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DownloadItem {
    /// Final path once finished, the partial file's path while active.
    pub path: String,
    /// File name to show (without the browser's temporary extension).
    pub name: String,
    pub bytes: u64,
    /// Browsers do not expose the total size of a partial file, so this is usually None.
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub phase: DownloadPhase,
}
