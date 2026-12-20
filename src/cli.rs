use clap::Parser;
use dotenvy::dotenv;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::Write as _;
use std::sync::OnceLock;

/// A process-local key keeps the same ID recognizable in this run without
/// writing its raw value or a reversible, unkeyed hash to the logs.
fn id_alias(id: &str) -> String {
    static HASHER: OnceLock<RandomState> = OnceLock::new();
    let hash = HASHER.get_or_init(RandomState::new).hash_one(id);
    format!("[id:{:010x}]", hash & 0x00ff_ffff_ffff)
}

/// Discord snowflakes are long decimal numbers. Replace them after formatting
/// so IDs embedded in error details are covered as well as direct log fields.
fn redact_ids(message: &str) -> String {
    let mut redacted = String::with_capacity(message.len());
    let mut chars = message.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_ascii_digit() {
            let mut end = start + 1;
            while let Some(&(index, next)) = chars.peek() {
                if !next.is_ascii_digit() {
                    break;
                }
                chars.next();
                end = index + 1;
            }
            if end - start >= 15 {
                redacted.push_str(&id_alias(&message[start..end]));
            } else {
                redacted.push_str(&message[start..end]);
            }
        } else {
            redacted.push(ch);
        }
    }
    redacted
}

#[derive(Parser)] // Does not implement Debug to avoid leaking sensitive info.
#[command(version, about, long_about = None)]
pub struct Cli {
    /// Enable debug logging.
    #[arg(long, default_value_t = false, env = "DEBUG")]
    pub debug: bool,
    /// To register commands in a test guild (for faster testing), set this to the guild ID.
    #[arg(long, env = "TEST_GUILD_ID")]
    pub test_guild_id: Option<u64>,

    #[arg(long, env = "DATABASE_URL")]
    pub database_url: String,

    #[arg(long, default_value_t = 0, env = "SHARD_START")]
    pub shard_start: u32,
    #[arg(long, default_value_t = 3, env = "SHARD_END")]
    pub shard_end: u32,
    #[arg(long, default_value_t = 4, env = "SHARD_TOTAL")]
    pub shard_total: u32,

    #[arg(long, env = "DISCORD_BOT_ID")]
    pub bot_id: String,
    #[arg(long, env = "DISCORD_TOKEN")]
    pub(crate) token: String, // Accessible only inside the crate.

    // Subcommand migrate
    #[command(subcommand)]
    pub command: Option<crate::migrations::MigrateSubcommands>,
}

impl Cli {
    pub fn parse() -> Self {
        env_logger::builder()
            .filter_level(log::LevelFilter::Debug)
            .format(|buf, record| {
                let line = format!(
                    "[{} {} {}] {}",
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    record.level(),
                    record.target(),
                    record.args()
                );
                writeln!(buf, "{}", redact_ids(&line))
            })
            .init();
        log::info!(
            "Starting {} {}",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION")
        );

        if let Err(e) = dotenv() {
            log::error!("Can not load .env file: {}", e);
        }
        let args: Self = Parser::parse();

        if args.debug {
            log::debug!("Options for bot ID {} parsed", args.bot_id);
        } else {
            log::set_max_level(log::LevelFilter::Warn);
        }

        args
    }
}

#[cfg(test)]
mod tests {
    use super::redact_ids;

    #[test]
    fn logs_hide_snowflakes_in_context_and_error_urls() {
        let line = "guild=123456789012345678, user=987654321098765432; https://discord.com/api/v10/guilds/123456789012345678/members/987654321098765432";
        let redacted = redact_ids(line);
        assert_eq!(redacted.matches("[id:").count(), 4);
        assert!(!redacted.contains("123456789012345678"));
        assert!(!redacted.contains("987654321098765432"));
        let guild = redact_ids("123456789012345678");
        let user = redact_ids("987654321098765432");
        assert_ne!(guild, user);
        assert_eq!(redacted.matches(&guild).count(), 2);
        assert_eq!(redacted.matches(&user).count(), 2);
    }

    #[test]
    fn logs_keep_short_counts_and_unicode_text() {
        assert_eq!(
            redact_ids("2987 guilds, 13919 trophies, 73727 awards; error: inválido"),
            "2987 guilds, 13919 trophies, 73727 awards; error: inválido"
        );
    }
}
