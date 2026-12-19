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
    section_path_in(ROUTES, title_key)
}

fn section_path_in(routes: &str, title_key: &str) -> String {
    // The table alone, up to its closing `];`: a later array of the file is not a section.
    let start = routes
        .find("export const SETTINGS_SECTIONS")
        .expect("the section table");
    let end = start
        + routes[start..]
            .find("\n];")
            .expect("the end of the section table");
    let table = &routes[start..end];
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "no section titled later.title")]
    fn a_title_after_the_section_table_is_not_a_section() {
        let routes = "export const SETTINGS_SECTIONS = [\n  { id: 'a', page: 'you', title: 'a.title' },\n];\n\
                      export const LATER = [\n  { id: 'b', page: 'you', title: 'later.title' },\n];\n";
        section_path_in(routes, "later.title");
    }
}
