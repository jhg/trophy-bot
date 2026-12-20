//! `/help` — static usage guide (spec: docs/specs/commands-utility.md).
//!
//! The localized content in `locales/en-US/statics.ftl` describes the current
//! command set and Discord-native permissions. The legacy help taught the
//! deprecated custom `/permissions` system.

use poise::serenity_prelude as serenity;

use crate::bot::{Context, Error, util};
use crate::i18n;

/// Stop it! Get some help!
#[poise::command(slash_command)]
pub async fn help(ctx: Context<'_>) -> Result<(), Error> {
    let locale = util::locale(&ctx);

    let embed = serenity::CreateEmbed::new()
        .title(i18n::t(&locale, "help-title"))
        .description(i18n::t(&locale, "help-description"))
        .colour(util::COLOR_MAIN);

    util::reply_embed(ctx, embed, false).await
}

#[cfg(test)]
mod tests {
    use crate::i18n;

    #[test]
    fn help_description_fits_in_embed() {
        let locale = i18n::resolve(None);
        let description = i18n::t(&locale, "help-description");
        // Embeds cap descriptions at 4096 characters.
        assert!(description.chars().count() <= 4096);
    }
}
