//! Shared trophy-image pipeline (F3: validate BEFORE any persistence).
//!
//! Used by `/create` (batch C1) and reusable by `/edit` (batch C8, F6):
//! 1. [`validate`] the attachment *metadata* (content-type + declared size)
//!    before anything is downloaded or written;
//! 2. [`download`] the attachment via reqwest and save it under
//!    [`IMAGES_DIR`] as `{guild_id}/{trophy_uuid}.{ext}` (see [`filename`]);
//! 3. [`remove`] for best-effort cleanup when a later DB step fails.

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use uuid::Uuid;

/// Default root for trophy images; override with `IMAGES_DIR`.
pub const IMAGES_DIR: &str = "images";

pub fn root() -> PathBuf {
    std::env::var_os("IMAGES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(IMAGES_DIR))
}

/// Accept one server directory and one file, plus old flat references.
pub fn is_safe_relative_name(name: &str) -> bool {
    if name.is_empty() || name.contains('\\') || name.contains('?') || name.contains('#') {
        return false;
    }
    let parts: Vec<_> = name.split('/').collect();
    match parts.as_slice() {
        [file] => *file != "." && *file != ".." && !file.is_empty(),
        [server, file] => {
            !server.is_empty()
                && server.bytes().all(|b| b.is_ascii_digit())
                && *file != "."
                && *file != ".."
                && !file.is_empty()
        }
        _ => false,
    }
}

/// Discord's 25 MiB message request limit, minus room for multipart metadata
/// and the embed when the bot re-uploads the image in `/show`.
pub const MAX_IMAGE_BYTES: u32 = 25 * 1024 * 1024 - 64 * 1024;

/// HTTP timeout for a single attachment download.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// Why an attachment was rejected before download. The caller maps each
/// variant to its own localized error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    /// Content type is not PNG, JPEG, GIF, WebP or AVIF.
    UnsupportedType,
    /// Declared size exceeds [`MAX_IMAGE_BYTES`].
    TooLarge,
}

/// Validates attachment metadata and returns the canonical file extension.
///
/// The check uses the Discord-reported `content_type` (not the filename, F3:
/// the legacy extension-from-filename check was spoofable) and the declared
/// byte size. Accepted types: `image/png`, `image/jpeg` (+ the non-standard
/// `image/jpg`), `image/gif`, `image/webp`, `image/avif`; parameters after
/// `;` are ignored.
pub fn validate(content_type: Option<&str>, size: u32) -> Result<&'static str, ImageError> {
    let normalized = content_type.map(|ct| {
        ct.split(';')
            .next()
            .unwrap_or(ct)
            .trim()
            .to_ascii_lowercase()
    });
    let ext = match normalized.as_deref() {
        Some("image/png") => "png",
        Some("image/jpeg") | Some("image/jpg") => "jpg",
        Some("image/gif") => "gif",
        Some("image/webp") => "webp",
        Some("image/avif") => "avif",
        _ => return Err(ImageError::UnsupportedType),
    };
    if size > MAX_IMAGE_BYTES {
        return Err(ImageError::TooLarge);
    }
    Ok(ext)
}

/// Stored relative path for a trophy image: `{guild_id}/{trophy_uuid}.{ext}`.
pub fn filename(guild_id: i64, trophy_id: Uuid, ext: &str) -> String {
    format!("{guild_id}/{trophy_id}.{ext}")
}

/// Downloads `url` and saves it under [`IMAGES_DIR`]/`filename`, returning the
/// bytes (so the caller can also attach them to the reply without re-reading).
///
/// Defense in depth: the *actual* downloaded size is re-checked against
/// [`MAX_IMAGE_BYTES`] — the declared attachment size already passed
/// [`validate`], but the two must agree.
pub async fn download(url: &str, filename: &str) -> anyhow::Result<Vec<u8>> {
    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .context("build HTTP client")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .context("request attachment")?
        .error_for_status()
        .context("attachment response status")?;
    if let Some(size) = response.content_length() {
        anyhow::ensure!(
            size <= u64::from(MAX_IMAGE_BYTES),
            "attachment exceeds image size limit"
        );
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context("read attachment body")? {
        anyhow::ensure!(
            chunk.len() <= MAX_IMAGE_BYTES as usize - bytes.len(),
            "downloaded image exceeds {} byte limit",
            MAX_IMAGE_BYTES
        );
        bytes.extend_from_slice(&chunk);
    }

    // Async I/O keeps large images from blocking a Tokio worker thread.
    anyhow::ensure!(is_safe_relative_name(filename), "unsafe image filename");
    let path = root().join(filename);
    tokio::fs::create_dir_all(path.parent().context("image has no parent")?)
        .await
        .context("create images directory")?;
    tokio::fs::write(&path, &bytes)
        .await
        .with_context(|| format!("write {}", path.display()))?;
    Ok(bytes)
}

/// Best-effort removal of a stored image (rollback path when the DB insert
/// fails after the file was already saved, /delete, /edit replacement,
/// /forgetme purge). Never fails: errors are logged.
///
/// Callers pass raw DB values, so names with path separators (possible only
/// via corrupt/crafted legacy data) are refused rather than letting
/// `images/../…` unlink files outside [`IMAGES_DIR`] — mirroring the guard
/// `/show` applies before reading the same field.
pub async fn remove(filename: &str) {
    if !is_safe_relative_name(filename) {
        log::warn!("refusing to remove unsafe image path: {filename:?}");
        return;
    }
    let path = root().join(filename);
    if let Err(err) = tokio::fs::remove_file(&path).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("failed to remove image {}: {err}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_accepts_supported_content_types() {
        assert_eq!(validate(Some("image/png"), 1), Ok("png"));
        assert_eq!(validate(Some("image/jpeg"), 1), Ok("jpg"));
        assert_eq!(validate(Some("image/jpg"), 1), Ok("jpg"));
        assert_eq!(validate(Some("image/gif"), 1), Ok("gif"));
        assert_eq!(validate(Some("image/webp"), 1), Ok("webp"));
        assert_eq!(validate(Some("image/avif"), 1), Ok("avif"));
    }

    #[test]
    fn validate_is_case_insensitive_and_ignores_parameters() {
        assert_eq!(validate(Some("IMAGE/PNG"), 1), Ok("png"));
        assert_eq!(validate(Some("image/gif; charset=binary"), 1), Ok("gif"));
        assert_eq!(validate(Some(" image/jpeg "), 1), Ok("jpg"));
    }

    #[test]
    fn validate_rejects_unsupported_or_missing_content_types() {
        assert_eq!(
            validate(Some("image/svg+xml"), 1),
            Err(ImageError::UnsupportedType)
        );
        assert_eq!(
            validate(Some("text/html"), 1),
            Err(ImageError::UnsupportedType)
        );
        assert_eq!(
            validate(Some("application/octet-stream"), 1),
            Err(ImageError::UnsupportedType)
        );
        assert_eq!(validate(None, 1), Err(ImageError::UnsupportedType));
    }

    #[test]
    fn validate_enforces_the_size_limit() {
        assert_eq!(validate(Some("image/png"), MAX_IMAGE_BYTES), Ok("png"));
        assert_eq!(
            validate(Some("image/png"), MAX_IMAGE_BYTES + 1),
            Err(ImageError::TooLarge)
        );
    }

    #[test]
    fn filename_embeds_guild_and_trophy_uuid() {
        let id = Uuid::now_v7();
        assert_eq!(filename(42, id, "png"), format!("42/{id}.png"));
    }

    #[tokio::test]
    async fn remove_of_missing_file_is_a_silent_noop() {
        remove("definitely-not-there.png").await;
    }

    #[tokio::test]
    async fn remove_deletes_a_plain_filename_under_images_dir() {
        let name = filename(7, Uuid::now_v7(), "png");
        let path = root().join(&name);
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&path, b"bytes").await.unwrap();

        remove(&name).await;
        assert!(!path.exists());
    }

    #[test]
    fn safe_relative_name_rejects_traversal() {
        assert!(is_safe_relative_name("1_abc.png"));
        assert!(is_safe_relative_name(&filename(1, Uuid::now_v7(), "gif")));
        assert!(!is_safe_relative_name("1/../escape.png"));
        assert!(!is_safe_relative_name("1/name.png?ex=123"));
        assert!(!is_safe_relative_name("../json.sqlite"));
        assert!(!is_safe_relative_name("sub/dir.png"));
        assert!(!is_safe_relative_name("..\\json.sqlite"));
        assert!(!is_safe_relative_name("/etc/passwd"));
    }

    #[tokio::test]
    async fn remove_refuses_to_traverse_outside_images_dir() {
        // A sentinel file NEXT TO images/ (what `images/../<name>` resolves
        // to) must survive a remove() call with a traversing stored name.
        let sentinel = format!("traversal-sentinel-{}.tmp", Uuid::now_v7());
        tokio::fs::write(&sentinel, b"do not delete").await.unwrap();

        remove(&format!("../{sentinel}")).await;

        let survived = Path::new(&sentinel).exists();
        tokio::fs::remove_file(&sentinel).await.unwrap();
        assert!(
            survived,
            "remove() must not unlink files outside {IMAGES_DIR}/"
        );
    }
}
