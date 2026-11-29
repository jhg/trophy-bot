//! SeaORM entities for the normalized schema. One module per table,
//! matching `docs/specs/schema.md` exactly.
//!
//! Consumers import the lowercase modules and use `<module>::Entity`
//! (e.g. `use crate::entities::trophies;` … `trophies::Entity::find()`);
//! there are deliberately no `Entity as CamelCase` re-export aliases so
//! only one import style exists.

pub mod bot_stats;
pub mod guild_settings;
pub mod guilds;
pub mod leaderboard_panels;
pub mod role_rewards;
pub mod trophies;
pub mod user_trophies;
