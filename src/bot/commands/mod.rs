//! One file per slash command. `all()` is the single
//! registration point consumed by the framework in `src/bot/mod.rs`.
//!
//! All commands are implemented; each file carries the poise handler
//! plus its business logic (or delegates to shared modules such as
//! `crate::bot::render`).

mod about;
// `pub(crate)` modules expose their plain business-logic functions to the
// smoke harness (`crate::smoke`) — the poise handlers stay untouched.
pub(crate) mod award;
pub(crate) mod clear;
pub(crate) mod create;
// `pub(crate)` so the /delete confirmation-button handler
// (`src/bot/buttons.rs`) can reach `delete_trophy` on confirm.
pub(crate) mod delete;
mod details;
mod edit;
mod export;
mod forgetme;
mod help;
pub(super) mod holders;
mod imsafe;
mod invite;
mod leaderboard;
mod panel;
mod permissions;
mod ping;
pub(crate) mod revoke;
pub(crate) mod rewards;
mod role_trophies;
mod settings;
pub(crate) mod show;
mod trophy_roles;
// `pub(crate)` so the framework's `post_command` hook (src/bot/mod.rs) can
// reach `stats::record_successful_run` for the success-only run counters.
pub(crate) mod stats;
mod suggest;
mod support;
pub(super) mod trophies;

use crate::bot::{Data, Error};

/// Every command the bot registers, in registration order.
pub fn all() -> Vec<poise::Command<Data, Error>> {
    vec![
        // Bot utility
        ping::ping(),
        about::about(),
        help::help(),
        invite::invite(),
        support::support(),
        suggest::suggest(),
        stats::stats(),
        imsafe::imsafe(),
        permissions::permissions(),
        forgetme::forgetme(),
        // Trophy management
        create::create(),
        edit::edit(),
        delete::delete(),
        award::award(),
        revoke::revoke(),
        clear::clear(),
        details::details(),
        // User-facing
        show::show(),
        holders::holders(),
        trophies::trophies(),
        leaderboard::leaderboard(),
        // Server administration
        settings::settings(),
        rewards::rewards(),
        role_trophies::role_trophies(),
        trophy_roles::trophy_roles(),
        panel::panel(),
        export::export(),
    ]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use poise::serenity_prelude::Permissions;

    use super::*;

    fn find(commands: &[poise::Command<Data, Error>], name: &str) -> usize {
        commands
            .iter()
            .position(|c| c.name == name)
            .unwrap_or_else(|| panic!("command /{name} not registered"))
    }

    #[test]
    fn registers_all_27_commands() {
        let commands = all();
        assert_eq!(commands.len(), 27);

        let expected = [
            "ping",
            "about",
            "help",
            "invite",
            "support",
            "suggest",
            "stats",
            "imsafe",
            "permissions",
            "forgetme",
            "create",
            "edit",
            "delete",
            "award",
            "revoke",
            "clear",
            "details",
            "show",
            "holders",
            "trophies",
            "leaderboard",
            "settings",
            "rewards",
            "role-trophies",
            "trophy-roles",
            "panel",
            "export",
        ];
        for name in expected {
            find(&commands, name);
        }
        assert!(
            !commands.iter().any(|c| c.name == "bench"),
            "old bench command must be gone"
        );
    }

    #[test]
    fn holders_is_in_discord_registration_payload() {
        let payload = poise::builtins::create_application_commands(&all());
        let commands = serde_json::to_value(payload).expect("serialize Discord commands");
        let holders = commands
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == "holders")
            .expect("/holders in Discord payload");
        let options = holders["options"].as_array().expect("holders options");
        assert_eq!(options[0]["name"], "trophy");
        assert_eq!(options[1]["name"], "page");
    }

    #[test]
    fn award_revoke_and_clear_accept_user_or_role_targets() {
        let payload = poise::builtins::create_application_commands(&all());
        let commands = serde_json::to_value(payload).expect("serialize Discord commands");
        let options = |name: &str| {
            commands
                .as_array()
                .unwrap()
                .iter()
                .find(|command| command["name"] == name)
                .expect("command in payload")["options"]
                .as_array()
                .expect("command options")
                .clone()
        };

        let award = options("award");
        assert_eq!(award[1]["name"], "user");
        assert_eq!(award[1]["required"], false);
        assert_eq!(award[2]["name"], "role");
        assert_eq!(award[2]["type"], 8);

        let revoke = options("revoke");
        assert_eq!(revoke[1]["name"], "user");
        assert_eq!(revoke[1]["required"], false);
        assert_eq!(revoke[2]["name"], "role");
        assert_eq!(revoke[2]["autocomplete"], true);

        let clear = options("clear");
        assert_eq!(clear[0]["name"], "user");
        assert_eq!(clear[0]["required"], false);
        assert_eq!(clear[1]["name"], "role");
        assert_eq!(clear[1]["autocomplete"], true);

        let leaderboard = options("leaderboard");
        assert_eq!(leaderboard[0]["name"], "page");
        assert_eq!(leaderboard[1]["name"], "kind");
        let choices = leaderboard[1]["choices"].as_array().expect("kind choices");
        assert_eq!(choices[0]["name"], "Users");
        assert_eq!(choices[1]["name"], "Roles");
    }

    #[test]
    fn management_commands_require_manage_guild() {
        let commands = all();
        for name in [
            "imsafe",
            "permissions",
            "create",
            "edit",
            "delete",
            "award",
            "revoke",
            "clear",
            "details",
            "settings",
            "rewards",
            "panel",
        ] {
            let command = &commands[find(&commands, name)];
            assert_eq!(
                command.default_member_permissions,
                Permissions::MANAGE_GUILD,
                "/{name} must default to Manage Guild"
            );
            // rust-parity-plan §2: permissions are checked at registration
            // AND defensively at runtime. Poise applies a parent command's
            // `required_permissions` to its subcommands too, so setting it
            // on the top-level command covers `/rewards add` etc.
            assert_eq!(
                command.required_permissions,
                Permissions::MANAGE_GUILD,
                "/{name} must require Manage Guild at runtime"
            );
            assert!(command.guild_only, "/{name} must be guild-only");
        }
    }

    #[test]
    fn export_and_forgetme_require_administrator() {
        let commands = all();
        for name in ["export", "forgetme"] {
            let command = &commands[find(&commands, name)];
            assert_eq!(
                command.default_member_permissions,
                Permissions::ADMINISTRATOR,
                "/{name} must default to Administrator"
            );
            assert_eq!(
                command.required_permissions,
                Permissions::ADMINISTRATOR,
                "/{name} must require Administrator at runtime"
            );
            assert!(command.guild_only, "/{name} must be guild-only");
        }
    }

    #[test]
    fn user_facing_commands_are_guild_only_without_default_permissions() {
        let commands = all();
        for name in ["show", "trophies", "leaderboard"] {
            let command = &commands[find(&commands, name)];
            assert_eq!(command.default_member_permissions, Permissions::empty());
            assert_eq!(
                command.required_permissions,
                Permissions::empty(),
                "/{name} must not demand runtime permissions"
            );
            assert!(command.guild_only, "/{name} must be guild-only");
        }
    }

    #[test]
    fn stats_and_suggest_have_ten_second_cooldowns() {
        let commands = all();
        for name in ["stats", "suggest"] {
            let command = &commands[find(&commands, name)];
            let config = command.cooldown_config.read().unwrap();
            assert_eq!(
                config.user,
                Some(Duration::from_secs(10)),
                "/{name} must have a 10s user cooldown"
            );
        }
    }

    #[test]
    fn every_command_has_a_description() {
        for command in all() {
            let description = command
                .description
                .as_deref()
                .unwrap_or_else(|| panic!("/{} has no description", command.name));
            assert!(!description.is_empty());
            assert!(
                description.len() <= 100,
                "/{} description exceeds Discord's 100-char limit",
                command.name
            );
        }
    }
}
