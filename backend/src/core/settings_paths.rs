//! The path of a Settings section as the interface shows it, read from the
//! frontend's English labels and its section table: a server refusal that sends
//! the owner to Settings is checked against it.

const EN: &str = include_str!("../../../frontend/src/lib/i18n/locales/en.ts");
const ROUTES: &str = include_str!("../../../frontend/src/lib/routes.ts");

/// The English label of an i18n key, either quote style: `'key': 'label'` or `"key": "label"`.
pub fn label(key: &str) -> String {
    let at = ["'", "\""]
        .iter()
        .find_map(|q| EN.find(&format!("{q}{key}{q}: ")))
        .unwrap_or_else(|| panic!("no English label for {key}"))
        + key.len()
        + 4;
    let quote = &EN[at..=at];
    EN[at + 1..]
        .split(quote)
        .next()
        .unwrap_or_else(|| panic!("an unterminated label for {key}"))
        .to_owned()
}

/// « Settings › <page> › <section> » for the section titled `title_key`, on the
/// page `SETTINGS_SECTIONS` puts it.
pub fn section_path(title_key: &str) -> String {
    let table = &ROUTES[ROUTES
        .find("export const SETTINGS_SECTIONS")
        .expect("the section table")..];
    let at = table
        .find(&format!("title: '{title_key}'"))
        .unwrap_or_else(|| panic!("no section titled {title_key}"));
    let entry = &table[table[..at].rfind('{').expect("the section's entry")..at];
    let page = entry
        .split("page: '")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .unwrap_or_else(|| panic!("no page for {title_key}"));
    format!(
        "{} › {} › {}",
        label("nav.config"),
        label(&format!("settings.pages.{page}.title")),
        label(title_key)
    )
}
