//! A person's avatar.

/// The fill of the avatar for a conversation's newest sender, as [`avatar_color`] makes it; one
/// colour for every conversation that names no sender.
pub fn sender_color(summary: &mail_domain::ThreadSummary) -> String {
    avatar_color(summary.from.as_ref().map_or("", |from| from.email.as_str()))
}

/// A person's avatar fill, stable for an address: the UI kit's person hash (design/03 section 13),
/// the colour its `Avatar` gives the same address, as the text a tile's style takes.
pub fn avatar_color(email: &str) -> String {
    ui_components::components::content::avatar::person_hue(email)
        .hex()
        .css()
}
