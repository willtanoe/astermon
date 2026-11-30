//! Minimal symlink-safe file open helpers shared outside storage.

use std::path::Path;

use crate::error::{AppError, AppResult};

/// Open a regular file for reading without following a trailing symlink (`O_NOFOLLOW`).
pub fn open_read_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// Async variant of [`open_read_no_follow`] returning a `tokio` file.
pub async fn open_read_no_follow_async(path: &Path) -> AppResult<tokio::fs::File> {
    let path = path.to_path_buf();
    let opened = tokio::task::spawn_blocking(move || open_read_no_follow(&path))
        .await
        .map_err(AppError::from)?;
    match opened {
        Ok(file) => Ok(tokio::fs::File::from_std(file)),
        Err(error) if is_symlink_refusal(&error) => {
            Err(AppError::Forbidden("symbolic links are not supported"))
        }
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
            Err(AppError::bad_request("only regular files can be opened"))
        }
        Err(error) => Err(error.into()),
    }
}

fn is_symlink_refusal(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::ELOOP)
    }
    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}
