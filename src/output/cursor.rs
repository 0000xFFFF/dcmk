//! Hides the mouse pointer by pointing the toolkit at an invisible cursor theme.
//!
//! OpenCV's highgui has no call for this, so `--hide-cursor` writes a theme
//! whose every cursor is one transparent pixel and sets `XCURSOR_PATH` and
//! `XCURSOR_THEME` before the window library starts. That covers X11 and
//! clients that load their own cursor on Wayland. A compositor that draws the
//! pointer itself (cage) reads its theme from its own environment, which is
//! why `launch.sh` sets the same variables in front of `cage`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// One 1x1 fully transparent image in Xcursor format.
const BLANK: &[u8] = include_bytes!("../../assets/cursors/blank/cursors/left_ptr");

/// Cursor names that toolkits and compositors ask for.
const NAMES: &[&str] = &[
    "left_ptr",
    "default",
    "arrow",
    "top_left_arrow",
    "pointer",
    "hand1",
    "hand2",
    "text",
    "xterm",
    "crosshair",
    "cross",
    "watch",
    "wait",
    "progress",
    "left_ptr_watch",
    "fleur",
    "move",
    "grab",
    "grabbing",
    "all-scroll",
    "not-allowed",
    "X_cursor",
    "size_all",
    "ew-resize",
    "ns-resize",
    "nwse-resize",
    "nesw-resize",
    "col-resize",
    "row-resize",
];

/// Writes the theme below `dir` and returns the folder to use as XCURSOR_PATH.
pub fn write_theme(dir: &Path) -> Result<PathBuf> {
    let theme = dir.join("blank");
    let cursors = theme.join("cursors");
    std::fs::create_dir_all(&cursors)
        .with_context(|| format!("cannot create {}", cursors.display()))?;
    std::fs::write(theme.join("index.theme"), "[Icon Theme]\nName=blank\n")?;
    for name in NAMES {
        std::fs::write(cursors.join(name), BLANK)?;
    }
    Ok(dir.to_path_buf())
}

/// Call before any other thread exists and before the window is created.
pub fn hide() -> Result<()> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("dcmk-cursor-{}", std::process::id()));
    let path = write_theme(&base)?;
    // SAFETY: called first thing in main, while the process is single threaded.
    unsafe {
        std::env::set_var("XCURSOR_PATH", &path);
        std::env::set_var("XCURSOR_THEME", "blank");
        std::env::set_var("XCURSOR_SIZE", "1");
    }
    // The files are only needed while the toolkit starts, but it may reload
    // them later, so leave them; the folder is tiny and lives in the runtime dir.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_is_written_and_valid() {
        let dir = std::env::temp_dir().join(format!("dcmk-cursor-test-{}", std::process::id()));
        write_theme(&dir).unwrap();
        let file = std::fs::read(dir.join("blank/cursors/left_ptr")).unwrap();
        assert_eq!(&file[..4], b"Xcur");
        assert_eq!(file, BLANK);
        assert!(dir.join("blank/cursors/default").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
