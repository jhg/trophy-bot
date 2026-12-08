//! Portable, streaming full backup and restore. See docs/specs/backup-restore.md.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, EntityTrait, IntoActiveModel, PaginatorTrait,
    TransactionTrait,
};
use sea_orm_migration::MigratorTrait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bot::images;
use crate::entities::{
    bot_stats, guild_settings, guilds, leaderboard_panels, role_rewards, role_trophies,
    role_trophy_observations, role_trophy_rules, trophies, trophy_role_grants, trophy_role_rules,
    user_trophies,
};
use crate::migrations::Migrator;

const FORMAT: &str = "trophy-bot-backup";
const FORMAT_VERSION: u32 = 1;
const PAGE: u64 = 500;
const TABLES: [&str; 12] = [
    "guilds",
    "trophies",
    "user_trophies",
    "role_trophies",
    "guild_settings",
    "role_rewards",
    "role_trophy_rules",
    "role_trophy_observations",
    "trophy_role_rules",
    "trophy_role_grants",
    "leaderboard_panels",
    "bot_stats",
];
const PRE_ROLE_TROPHY_TABLES: [&str; 7] = [
    "guilds",
    "trophies",
    "user_trophies",
    "guild_settings",
    "role_rewards",
    "leaderboard_panels",
    "bot_stats",
];
const PRE_TROPHY_ROLE_TABLES: [&str; 9] = [
    "guilds",
    "trophies",
    "user_trophies",
    "guild_settings",
    "role_rewards",
    "role_trophy_rules",
    "role_trophy_observations",
    "leaderboard_panels",
    "bot_stats",
];
const PRE_ROLE_AWARD_TABLES: [&str; 11] = [
    "guilds",
    "trophies",
    "user_trophies",
    "guild_settings",
    "role_rewards",
    "role_trophy_rules",
    "role_trophy_observations",
    "trophy_role_rules",
    "trophy_role_grants",
    "leaderboard_panels",
    "bot_stats",
];
const SCHEMA_INITIAL: &str = "m20260708_000001_initial_schema";
const SCHEMA_ROLE_TROPHY: &str = "m20261130_000001_role_trophies";
const SCHEMA_TROPHY_METADATA: &str = "m20261130_000002_trophy_metadata";
const SCHEMA_TROPHY_ROLE: &str = "m20261130_000003_trophy_roles";
const SCHEMA_ROLE_AWARD: &str = "m20261208_000001_award_trophies_to_roles";
const SCHEMA_PANEL_KIND: &str = "m20261208_000002_leaderboard_panel_kind";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ItemMeta {
    bytes: u64,
    sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TableMeta {
    rows: u64,
    bytes: u64,
    sha256: String,
}
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Manifest {
    format: String,
    format_version: u32,
    created_at: String,
    app_version: String,
    schema_version: String,
    source_database: String,
    tables: BTreeMap<String, TableMeta>,
    images: BTreeMap<String, ItemMeta>,
}

fn hex_hash(hash: impl AsRef<[u8]>) -> String {
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}
fn hash_file(path: &Path) -> Result<ItemMeta> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "not a regular file: {}",
        path.display()
    );
    let mut hash = Sha256::new();
    let bytes = io::copy(&mut file, &mut hash)?;
    Ok(ItemMeta {
        bytes,
        sha256: hex_hash(hash.finalize()),
    })
}
fn json_line<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(line)
}
fn table_path(name: &str) -> String {
    format!("tables/{name}.jsonl")
}
fn schema_version() -> Result<String> {
    Ok(Migrator::migrations()
        .last()
        .context("no migrations registered")?
        .name()
        .to_owned())
}
/// A bounded reader: each call fetches at most one database page.
struct PagedReader<'a> {
    next: Box<dyn FnMut() -> Result<Option<Vec<u8>>> + 'a>,
    buffer: Vec<u8>,
    offset: usize,
    hash: Sha256,
}
impl Read for PagedReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.offset == self.buffer.len() {
            self.buffer = (self.next)().map_err(io::Error::other)?.unwrap_or_default();
            self.offset = 0;
            if self.buffer.is_empty() {
                return Ok(0);
            }
        }
        let n = out.len().min(self.buffer.len() - self.offset);
        out[..n].copy_from_slice(&self.buffer[self.offset..self.offset + n]);
        self.hash.update(&out[..n]);
        self.offset += n;
        Ok(n)
    }
}
fn tar_append<R: Read>(
    builder: &mut tar::Builder<RWriter>,
    name: &str,
    size: u64,
    reader: R,
) -> Result<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(size);
    header.set_mode(0o600);
    header.set_cksum();
    builder.append_data(&mut header, name, reader)?;
    Ok(())
}
type RWriter = zstd::stream::write::Encoder<'static, File>;
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

/// Create the archive without touching the bot's database or image directory.
pub async fn backup(db: &DatabaseConnection, path: &Path) -> Result<()> {
    ensure!(!path.exists(), "backup already exists: {}", path.display());
    let txn = if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        db.begin_with_config(
            Some(sea_orm::IsolationLevel::RepeatableRead),
            Some(sea_orm::AccessMode::ReadOnly),
        )
        .await?
    } else {
        db.begin().await?
    };
    let applied = sea_orm_migration::seaql_migrations::Entity::find()
        .all(&txn)
        .await?;
    let expected: BTreeSet<_> = Migrator::migrations()
        .iter()
        .map(|m| m.name().to_owned())
        .collect();
    let actual: BTreeSet<_> = applied.into_iter().map(|m| m.version).collect();
    ensure!(
        actual == expected,
        "database migrations differ from this binary"
    );
    // The first SELECT establishes the SQLite/PostgreSQL snapshot.
    let mut tables = BTreeMap::new();
    macro_rules! measure {
        ($entity:ty, $name:expr) => {{
            let pager = <$entity>::find().paginate(&txn, PAGE);
            let mut page = 0;
            let mut rows = 0;
            let mut bytes = 0;
            let mut hash = Sha256::new();
            loop {
                let batch = pager.fetch_page(page).await?;
                if batch.is_empty() {
                    break;
                }
                for model in batch {
                    let line = json_line(&model)?;
                    rows += 1;
                    bytes += line.len() as u64;
                    hash.update(&line);
                }
                page += 1;
            }
            tables.insert(
                $name.to_string(),
                TableMeta {
                    rows,
                    bytes,
                    sha256: hex_hash(hash.finalize()),
                },
            );
        }};
    }
    measure!(guilds::Entity, "guilds");
    measure!(trophies::Entity, "trophies");
    measure!(user_trophies::Entity, "user_trophies");
    measure!(role_trophies::Entity, "role_trophies");
    measure!(guild_settings::Entity, "guild_settings");
    measure!(role_rewards::Entity, "role_rewards");
    measure!(role_trophy_rules::Entity, "role_trophy_rules");
    measure!(role_trophy_observations::Entity, "role_trophy_observations");
    measure!(trophy_role_rules::Entity, "trophy_role_rules");
    measure!(trophy_role_grants::Entity, "trophy_role_grants");
    measure!(leaderboard_panels::Entity, "leaderboard_panels");
    measure!(bot_stats::Entity, "bot_stats");

    let mut images = BTreeMap::new();
    let pager = trophies::Entity::find().paginate(&txn, PAGE);
    let mut page = 0;
    loop {
        let batch = pager.fetch_page(page).await?;
        if batch.is_empty() {
            break;
        }
        for trophy in batch {
            if let Some(name) = trophy.image {
                ensure!(
                    images::is_safe_relative_name(&name),
                    "unsafe image name: {name}"
                );
                if !images.contains_key(&name) {
                    images.insert(name.clone(), hash_file(&images::root().join(&name))?);
                }
            }
        }
        page += 1;
    }
    let env = fs::read(".env").context("read .env")?;
    let manifest = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        created_at: chrono::Utc::now().to_rfc3339(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: schema_version()?,
        source_database: format!("{:?}", db.get_database_backend()).to_lowercase(),
        tables,
        images,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;

    let result = async {
        let file = private_file(path)?;
        let mut encoder = zstd::stream::write::Encoder::new(file, 9)?;
        encoder.include_checksum(true)?;
        let mut tar = tar::Builder::new(encoder);
        tar_append(
            &mut tar,
            "manifest.json",
            manifest_bytes.len() as u64,
            manifest_bytes.as_slice(),
        )?;
        macro_rules! write_table {
            ($entity:ty, $name:expr) => {{
                let meta = &manifest.tables[$name];
                let pager = <$entity>::find().paginate(&txn, PAGE);
                let mut page = 0;
                let handle = tokio::runtime::Handle::current();
                let mut reader = PagedReader {
                    next: Box::new(|| {
                        let batch = tokio::task::block_in_place(|| {
                            handle.block_on(pager.fetch_page(page))
                        })?;
                        page += 1;
                        if batch.is_empty() {
                            return Ok(None);
                        }
                        let mut bytes = Vec::new();
                        for model in batch {
                            bytes.extend(json_line(&model)?);
                        }
                        Ok(Some(bytes))
                    }),
                    buffer: Vec::new(),
                    offset: 0,
                    hash: Sha256::new(),
                };
                tar_append(&mut tar, &table_path($name), meta.bytes, &mut reader)?;
                ensure!(
                    hex_hash(reader.hash.finalize()) == meta.sha256,
                    "table changed during backup: {}",
                    $name
                );
            }};
        }
        write_table!(guilds::Entity, "guilds");
        write_table!(trophies::Entity, "trophies");
        write_table!(user_trophies::Entity, "user_trophies");
        write_table!(role_trophies::Entity, "role_trophies");
        write_table!(guild_settings::Entity, "guild_settings");
        write_table!(role_rewards::Entity, "role_rewards");
        write_table!(role_trophy_rules::Entity, "role_trophy_rules");
        write_table!(role_trophy_observations::Entity, "role_trophy_observations");
        write_table!(trophy_role_rules::Entity, "trophy_role_rules");
        write_table!(trophy_role_grants::Entity, "trophy_role_grants");
        write_table!(leaderboard_panels::Entity, "leaderboard_panels");
        write_table!(bot_stats::Entity, "bot_stats");
        for (name, meta) in &manifest.images {
            let file = File::open(images::root().join(name))?;
            let mut reader = HashReader {
                inner: file,
                hash: Sha256::new(),
            };
            tar_append(&mut tar, &format!("images/{name}"), meta.bytes, &mut reader)?;
            ensure!(
                hex_hash(reader.hash.finalize()) == meta.sha256,
                "image changed during backup: {name}"
            );
        }
        tar_append(&mut tar, ".env", env.len() as u64, env.as_slice())?;
        let encoder = tar.into_inner()?;
        encoder.finish()?.sync_all()?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let rollback = txn.rollback().await;
    if result.is_err() || rollback.is_err() {
        let _ = fs::remove_file(path);
    }
    result?;
    rollback?;
    log::info!(
        "backup saved to {} ({} images)",
        path.display(),
        manifest.images.len()
    );
    Ok(())
}
struct HashReader<R> {
    inner: R,
    hash: Sha256,
}
impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

struct CheckedArchive {
    manifest: Manifest,
    env: Vec<u8>,
    missing_images: BTreeSet<String>,
}
fn open_archive(
    path: &Path,
) -> Result<tar::Archive<zstd::stream::read::Decoder<'static, BufReader<File>>>> {
    let file = File::open(path).with_context(|| format!("open backup {}", path.display()))?;
    Ok(tar::Archive::new(zstd::stream::read::Decoder::new(file)?))
}
fn read_limited<R: Read>(reader: &mut R, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "archive entry too large");
    Ok(bytes)
}
fn image_hash<R: Read>(reader: &mut R) -> Result<ItemMeta> {
    let mut hash = Sha256::new();
    let bytes = io::copy(reader, &mut hash)?;
    Ok(ItemMeta {
        bytes,
        sha256: hex_hash(hash.finalize()),
    })
}
fn table_lines<R: Read, F: FnMut(&[u8]) -> Result<()>>(
    reader: R,
    mut check: F,
) -> Result<TableMeta> {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    let mut hash = Sha256::new();
    let mut rows = 0;
    let mut bytes = 0;
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        ensure!(n <= 1_000_000, "JSONL row exceeds 1 MB");
        ensure!(line.ends_with(b"\n"), "JSONL row lacks newline");
        check(&line[..n - 1])?;
        hash.update(&line);
        rows += 1;
        bytes += n as u64;
    }
    Ok(TableMeta {
        rows,
        bytes,
        sha256: hex_hash(hash.finalize()),
    })
}
fn preflight(path: &Path) -> Result<CheckedArchive> {
    let mut archive = open_archive(path)?;
    let mut manifest = None;
    let mut env = None;
    let mut table_seen = BTreeSet::new();
    let mut image_seen = BTreeSet::new();
    let mut image_refs = BTreeSet::new();
    let mut guild_ids = BTreeSet::new();
    let mut trophy_guilds = BTreeMap::new();
    let mut trophy_names = BTreeSet::new();
    let mut award_ids = BTreeSet::new();
    let mut role_award_ids = BTreeSet::new();
    let mut settings_guilds = BTreeSet::new();
    let mut reward_ids = BTreeSet::new();
    let mut reward_roles = BTreeSet::new();
    let mut rule_ids = BTreeSet::new();
    let mut rule_links = BTreeSet::new();
    let mut observation_links = BTreeSet::new();
    let mut trophy_role_links = BTreeSet::new();
    let mut trophy_role_grants_seen = BTreeSet::new();
    let mut panel_guilds = BTreeSet::new();
    let mut stat_ids = BTreeSet::new();
    let mut stat_names = BTreeSet::new();
    let mut next_table = 0;
    let mut expected_tables: &[&str] = &TABLES;
    for (position, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        ensure!(
            entry.header().entry_type().is_file(),
            "archive contains non-file entry"
        );
        let path = entry
            .path()?
            .to_str()
            .context("non-UTF8 archive path")?
            .to_owned();
        if position == 0 {
            ensure!(path == "manifest.json", "manifest.json must be first");
            let data = read_limited(&mut entry, 2_000_000)?;
            let m: Manifest = serde_json::from_slice(&data)?;
            ensure!(
                m.format == FORMAT && m.format_version == FORMAT_VERSION,
                "unsupported backup format"
            );
            let migrations = Migrator::migrations();
            ensure!(
                migrations
                    .iter()
                    .any(|migration| migration.name() == m.schema_version),
                "unsupported backup schema version: {}",
                m.schema_version
            );
            expected_tables = match m.schema_version.as_str() {
                SCHEMA_INITIAL => &PRE_ROLE_TROPHY_TABLES,
                SCHEMA_ROLE_TROPHY | SCHEMA_TROPHY_METADATA => &PRE_TROPHY_ROLE_TABLES,
                SCHEMA_TROPHY_ROLE => &PRE_ROLE_AWARD_TABLES,
                SCHEMA_ROLE_AWARD | SCHEMA_PANEL_KIND => &TABLES,
                other => bail!("unsupported backup schema version: {other}"),
            };
            ensure!(
                m.tables.len() == expected_tables.len()
                    && expected_tables.iter().all(|t| m.tables.contains_key(*t)),
                "unexpected table list"
            );
            manifest = Some(m);
        } else {
            ensure!(env.is_none(), "entries after .env are not allowed");
            let m = manifest.as_ref().context("missing manifest")?;
            if let Some(name) = path
                .strip_prefix("tables/")
                .and_then(|s| s.strip_suffix(".jsonl"))
            {
                ensure!(
                    next_table < expected_tables.len() && name == expected_tables[next_table],
                    "tables are out of order: {name}"
                );
                next_table += 1;
                ensure!(
                    expected_tables.contains(&name) && table_seen.insert(name.to_owned()),
                    "unexpected or duplicate table: {name}"
                );
                let actual = match name {
                    "guilds" => table_lines(&mut entry, |row| {
                        let model: guilds::Model = serde_json::from_slice(row)?;
                        ensure!(guild_ids.insert(model.id), "duplicate guild id");
                        Ok(())
                    })?,
                    "trophies" => table_lines(&mut entry, |row| {
                        let trophy: trophies::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&trophy.guild_id),
                            "trophy references missing guild"
                        );
                        ensure!(
                            trophy_guilds.insert(trophy.id, trophy.guild_id).is_none(),
                            "duplicate trophy id"
                        );
                        ensure!(
                            trophy_names.insert((trophy.guild_id, trophy.normalized_name.clone())),
                            "duplicate trophy name"
                        );
                        if let Some(image) = trophy.image {
                            ensure!(
                                images::is_safe_relative_name(&image),
                                "unsafe image name: {image}"
                            );
                            image_refs.insert(image);
                        }
                        Ok(())
                    })?,
                    "user_trophies" => table_lines(&mut entry, |row| {
                        let model: user_trophies::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id),
                            "award references missing guild"
                        );
                        ensure!(
                            trophy_guilds.get(&model.trophy_id) == Some(&model.guild_id),
                            "award references missing or cross-guild trophy"
                        );
                        ensure!(award_ids.insert(model.id), "duplicate award id");
                        Ok(())
                    })?,
                    "role_trophies" => table_lines(&mut entry, |row| {
                        let model: role_trophies::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id),
                            "role award references missing guild"
                        );
                        ensure!(
                            trophy_guilds.get(&model.trophy_id) == Some(&model.guild_id),
                            "role award references missing or cross-guild trophy"
                        );
                        ensure!(role_award_ids.insert(model.id), "duplicate role award id");
                        Ok(())
                    })?,
                    "guild_settings" => table_lines(&mut entry, |row| {
                        let model: guild_settings::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id)
                                && settings_guilds.insert(model.guild_id),
                            "invalid or duplicate settings guild"
                        );
                        Ok(())
                    })?,
                    "role_rewards" => table_lines(&mut entry, |row| {
                        let model: role_rewards::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id),
                            "reward references missing guild"
                        );
                        ensure!(
                            reward_ids.insert(model.id)
                                && reward_roles.insert((model.guild_id, model.role_id)),
                            "duplicate reward"
                        );
                        Ok(())
                    })?,
                    "role_trophy_rules" => table_lines(&mut entry, |row| {
                        let model: role_trophy_rules::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id)
                                && trophy_guilds.get(&model.trophy_id) == Some(&model.guild_id)
                                && rule_ids.insert(model.id)
                                && rule_links.insert((
                                    model.guild_id,
                                    model.role_id,
                                    model.trophy_id
                                )),
                            "invalid or duplicate role trophy rule"
                        );
                        Ok(())
                    })?,
                    "role_trophy_observations" => table_lines(&mut entry, |row| {
                        let model: role_trophy_observations::Model = serde_json::from_slice(row)?;
                        ensure!(
                            rule_ids.contains(&model.rule_id)
                                && observation_links.insert((model.rule_id, model.user_id)),
                            "invalid or duplicate role trophy observation"
                        );
                        Ok(())
                    })?,
                    "trophy_role_rules" => table_lines(&mut entry, |row| {
                        let model: trophy_role_rules::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id)
                                && trophy_guilds.get(&model.trophy_id) == Some(&model.guild_id)
                                && trophy_role_links.insert((
                                    model.guild_id,
                                    model.trophy_id,
                                    model.role_id
                                )),
                            "invalid or duplicate trophy role rule"
                        );
                        Ok(())
                    })?,
                    "trophy_role_grants" => table_lines(&mut entry, |row| {
                        let model: trophy_role_grants::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id)
                                && trophy_role_grants_seen.insert((
                                    model.guild_id,
                                    model.user_id,
                                    model.role_id,
                                    model.trophy_id
                                )),
                            "invalid or duplicate permanent trophy role grant"
                        );
                        Ok(())
                    })?,
                    "leaderboard_panels" => table_lines(&mut entry, |row| {
                        let model: leaderboard_panels::Model = serde_json::from_slice(row)?;
                        ensure!(
                            guild_ids.contains(&model.guild_id)
                                && panel_guilds.insert(model.guild_id),
                            "invalid or duplicate panel guild"
                        );
                        Ok(())
                    })?,
                    "bot_stats" => table_lines(&mut entry, |row| {
                        let model: bot_stats::Model = serde_json::from_slice(row)?;
                        ensure!(
                            stat_ids.insert(model.id) && stat_names.insert(model.name),
                            "duplicate bot stat"
                        );
                        Ok(())
                    })?,
                    _ => unreachable!(),
                };
                let expected = &m.tables[name];
                ensure!(
                    actual.rows == expected.rows
                        && actual.bytes == expected.bytes
                        && actual.sha256 == expected.sha256,
                    "table checksum/count mismatch: {name}"
                );
            } else if let Some(name) = path.strip_prefix("images/") {
                ensure!(
                    next_table == expected_tables.len(),
                    "images appear before tables"
                );
                ensure!(
                    images::is_safe_relative_name(name) && image_seen.insert(name.to_owned()),
                    "unexpected or duplicate image: {name}"
                );
                let expected = m
                    .images
                    .get(name)
                    .with_context(|| format!("image not in manifest: {name}"))?;
                let actual = image_hash(&mut entry)?;
                ensure!(
                    actual.bytes == expected.bytes && actual.sha256 == expected.sha256,
                    "image checksum mismatch: {name}"
                );
            } else if path == ".env" {
                ensure!(
                    next_table == expected_tables.len(),
                    ".env appears before tables"
                );
                ensure!(env.is_none(), "duplicate .env entry");
                env = Some(read_limited(&mut entry, 1_000_000)?);
            } else {
                bail!("unexpected archive entry: {path}");
            }
        }
    }
    let manifest = manifest.context("empty backup")?;
    ensure!(
        table_seen.len() == expected_tables.len(),
        "backup is missing a table"
    );
    ensure!(
        image_seen.is_subset(&image_refs),
        "backup contains unreferenced images"
    );
    let missing_images: BTreeSet<_> = image_refs.difference(&image_seen).cloned().collect();
    let env = env.context("backup is missing .env")?;
    env_database_url(&env)?;
    Ok(CheckedArchive {
        manifest,
        env,
        missing_images,
    })
}

fn env_database_url(env: &[u8]) -> Result<String> {
    let mut url = None;
    for item in dotenvy::from_read_iter(env) {
        let (key, value) = item?;
        if key == "DATABASE_URL" {
            ensure!(url.is_none(), "duplicate DATABASE_URL in backup .env");
            ensure!(!value.is_empty(), "empty DATABASE_URL in backup .env");
            url = Some(value);
        }
    }
    url.context("backup .env has no DATABASE_URL")
}
fn is_database_url_assignment(line: &str) -> bool {
    let line = line.trim_start();
    let line = if let Some(rest) = line.strip_prefix("export") {
        if rest.chars().next().is_some_and(char::is_whitespace) {
            rest.trim_start()
        } else {
            line
        }
    } else {
        line
    };
    line.strip_prefix("DATABASE_URL")
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}
fn env_with_database_url(backup: &[u8], url: &str) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(backup)?;
    let mut out = String::new();
    let mut found = false;
    for line in text.lines() {
        if is_database_url_assignment(line) {
            ensure!(!found, "duplicate DATABASE_URL in backup .env");
            out.push_str(&format!(
                "DATABASE_URL='{}'\n",
                url.replace('\\', "\\\\").replace('\'', "\\'")
            ));
            found = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    ensure!(found, "backup .env has no DATABASE_URL");
    // Image roots are local deployment paths, like the database URL.
    let root = images::root();
    let mut preserved = String::new();
    for line in out.lines() {
        if line.trim_start().starts_with("IMAGES_DIR=") {
            continue;
        }
        preserved.push_str(line);
        preserved.push('\n');
    }
    preserved.push_str(&format!(
        "IMAGES_DIR='{}'\n",
        root.display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
    ));
    Ok(preserved.into_bytes())
}

fn env_images_dir(env: &[u8]) -> Result<std::path::PathBuf> {
    let mut root = None;
    for item in dotenvy::from_read_iter(env) {
        let (key, value) = item?;
        if key == "IMAGES_DIR" {
            ensure!(root.is_none(), "duplicate IMAGES_DIR in backup .env");
            root = Some(std::path::PathBuf::from(value));
        }
    }
    Ok(root.unwrap_or_else(|| std::path::PathBuf::from(images::IMAGES_DIR)))
}

pub struct RestoreOptions {
    pub replace: bool,
    pub keep_env: bool,
    pub use_backup_database_url: bool,
}
/// Validate the complete archive before touching the destination, then replace
/// data and images. Re-running `--replace` repairs an interrupted restore.
pub async fn restore(current_url: &str, path: &Path, opts: RestoreOptions) -> Result<()> {
    ensure!(
        !(opts.keep_env && opts.use_backup_database_url),
        "--keep-env and --use-backup-database-url conflict"
    );
    let checked = preflight(path)?;
    let archive_path = fs::canonicalize(path)?;
    let images_dir = if opts.use_backup_database_url {
        env_images_dir(&checked.env)?
    } else {
        images::root()
    };
    if let Ok(image_path) = fs::canonicalize(&images_dir) {
        ensure!(
            !archive_path.starts_with(image_path),
            "backup archive is inside images/ and would be deleted"
        );
    }
    let images_dir = images_dir.as_path();
    if let Ok(metadata) = fs::symlink_metadata(images_dir) {
        ensure!(!metadata.file_type().is_symlink(), "images is a symlink");
        ensure!(metadata.is_dir(), "images is not a directory");
        if !opts.replace {
            ensure!(
                fs::read_dir(images_dir)?.next().is_none(),
                "images directory is not empty; use --replace"
            );
        }
    }
    if let Ok(metadata) = fs::symlink_metadata(".env") {
        ensure!(!metadata.file_type().is_symlink(), ".env is a symlink");
        ensure!(metadata.is_file(), ".env is not a regular file");
    }
    let url = if opts.use_backup_database_url {
        env_database_url(&checked.env)?
    } else {
        current_url.to_owned()
    };
    let db = sea_orm::Database::connect(&url)
        .await
        .context("connect restore database")?;
    // A failed connection or malformed archive must leave .env untouched.
    let restored_env = if opts.keep_env {
        None
    } else if opts.use_backup_database_url {
        Some(checked.env.clone())
    } else {
        Some(env_with_database_url(&checked.env, current_url)?)
    };
    if opts.replace {
        if let Some(env) = &restored_env {
            write_env(env)?;
        }
        Migrator::fresh(&db).await?;
    } else {
        Migrator::up(&db, None).await?;
        macro_rules! empty {
            ($entity:ty) => {
                ensure!(
                    <$entity>::find().count(&db).await? == 0,
                    "database is not empty; use --replace"
                );
            };
        }
        empty!(guilds::Entity);
        empty!(trophies::Entity);
        empty!(user_trophies::Entity);
        empty!(role_trophies::Entity);
        empty!(guild_settings::Entity);
        empty!(role_rewards::Entity);
        empty!(role_trophy_rules::Entity);
        empty!(role_trophy_observations::Entity);
        empty!(trophy_role_rules::Entity);
        empty!(trophy_role_grants::Entity);
        empty!(leaderboard_panels::Entity);
        empty!(bot_stats::Entity);
        if let Some(env) = &restored_env {
            write_env(env)?;
        }
    }
    // Older backups restore with their own table set; the table list is
    // selected from the manifest schema version during preflight.
    if images_dir.exists() && opts.replace {
        fs::remove_dir_all(images_dir)?;
    }
    fs::create_dir_all(images_dir)?;

    let txn = db.begin().await?;
    let mut archive = open_archive(path)?;
    let mut restored_tables = BTreeSet::new();
    let mut restored_images = BTreeSet::new();
    let mut restored_env = false;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry
            .path()?
            .to_str()
            .context("non-UTF8 archive path")?
            .to_owned();
        if let Some(name) = path
            .strip_prefix("tables/")
            .and_then(|s| s.strip_suffix(".jsonl"))
        {
            ensure!(
                TABLES.contains(&name) && restored_tables.insert(name.to_owned()),
                "unexpected or duplicate table: {name}"
            );
            macro_rules! import_table {
                ($entity:ty, $model:ty, $transform:expr) => {{
                    let mut reader = BufReader::new(&mut entry);
                    let mut line = String::new();
                    let mut batch = Vec::with_capacity(500);
                    let mut hash = Sha256::new();
                    let mut rows = 0u64;
                    let mut bytes = 0u64;
                    loop {
                        line.clear();
                        if reader.read_line(&mut line)? == 0 {
                            break;
                        }
                        hash.update(line.as_bytes());
                        rows += 1;
                        bytes += line.len() as u64;
                        let model: $model = serde_json::from_str(&line)?;
                        let model: $model = ($transform)(model);
                        batch.push(model.into_active_model());
                        if batch.len() == 500 {
                            <$entity>::insert_many(std::mem::take(&mut batch))
                                .exec(&txn)
                                .await?;
                        }
                    }
                    if !batch.is_empty() {
                        <$entity>::insert_many(batch).exec(&txn).await?;
                    }
                    let expected = &checked.manifest.tables[name];
                    ensure!(
                        rows == expected.rows
                            && bytes == expected.bytes
                            && hex_hash(hash.finalize()) == expected.sha256,
                        "table changed after preflight: {name}"
                    );
                }};
            }
            match name {
                "guilds" => import_table!(guilds::Entity, guilds::Model, |m| m),
                "trophies" => import_table!(
                    trophies::Entity,
                    trophies::Model,
                    |mut m: trophies::Model| {
                        if m.image
                            .as_ref()
                            .is_some_and(|n| checked.missing_images.contains(n))
                        {
                            m.image = None;
                        }
                        m
                    }
                ),
                "user_trophies" => {
                    import_table!(user_trophies::Entity, user_trophies::Model, |m| m)
                }
                "role_trophies" => {
                    import_table!(role_trophies::Entity, role_trophies::Model, |m| m)
                }
                "guild_settings" => {
                    import_table!(guild_settings::Entity, guild_settings::Model, |m| m)
                }
                "role_rewards" => import_table!(role_rewards::Entity, role_rewards::Model, |m| m),
                "role_trophy_rules" => {
                    import_table!(role_trophy_rules::Entity, role_trophy_rules::Model, |m| m)
                }
                "role_trophy_observations" => import_table!(
                    role_trophy_observations::Entity,
                    role_trophy_observations::Model,
                    |m| m
                ),
                "trophy_role_rules" => {
                    import_table!(trophy_role_rules::Entity, trophy_role_rules::Model, |m| m)
                }
                "trophy_role_grants" => {
                    import_table!(trophy_role_grants::Entity, trophy_role_grants::Model, |m| m)
                }
                "leaderboard_panels" => {
                    import_table!(leaderboard_panels::Entity, leaderboard_panels::Model, |m| m)
                }
                "bot_stats" => import_table!(bot_stats::Entity, bot_stats::Model, |m| m),
                _ => unreachable!(),
            }
        } else if let Some(name) = path.strip_prefix("images/") {
            ensure!(
                images::is_safe_relative_name(name) && restored_images.insert(name.to_owned()),
                "unexpected or duplicate image: {name}"
            );
            let mut file = OpenOptions::new().write(true).create_new(true).open({
                let path = images_dir.join(name);
                fs::create_dir_all(path.parent().context("image has no parent")?)?;
                path
            })?;
            let mut reader = HashReader {
                inner: &mut entry,
                hash: Sha256::new(),
            };
            let bytes = io::copy(&mut reader, &mut file)?;
            let actual = ItemMeta {
                bytes,
                sha256: hex_hash(reader.hash.finalize()),
            };
            // Hash the bytes as they are written to disk, not a later read.
            let expected = checked
                .manifest
                .images
                .get(name)
                .context("image absent from manifest")?;
            ensure!(actual == *expected, "image changed after preflight: {name}");
            file.sync_all()?;
        } else if path == "manifest.json" {
            let bytes = read_limited(&mut entry, 2_000_000)?;
            let manifest: Manifest = serde_json::from_slice(&bytes)?;
            ensure!(
                manifest == checked.manifest,
                "manifest changed after preflight"
            );
        } else if path == ".env" {
            ensure!(!restored_env, "duplicate .env");
            restored_env = true;
            ensure!(
                read_limited(&mut entry, 1_000_000)? == checked.env,
                ".env changed after preflight"
            );
        } else {
            bail!("unexpected archive entry during restore: {path}");
        }
    }
    ensure!(
        restored_tables.len() == checked.manifest.tables.len() && restored_env,
        "archive changed after preflight"
    );
    for name in checked.manifest.images.keys() {
        if !checked.missing_images.contains(name) {
            ensure!(
                restored_images.contains(name),
                "image disappeared after preflight: {name}"
            );
        }
    }
    txn.commit().await?;
    if db.get_database_backend() == sea_orm::DbBackend::Postgres {
        // Explicit restored IDs do not advance PostgreSQL's serial sequence.
        // The next bot_stats insert must use a fresh ID.
        let sequence = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Postgres,
                "SELECT setval(pg_get_serial_sequence('bot_stats', 'id'), \
             COALESCE((SELECT MAX(id) FROM bot_stats), 1), \
             EXISTS (SELECT 1 FROM bot_stats))"
                    .to_owned(),
            ))
            .await?
            .context("PostgreSQL did not return bot_stats sequence value")?;
        let next: Option<i64> = sequence.try_get("", "setval")?;
        ensure!(
            next.is_some(),
            "bot_stats has no PostgreSQL serial sequence"
        );
    }
    Migrator::up(&db, None).await?;
    for name in &checked.missing_images {
        log::warn!("restored trophy without missing image: {name}");
    }
    log::info!(
        "restored backup {} ({} missing images)",
        path.display(),
        checked.missing_images.len()
    );
    Ok(())
}
fn write_env(bytes: &[u8]) -> Result<()> {
    if Path::new(".env").exists() {
        fs::write(".env", bytes)?;
    } else {
        let mut file = private_file(Path::new(".env"))?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(unix)]
    fs::set_permissions(".env", std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_paths_allow_one_server_directory() {
        assert!(images::is_safe_relative_name("42/abc.png"));
        assert!(images::is_safe_relative_name("old-flat.png"));
        assert!(!images::is_safe_relative_name("42/../secret"));
        assert!(!images::is_safe_relative_name("42/a.png?ex=1"));
    }

    #[test]
    fn backed_up_env_keeps_other_values_but_uses_destination_database() {
        let archived = b"export DATABASE_URL = 'sqlite://./source.sqlite?mode=rwc'\nDISCORD_TOKEN='original'\n";
        assert_eq!(
            env_database_url(archived).unwrap(),
            "sqlite://./source.sqlite?mode=rwc"
        );
        let restored =
            env_with_database_url(archived, "sqlite://./target.sqlite?mode=rwc").unwrap();
        assert_eq!(
            env_database_url(&restored).unwrap(),
            "sqlite://./target.sqlite?mode=rwc"
        );
        assert!(
            std::str::from_utf8(&restored)
                .unwrap()
                .contains("DISCORD_TOKEN='original'")
        );
    }
}
