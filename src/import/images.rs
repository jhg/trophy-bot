//! Phase 6 — trophy images (`docs/specs/migration-import.md`).
//!
//! Local images are copied into a per-server directory with a new safe name
//! (missing files → NULL + report). CDN URLs are downloaded
//! best-effort with bounded concurrency; any failure (including running
//! offline) marks the URL expired and stores NULL — image handling can never
//! fail the import. Orphan disk files are listed for optional manual cleanup.

use super::report::{DownloadedImage, ExpiredImageUrl, ImportReport, MissingImageFile};
use super::{ImageSource, ImportOptions, PreparedGuild};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A pending CDN download, addressed back to its prepared trophy by index.
struct DownloadJob {
    guild: usize,
    trophy: usize,
    url: String,
    filename: String,
}

/// Resolves every prepared trophy's `image_source` into its final stored
/// `image` filename (or `None`), reporting all anomalies. Runs before the
/// import transaction so no network I/O happens inside it.
pub(super) async fn resolve(
    guilds: &mut [PreparedGuild],
    opts: &ImportOptions,
    report: &mut ImportReport,
) {
    let mut jobs: Vec<DownloadJob> = Vec::new();
    let referenced_sources: HashSet<String> = guilds
        .iter()
        .flat_map(|g| g.trophies.iter())
        .filter_map(|t| match &t.image_source {
            Some(ImageSource::Local(name)) => Some(name.clone()),
            _ => None,
        })
        .collect();
    for (gi, guild) in guilds.iter_mut().enumerate() {
        for (ti, trophy) in guild.trophies.iter_mut().enumerate() {
            match trophy.image_source.take() {
                None => {}
                Some(ImageSource::Local(filename)) => {
                    let safe_source = !filename.contains('/')
                        && !filename.contains('\\')
                        && filename != "."
                        && filename != "..";
                    let source = opts.images_dir.join(&filename);
                    let dest_name = format!(
                        "{}/{}.{}",
                        trophy.guild_id,
                        trophy.id,
                        url_extension(&filename)
                    );
                    let dest = opts.target_images_dir.join(&dest_name);
                    let copied = safe_source
                        && source.is_file()
                        && dest
                            .parent()
                            .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
                        && std::fs::copy(&source, &dest).is_ok();
                    if copied {
                        trophy.image = Some(dest_name);
                        report.local_images_kept += 1;
                    } else {
                        report.missing_image_files.push(MissingImageFile {
                            guild_id: trophy.guild_id,
                            legacy_id: trophy.legacy_id.clone(),
                            filename,
                        });
                    }
                }
                Some(ImageSource::Url(url)) => {
                    let filename =
                        format!("{}/{}.{}", trophy.guild_id, trophy.id, url_extension(&url));
                    jobs.push(DownloadJob {
                        guild: gi,
                        trophy: ti,
                        url,
                        filename,
                    });
                }
            }
        }
    }

    scan_orphan_disk_files(&referenced_sources, &opts.images_dir, report);
    let failures = download_all(&jobs, opts).await;
    record_downloads(guilds, report, jobs, failures);
}

fn record_downloads(
    guilds: &mut [PreparedGuild],
    report: &mut ImportReport,
    jobs: Vec<DownloadJob>,
    failures: Vec<Option<String>>,
) {
    for (job, failure) in jobs.into_iter().zip(failures) {
        let trophy = &mut guilds[job.guild].trophies[job.trophy];
        if let Some(reason) = failure {
            report.expired_image_urls.push(ExpiredImageUrl {
                guild_id: trophy.guild_id,
                legacy_id: trophy.legacy_id.clone(),
                url: job.url,
                reason,
            });
        } else {
            report.downloaded_images.push(DownloadedImage {
                guild_id: trophy.guild_id,
                legacy_id: trophy.legacy_id.clone(),
                url: job.url,
                filename: job.filename.clone(),
            });
            trophy.image = Some(job.filename);
        }
    }
}

/// Best-effort concurrent downloads; `None` means success, and `Some` holds
/// the failure reason. Entries stay aligned with `jobs`.
async fn download_all(jobs: &[DownloadJob], opts: &ImportOptions) -> Vec<Option<String>> {
    let mut failures = vec![Some("download task did not complete".to_owned()); jobs.len()];
    if jobs.is_empty() {
        return failures;
    }
    let client = match reqwest::Client::builder()
        .timeout(opts.http_timeout)
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            log::warn!(
                "HTTP client unavailable for {} image URLs: {err}",
                jobs.len()
            );
            failures.fill(Some(err.to_string()));
            return failures;
        }
    };
    if let Err(err) = std::fs::create_dir_all(&opts.target_images_dir) {
        log::warn!(
            "cannot create images dir {} for CDN downloads: {err}",
            opts.target_images_dir.display()
        );
        failures.fill(Some(err.to_string()));
        return failures;
    }

    log::info!("downloading {} CDN trophy images (best-effort)", jobs.len());
    let concurrency = opts.download_concurrency.max(1);
    let mut set = tokio::task::JoinSet::new();
    let mut next = 0usize;
    loop {
        while set.len() < concurrency && next < jobs.len() {
            let client = client.clone();
            let url = jobs[next].url.clone();
            let dest = opts.target_images_dir.join(&jobs[next].filename);
            let idx = next;
            set.spawn(async move { (idx, download_one(&client, &url, &dest).await) });
            next += 1;
        }
        match set.join_next().await {
            None => break,
            Some(Err(join_err)) => log::warn!("image download task failed: {join_err}"),
            Some(Ok((idx, Err(err)))) => {
                log::debug!("image URL unavailable ({}): {err:#}", jobs[idx].url);
                failures[idx] = Some(err.to_string());
            }
            Some(Ok((idx, Ok(())))) => failures[idx] = None,
        }
    }
    failures
}

async fn download_one(client: &reqwest::Client, url: &str, dest: &PathBuf) -> anyhow::Result<()> {
    let bytes = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    std::fs::create_dir_all(
        dest.parent()
            .ok_or_else(|| anyhow::anyhow!("no image directory"))?,
    )?;
    std::fs::write(dest, &bytes)?;
    Ok(())
}

/// Lists files under the images dir referenced by no imported trophy.
fn scan_orphan_disk_files(
    referenced: &HashSet<String>,
    images_dir: &Path,
    report: &mut ImportReport,
) {
    let Ok(entries) = std::fs::read_dir(images_dir) else {
        return; // No images dir at all: nothing to list.
    };
    for entry in entries.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !referenced.contains(name.as_str()) {
            report.orphan_disk_files.push(name);
        }
    }
    report.orphan_disk_files.sort();
}

/// File extension for a downloaded CDN image, taken from the URL path
/// (query/fragment stripped); falls back to `png`.
fn url_extension(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let file = path.rsplit('/').next().unwrap_or("");
    match file.rsplit_once('.') {
        Some((_, ext))
            if !ext.is_empty()
                && ext.len() <= 8
                && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            ext
        }
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::{DownloadJob, record_downloads, url_extension};
    use crate::import::{ImportReport, LegacyData, prepare};
    use crate::legacy::LegacyBot;

    #[test]
    fn successful_download_is_recorded_without_http() {
        let data = LegacyData {
            bot: LegacyBot::default(),
            guilds: serde_json::from_str(
                r#"{"400":{"trophies":{"current":1,"1":{"name":"Remote","value":1,"creator":"1","created":1,"signed":false,"details":"d","image":"https://cdn.example/pic.gif"}},"users":{}}}"#,
            )
            .expect("fixture"),
        };
        let mut report = ImportReport::default();
        let mut guilds =
            prepare(&data, chrono::Utc::now().naive_utc(), &mut report).expect("prepare fixture");
        let filename = format!("400/{}.gif", guilds[0].trophies[0].id);
        record_downloads(
            &mut guilds,
            &mut report,
            vec![DownloadJob {
                guild: 0,
                trophy: 0,
                url: "https://cdn.example/pic.gif".into(),
                filename: filename.clone(),
            }],
            vec![None],
        );
        assert_eq!(
            guilds[0].trophies[0].image.as_deref(),
            Some(filename.as_str())
        );
        assert_eq!(report.downloaded_images.len(), 1);
        assert_eq!(report.downloaded_images[0].filename, filename);
        assert!(report.expired_image_urls.is_empty());
    }

    #[test]
    fn url_extension_strips_query_and_falls_back_to_png() {
        assert_eq!(
            url_extension("https://cdn.discordapp.com/a/b/pic.gif?ex=1&is=2"),
            "gif"
        );
        assert_eq!(
            url_extension("https://cdn.discordapp.com/a/b/pic.PNG"),
            "PNG"
        );
        assert_eq!(url_extension("https://cdn.discordapp.com/a/b/noext"), "png");
        assert_eq!(
            url_extension("https://cdn.discordapp.com/a/b/trailingdot."),
            "png"
        );
        assert_eq!(
            url_extension("https://cdn.discordapp.com/a/b/pic.webp#frag"),
            "webp"
        );
    }
}
