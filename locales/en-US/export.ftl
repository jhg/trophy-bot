# /export — en-US catalog (batch C15).
# Keys are prefixed `export-` to never collide with other catalogs.

export-title = 📦 Server data export
export-description = Attached is a JSON export of this server's { $bot_name } Bot data: { $trophies ->
    [one] { $trophies } trophy
   *[other] { $trophies } trophies
}, { $awards ->
    [one] { $awards } award
   *[other] { $awards } awards
}, { $role_awards ->
    [one] { $role_awards } role award
   *[other] { $role_awards } role awards
} and { $rewards ->
    [one] { $rewards } role reward
   *[other] { $rewards } role rewards
}.
