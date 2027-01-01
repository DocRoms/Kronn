//! The README of an exported folder (KT-2202). Kronn writes the block between two marker
//! lines, from the JSON it exports: what is masked there is masked here. The text around
//! the block belongs to people and is given back byte for byte.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use anyhow::{bail, ensure, Result as Checked};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FILE: &str = "README.md";
pub const BEGIN: &str = "<!-- kronn:begin -->";
pub const END: &str = "<!-- kronn:end -->";
/// What people may write around the block.
pub const MAX_AROUND: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Around {
    pub before: String,
    pub after: String,
}

/// What a README keeps from one export to the next. An opened export carries it beside its
/// content, in the field [`FIELD`]; the manifest holds the language only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub language: String,
    pub around: Around,
}

/// What an opened export carries of its README: no text when it had no README.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub language: String,
    #[serde(flatten)]
    pub around: Option<Around>,
}

pub const FIELD: &str = "readme";

/// What the content of an import carries of its README, held to what a file gives: written
/// between the two texts, the block must be found again.
pub fn carried(content: &str) -> Checked<Option<Carried>> {
    #[derive(Deserialize)]
    struct Content {
        readme: Option<Carried>,
    }
    let Content { readme } = serde_json::from_str(content)?;
    if let Some(found) = readme.as_ref().and_then(|readme| readme.around.as_ref()) {
        let again = around(&format!("{}{BEGIN}\n{END}\n{}", found.before, found.after));
        match again {
            Ok(again) => ensure!(again == *found, "{FILE}: {}", Unclear::Markers),
            Err(unclear) => bail!("{FILE}: {unclear}"),
        }
    }
    Ok(readme)
}

/// The text people wrote in the README at `path`. Without a marker all of it is theirs; in
/// doubt the export is refused, rather than a part of it lost.
pub fn read(path: &str, bytes: &[u8]) -> Checked<Around> {
    let Ok(readme) = std::str::from_utf8(bytes) else {
        bail!("'{path}' is not UTF-8 text");
    };
    match around(readme) {
        Ok(around) => Ok(around),
        Err(Unclear::Absent) => {
            let mut before = readme.to_string();
            if !before.is_empty() && !before.ends_with('\n') {
                before.push('\n');
            }
            ensure!(before.len() <= MAX_AROUND, "'{path}': {}", Unclear::TooLong);
            Ok(Around {
                before,
                after: String::new(),
            })
        }
        Err(unclear) => bail!("'{path}': {unclear}"),
    }
}

/// Why the block cannot be found without a doubt: nothing is then rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unclear {
    /// No marker at all.
    Absent,
    /// One without the other, twice the same, or the end first.
    Markers,
    TooLong,
}

impl std::fmt::Display for Unclear {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Absent => write!(out, "the lines {BEGIN} and {END} are missing"),
            Self::Markers => write!(
                out,
                "the lines {BEGIN} and {END} must each be there once, in this order"
            ),
            Self::TooLong => write!(out, "the text around the Kronn block exceeds 64 KiB"),
        }
    }
}

/// The text around the block of `readme`.
pub fn around(readme: &str) -> Result<Around, Unclear> {
    let (mut begins, mut ends) = (Vec::new(), Vec::new());
    let mut at = 0;
    for line in readme.split_inclusive('\n') {
        match line.trim_end_matches(['\n', '\r']) {
            BEGIN => begins.push(at),
            END => ends.push(at + line.len()),
            _ => {}
        }
        at += line.len();
    }
    match (&begins[..], &ends[..]) {
        ([], []) => Err(Unclear::Absent),
        ([begin], [end]) if begin < end => {
            let found = Around {
                before: readme[..*begin].into(),
                after: readme[*end..].into(),
            };
            match found.before.len() + found.after.len() > MAX_AROUND {
                true => Err(Unclear::TooLong),
                false => Ok(found),
            }
        }
        _ => Err(Unclear::Markers),
    }
}

/// What the README `text` keeps: the text around its block, and the language of the block.
pub fn kept(text: &str) -> Result<Kept, Unclear> {
    let around = around(text)?;
    let block = &text[around.before.len()..text.len() - around.after.len()];
    // No text of the export starts a line with `#`: only Kronn writes this title.
    let written = |words: &&str| {
        let title = format!("## {}", self::words(words).import);
        block.lines().any(|line| line == title)
    };
    Ok(Kept {
        language: ["fr", "es", "zh"]
            .into_iter()
            .find(|language| written(language))
            .unwrap_or("en")
            .into(),
        around,
    })
}

/// The whole file, for the export `bundle` whose object is in `field`.
pub fn write(field: &str, bundle: &Value, language: &str, around: &Around) -> String {
    let block = block(field, bundle, language);
    format!("{}{BEGIN}\n{block}{END}\n{}", around.before, around.after)
}

/// A language Kronn writes READMEs in, English for any other.
pub fn language(asked: &str) -> &'static str {
    ["fr", "es", "zh"]
        .into_iter()
        .find(|known| *known == asked)
        .unwrap_or("en")
}

struct Words {
    contents: &'static str,
    page: &'static str,
    workflow: &'static str,
    prompt: &'static str,
    api: &'static str,
    exec: &'static str,
    skill: &'static str,
    how: &'static str,
    failure: &'static str,
    approve: &'static str,
    adapt: &'static str,
    settings: &'static str,
    required: &'static str,
    default: &'static str,
    data: &'static str,
    snapshot: &'static str,
    series: &'static str,
    collection: &'static str,
    points: &'static str,
    days: &'static str,
    fields: &'static str,
    filled: &'static str,
    unfilled: &'static str,
    values: &'static str,
    by_key: &'static str,
    repository: &'static str,
    repository_hint: &'static str,
    connections: &'static str,
    only_here: &'static str,
    only_here_hint: &'static str,
    import: &'static str,
    import_hint: &'static str,
    manual: &'static str,
    watch: &'static str,
    tracker: &'static str,
    cron: &'static str,
    minute: &'static str,
    minutes: &'static str,
    hourly: &'static str,
    at: &'static str,
    and: &'static str,
    each_between: &'static str,
    between: &'static str,
    every_day: &'static str,
    weekdays: &'static str,
    weekend: &'static str,
    days_of_week: [&'static str; 7],
    colon: &'static str,
}

const EN: Words = Words {
    contents: "Contents",
    page: "Page",
    workflow: "Workflow",
    prompt: "Quick Prompt",
    api: "Quick API",
    exec: "Quick Exec",
    skill: "Skill",
    how: "How it works",
    failure: "If a step fails",
    approve: "code to approve",
    adapt: "values to adapt",
    settings: "Settings",
    required: "required",
    default: "default",
    data: "Data it expects",
    snapshot: "one value, replaced each time",
    series: "values over time",
    collection: "a list of records",
    points: "{} points kept",
    days: "{} days kept",
    fields: "fields",
    filled: "filled by",
    unfilled: "by the page itself, an agent or you: no workflow here does",
    values: "with its values",
    by_key: "a map, by key",
    repository: "Files the repository must hold",
    repository_hint: "These files stay in the repository of the project: they are not in this folder.",
    connections: "Connections",
    only_here: "Only in Kronn",
    only_here_hint: "`page/index.html` opens in a browser without Kronn. These files of the library are named in a way the export could not follow: they show in Kronn only.",
    import: "Import",
    import_hint: "In Kronn, open the import of the page that lists this kind of object, then choose this folder or its zip. Workflows arrive turned off, and Kronn shows the code to approve before anything runs.",
    manual: "started by hand",
    watch: "when a watched source changes",
    tracker: "when a ticket matches",
    cron: "on the schedule {}",
    minute: "every minute",
    minutes: "every {} minutes",
    hourly: "every hour at :{}",
    at: "at {}",
    and: " and ",
    each_between: "{}, from {} to {}",
    between: "at :{}, from {} to {}",
    every_day: "every day",
    weekdays: "weekdays",
    weekend: "weekends",
    days_of_week: ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
    colon: ": ",
};

const FR: Words = Words {
    contents: "Contenu",
    page: "Page",
    workflow: "Workflow",
    prompt: "Quick Prompt",
    api: "Quick API",
    exec: "Quick Exec",
    skill: "Skill",
    how: "Fonctionnement",
    failure: "Si une étape échoue",
    approve: "code à approuver",
    adapt: "valeurs à adapter",
    settings: "Réglages",
    required: "obligatoire",
    default: "par défaut",
    data: "Données attendues",
    snapshot: "une valeur, remplacée à chaque fois",
    series: "des valeurs dans le temps",
    collection: "une liste d’enregistrements",
    points: "{} points gardés",
    days: "{} jours gardés",
    fields: "champs",
    filled: "rempli par",
    unfilled: "par la page elle-même, un agent ou vous : aucun workflow d’ici ne le fait",
    values: "avec ses valeurs",
    by_key: "une table, par clé",
    repository: "Fichiers attendus dans le dépôt",
    repository_hint: "Ces fichiers restent dans le dépôt du projet : ils ne sont pas dans ce dossier.",
    connections: "Connexions",
    only_here: "Seulement dans Kronn",
    only_here_hint: "`page/index.html` s’ouvre dans un navigateur sans Kronn. Ces fichiers de la bibliothèque sont nommés d’une façon que l’export n’a pas pu suivre : ils ne s’affichent que dans Kronn.",
    import: "Importer",
    import_hint: "Dans Kronn, ouvrez l’import de la page qui liste ce type d’objet, puis choisissez ce dossier ou son zip. Les workflows arrivent désactivés, et Kronn montre le code à approuver avant toute exécution.",
    manual: "lancé à la main",
    watch: "quand une source surveillée change",
    tracker: "quand un ticket correspond",
    cron: "selon la planification {}",
    minute: "toutes les minutes",
    minutes: "toutes les {} minutes",
    hourly: "toutes les heures à :{}",
    at: "à {}",
    and: " et ",
    each_between: "{}, de {} à {}",
    between: "à :{}, de {} à {}",
    every_day: "tous les jours",
    weekdays: "en semaine",
    weekend: "le week-end",
    days_of_week: ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"],
    colon: " : ",
};

const ES: Words = Words {
    contents: "Contenido",
    page: "Página",
    workflow: "Workflow",
    prompt: "Quick Prompt",
    api: "Quick API",
    exec: "Quick Exec",
    skill: "Skill",
    how: "Funcionamiento",
    failure: "Si falla un paso",
    approve: "código por aprobar",
    adapt: "valores por adaptar",
    settings: "Ajustes",
    required: "obligatorio",
    default: "por defecto",
    data: "Datos esperados",
    snapshot: "un valor, reemplazado cada vez",
    series: "valores a lo largo del tiempo",
    collection: "una lista de registros",
    points: "{} puntos conservados",
    days: "{} días conservados",
    fields: "campos",
    filled: "rellenado por",
    unfilled: "por la propia página, un agente o usted: ningún workflow de aquí lo hace",
    values: "con sus valores",
    by_key: "una tabla, por clave",
    repository: "Archivos que debe tener el repositorio",
    repository_hint: "Estos archivos siguen en el repositorio del proyecto: no están en esta carpeta.",
    connections: "Conexiones",
    only_here: "Solo en Kronn",
    only_here_hint: "`page/index.html` se abre en un navegador sin Kronn. Estos archivos de la biblioteca están nombrados de una forma que la exportación no pudo seguir: solo se ven en Kronn.",
    import: "Importar",
    import_hint: "En Kronn, abra la importación de la página que lista este tipo de objeto y elija esta carpeta o su zip. Los workflows llegan desactivados, y Kronn muestra el código que hay que aprobar antes de ejecutar nada.",
    manual: "iniciado a mano",
    watch: "cuando cambia una fuente vigilada",
    tracker: "cuando un ticket coincide",
    cron: "según la planificación {}",
    minute: "cada minuto",
    minutes: "cada {} minutos",
    hourly: "cada hora en :{}",
    at: "a las {}",
    and: " y ",
    each_between: "{}, de {} a {}",
    between: "en :{}, de {} a {}",
    every_day: "todos los días",
    weekdays: "de lunes a viernes",
    weekend: "los fines de semana",
    days_of_week: ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"],
    colon: ": ",
};

const ZH: Words = Words {
    contents: "内容",
    page: "页面",
    workflow: "工作流",
    prompt: "Quick Prompt",
    api: "Quick API",
    exec: "Quick Exec",
    skill: "技能",
    how: "工作方式",
    failure: "步骤失败时",
    approve: "代码需批准",
    adapt: "值需调整",
    settings: "设置",
    required: "必填",
    default: "默认值",
    data: "所需数据",
    snapshot: "单个值，每次替换",
    series: "随时间变化的值",
    collection: "记录列表",
    points: "保留 {} 个数据点",
    days: "保留 {} 天",
    fields: "字段",
    filled: "写入者",
    unfilled: "由页面本身、代理或您写入：此处没有工作流写入",
    values: "包含其值",
    by_key: "按键的映射",
    repository: "仓库中必须存在的文件",
    repository_hint: "这些文件保留在项目仓库中，不在此文件夹内。",
    connections: "连接",
    only_here: "仅在 Kronn 中可用",
    only_here_hint: "`page/index.html` 无需 Kronn 即可在浏览器中打开。导出无法处理这些资源库文件的引用方式，因此它们只在 Kronn 中显示。",
    import: "导入",
    import_hint: "在 Kronn 中，打开列出此类对象的页面的导入功能，然后选择此文件夹或其 zip。导入的工作流处于停用状态；运行之前，Kronn 会显示需要批准的代码。",
    manual: "手动启动",
    watch: "监视的来源发生变化时",
    tracker: "有匹配的工单时",
    cron: "按计划 {}",
    minute: "每分钟",
    minutes: "每 {} 分钟",
    hourly: "每小时的 :{}",
    at: "{}",
    and: "、",
    each_between: "{}，从 {} 到 {}",
    between: "在 :{}，从 {} 到 {}",
    every_day: "每天",
    weekdays: "工作日",
    weekend: "周末",
    days_of_week: ["星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六"],
    colon: "：",
};

fn words(asked: &str) -> &'static Words {
    match language(asked) {
        "fr" => &FR,
        "es" => &ES,
        "zh" => &ZH,
        _ => &EN,
    }
}

fn filled(template: &str, values: &[&str]) -> String {
    let mut parts = template.split("{}");
    let mut out = parts.next().unwrap_or_default().to_string();
    for (at, part) in parts.enumerate() {
        out.push_str(values.get(at).copied().unwrap_or_default());
        out.push_str(part);
    }
    out
}

/// A text of the export on one line, where it can be neither a marker, HTML nor Markdown.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for (at, word) in text.split_whitespace().enumerate() {
        if at > 0 {
            out.push(' ');
        }
        for character in word.chars().filter(|character| !character.is_control()) {
            match character {
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '&' => out.push_str("&amp;"),
                '\\' | '`' | '*' | '_' | '[' | ']' | '!' | '#' | '|' | '~' => {
                    out.push('\\');
                    out.push(character);
                }
                _ => out.push(character),
            }
        }
    }
    out
}

fn code(text: &str) -> String {
    match text.is_empty() || text.contains(|c: char| c == '`' || c.is_control()) {
        true => plain(text),
        false => format!("`{text}`"),
    }
}

fn text<'a>(value: &'a Value, fields: &[&str]) -> &'a str {
    fields
        .iter()
        .filter_map(|field| value[*field].as_str())
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default()
}

fn list<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value[field].as_array().map_or(&[], Vec::as_slice)
}

fn name(value: &Value) -> String {
    plain(text(value, &["title", "name", "slug", "id"]))
}

/// The object of the export, then the ones it brings with it.
fn all<'a>(field: &str, of: &str, bundle: &'a Value) -> Vec<&'a Value> {
    let own = (field == of).then(|| &bundle[field]);
    own.into_iter()
        .chain(list(bundle, &format!("referenced_{of}s")))
        // The name the export of a workflow gives its Artifacts.
        .chain(match of {
            "artifact" => list(bundle, "referenced_pages"),
            _ => &[],
        })
        .collect()
}

fn steps(workflow: &Value) -> impl Iterator<Item = &Value> {
    list(workflow, "steps")
        .iter()
        .chain(list(workflow, "on_failure"))
}

fn block(field: &str, bundle: &Value, asked: &str) -> String {
    let words = words(asked);
    let colon = words.colon;
    let root = &bundle[field];
    let mut out = format!("# {}\n", name(root));
    let about = text(root, &["description"]);
    if !about.is_empty() {
        let _ = write!(out, "\n{}\n", plain(about));
    }
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            let _ = write!(out, "\n## {title}\n\n{}\n", lines.join("\n"));
        }
    };

    let workflows = all(field, "workflow", bundle);
    let pages = all(field, "artifact", bundle);
    let mut contents = Vec::new();
    for page in &pages {
        contents.push(format!("- {}{colon}**{}**", words.page, name(page)));
    }
    for workflow in &workflows {
        let when = trigger(&workflow["trigger"], words);
        contents.push(format!(
            "- {}{colon}**{}**, {when}",
            words.workflow,
            name(workflow)
        ));
    }
    for (of, word) in [
        ("quick_prompt", words.prompt),
        ("quick_api", words.api),
        ("quick_exec", words.exec),
        ("skill", words.skill),
    ] {
        for object in all(field, of, bundle) {
            let about = text(object, &["description"]);
            let about = match about.is_empty() {
                true => String::new(),
                false => format!("{colon}{}", plain(about)),
            };
            contents.push(format!("- {word}{colon}**{}**{about}", name(object)));
        }
    }
    section(words.contents, contents);

    let mut how = Vec::new();
    for workflow in &workflows {
        if !how.is_empty() {
            how.push(String::new());
        }
        how.push(format!("### {}\n", name(workflow)));
        for (title, field) in [(None, "steps"), (Some(words.failure), "on_failure")] {
            let steps = list(workflow, field);
            if let Some(title) = title.filter(|_| !steps.is_empty()) {
                how.push(format!("\n{title}{}\n", colon.trim_end()));
            }
            for (at, step) in steps.iter().enumerate() {
                let about = text(step, &["description"]);
                let about = match about.is_empty() {
                    true => String::new(),
                    false => format!("{colon}{}", plain(about)),
                };
                let todo = match step["step_type"]["type"].as_str() {
                    Some("Exec") => format!(" ({})", words.approve),
                    Some("JsonData") => format!(" ({})", words.adapt),
                    _ => String::new(),
                };
                how.push(format!("{}. **{}**{todo}{about}", at + 1, name(step)));
            }
        }
    }
    section(words.how, how);

    let mut settings = Vec::new();
    for workflow in &workflows {
        for variable in list(workflow, "variables") {
            let mut line = format!("- {}", code(text(variable, &["name"])));
            let about = text(variable, &["description", "label"]);
            if !about.is_empty() {
                let _ = write!(line, "{colon}{}", plain(about));
            }
            if variable["required"] != false {
                let _ = write!(line, " ({})", words.required);
            }
            let default = text(&variable["control"], &["default_value"]);
            if !default.is_empty() {
                let _ = write!(line, " ({} {})", words.default, code(default));
            }
            settings.push(line);
        }
    }
    section(words.settings, settings);

    let mut data = Vec::new();
    for page in &pages {
        for dataset in list(page, "datasets") {
            data.push(expected(page, dataset, &workflows, words));
        }
    }
    section(words.data, data);

    let mut pinned = BTreeSet::new();
    let mut skills = BTreeSet::new();
    for owner in workflows
        .iter()
        .flat_map(|workflow| steps(workflow))
        .chain(all(field, "quick_prompt", bundle))
    {
        let ids = list(owner, "skill_ids").iter().filter_map(Value::as_str);
        skills.extend(ids.filter_map(|id| id.strip_prefix("ref:skill:")));
    }
    let mut plugins = BTreeSet::new();
    // By plugin, the names the export gives its connections (`mcp-github/main`).
    let mut named = BTreeSet::new();
    for step in workflows.iter().flat_map(|workflow| steps(workflow)) {
        for file in list(step, "exec_script_files") {
            pinned.insert((text(file, &["path"]), text(file, &["sha256"])));
        }
        plugins.insert(text(step, &["api_plugin_slug"]));
    }
    for workflow in &workflows {
        plugins.insert(text(&workflow["trigger"], &["api_plugin_slug"]));
    }
    for api in all(field, "quick_api", bundle) {
        plugins.insert(text(api, &["api_plugin_slug"]));
    }
    for (id, plugin) in bundle["connection_plugins"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let plugin = plugin.as_str().unwrap_or_default();
        match id.strip_prefix(plugin).and_then(|id| id.strip_prefix('/')) {
            Some(name) => named.insert((plugin, name)),
            None => plugins.insert(plugin),
        };
    }
    model_connections(bundle, &mut named);
    plugins.retain(|plugin| !plugin.is_empty() && !named.iter().any(|(of, _)| of == plugin));
    if !pinned.is_empty() || !skills.is_empty() {
        let mut lines = vec![format!("{}\n", words.repository_hint)];
        lines.extend(pinned.into_iter().map(|(path, sha256)| {
            let hash = match sha256.is_empty() {
                true => String::new(),
                false => format!(" (sha256 {})", code(sha256)),
            };
            format!("- {}{hash}", code(path))
        }));
        let folder = |slug: &str| format!("- {}", code(&format!(".agents/skills/{slug}")));
        lines.extend(skills.into_iter().map(folder));
        section(words.repository, lines);
    }
    section(
        words.connections,
        plugins
            .into_iter()
            .map(|slug| format!("- {}", code(slug)))
            .chain(
                named
                    .into_iter()
                    .map(|(of, name)| format!("- {}{colon}{}", code(of), plain(name))),
            )
            .collect(),
    );
    let here: Vec<String> = list(bundle, super::page_outside::ONLY_HERE)
        .iter()
        .map(|one| {
            format!(
                "- {}{colon}{} ({})",
                plain(text(one, &["page"])),
                code(text(one, &["file"])),
                code(text(one, &["id"]))
            )
        })
        .collect();
    if !here.is_empty() {
        let mut lines = vec![words.only_here_hint.to_string(), String::new()];
        lines.extend(here);
        section(words.only_here, lines);
    }
    section(words.import, vec![words.import_hint.to_string()]);
    out
}

/// The model connections `value` names, wherever it does.
fn model_connections<'a>(value: &'a Value, found: &mut BTreeSet<(&'a str, &'a str)>) {
    match value {
        Value::Array(list) => list
            .iter()
            .for_each(|value| model_connections(value, found)),
        Value::Object(fields) => {
            for (field, value) in fields {
                let id = value.as_str().filter(|_| field == "connection_id");
                match id.and_then(|id| id.split_once('/')) {
                    Some(("model", name)) => {
                        found.insert(("model", name));
                    }
                    _ => model_connections(value, found),
                }
            }
        }
        _ => {}
    }
}

fn expected(page: &Value, dataset: &Value, workflows: &[&Value], words: &Words) -> String {
    let own = text(dataset, &["name"]);
    let kind = match dataset["kind"].as_str() {
        Some("time_series") => words.series,
        Some("collection") => words.collection,
        _ => words.snapshot,
    };
    let mut line = format!("- {}{}{kind}", code(own), words.colon);
    if dataset["kind"] == "time_series" {
        for (field, kept) in [("max_points", words.points), ("max_age_days", words.days)] {
            if let Some(number) = dataset[field].as_u64() {
                let _ = write!(line, ", {}", filled(kept, &[&number.to_string()]));
            }
        }
    }
    let schema = &dataset["schema"];
    let map = &schema["additionalProperties"];
    if map.is_object() {
        let _ = write!(line, ", {}", words.by_key);
    }
    let fields = [
        &schema["properties"],
        &schema["items"]["properties"],
        &map["properties"],
    ]
    .into_iter()
    .find_map(Value::as_object);
    if let Some(fields) = fields.filter(|fields| !fields.is_empty()) {
        let fields: Vec<String> = fields.keys().map(|field| code(field)).collect();
        let _ = write!(line, ", {} {}", words.fields, fields.join(", "));
    }
    let has_points = !list(dataset, "points").is_empty();
    if dataset["has_current"] == true || has_points {
        let _ = write!(line, ", {}", words.values);
    }
    let by: Vec<String> = fillers(page, own, workflows)
        .map(|(workflow, step)| {
            format!("**{}** ({})", name(workflow), plain(text(step, &["name"])))
        })
        .collect();
    let _ = match by.is_empty() {
        true => write!(line, ", {}", words.unfilled),
        false => write!(line, ", {} {}", words.filled, by.join(", ")),
    };
    line
}

/// The steps that write into the dataset `own` of `page`, each with its workflow.
fn fillers<'a>(
    page: &'a Value,
    own: &'a str,
    workflows: &'a [&'a Value],
) -> impl Iterator<Item = (&'a Value, &'a Value)> {
    workflows.iter().flat_map(move |workflow| {
        steps(workflow)
            .filter(move |step| fills(step, page, own))
            .map(move |step| (*workflow, step))
    })
}

/// The workflow and the step of `bundle` that fill the dataset `own` of `page`.
pub fn filled_by(bundle: &Value, page: &Value, own: &str) -> Vec<crate::models::DataFiller> {
    let field = match bundle["workflow"].is_object() {
        true => "workflow",
        false => "artifact",
    };
    fillers(page, own, &all(field, "workflow", bundle))
        .map(|(workflow, step)| crate::models::DataFiller {
            workflow: text(workflow, &["name"]).to_owned(),
            step: text(step, &["name"]).to_owned(),
        })
        .collect()
}

/// Whether `step` publishes into the dataset `own` of `page`.
fn fills(step: &Value, page: &Value, own: &str) -> bool {
    let publish = &step["page_publish"];
    !text(publish, &["page_id"]).is_empty()
        && [&page["id"], &page["slug"]].contains(&&publish["page_id"])
        && list(publish, "writes")
            .iter()
            .any(|write| write["dataset"] == own)
}

fn trigger(trigger: &Value, words: &Words) -> String {
    match trigger["type"].as_str() {
        Some("Cron") => {
            let schedule = text(trigger, &["schedule"]);
            let when =
                cron(schedule, words).unwrap_or_else(|| filled(words.cron, &[&code(schedule)]));
            match text(trigger, &["timezone"]) {
                "" => when,
                zone => format!("{when} ({})", plain(zone)),
            }
        }
        Some("Watch") => words.watch.into(),
        Some("Tracker") => words.tracker.into(),
        _ => words.manual.into(),
    }
}

/// The common schedules in words. Any other is shown as it is written, never guessed.
fn cron(schedule: &str, words: &Words) -> Option<String> {
    let fields: Vec<&str> = schedule.split_whitespace().collect();
    let [minute, hour, "*", "*", day] = fields[..] else {
        return None;
    };
    let number = |text: &str, most: u32| {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse::<u32>().ok().filter(|n| digits && *n <= most)
    };
    let hours = hour
        .split_once('-')
        .map(|(from, to)| Some((number(from, 23)?, number(to, 23)?)));
    let step = match minute {
        "*" => Some(1),
        _ => minute
            .strip_prefix("*/")
            .and_then(|step| number(step, 59))
            // Any other restarts at each hour: « every 7 minutes » would be false.
            .filter(|step| *step > 0 && 60 % step == 0),
    };
    let time = match (step, number(minute, 59)) {
        (Some(step), _) => {
            let every = match step {
                1 => words.minute.to_string(),
                step => filled(words.minutes, &[&step.to_string()]),
            };
            match hours {
                _ if hour == "*" => every,
                Some(Some((from, to))) if from <= to => {
                    let (from, to) = (format!("{from}:00"), format!("{to}:{:02}", 60 - step));
                    filled(words.each_between, &[&every, &from, &to])
                }
                _ => return None,
            }
        }
        (None, Some(minute)) => match hours {
            _ if hour == "*" => filled(words.hourly, &[&format!("{minute:02}")]),
            Some(Some((from, to))) if from <= to => {
                let (from, to) = (format!("{from}:{minute:02}"), format!("{to}:{minute:02}"));
                filled(words.between, &[&format!("{minute:02}"), &from, &to])
            }
            Some(_) => return None,
            None => {
                let times = hour
                    .split(',')
                    .map(|hour| Some(format!("{}:{minute:02}", number(hour, 23)?)))
                    .collect::<Option<Vec<_>>>()?;
                filled(words.at, &[&joined(&times, words)])
            }
        },
        (None, None) => return None,
    };
    let mut days = BTreeSet::new();
    for part in day.split(',').filter(|_| day != "*") {
        let (from, to) = part.split_once('-').unwrap_or((part, part));
        let (from, to) = (number(from, 7)?, number(to, 7)?);
        if from > to {
            return None;
        }
        days.extend((from..=to).map(|day| day % 7));
    }
    let days: Vec<u32> = days.into_iter().collect();
    let days = match days[..] {
        _ if day == "*" => words.every_day.to_string(),
        [0, 1, 2, 3, 4, 5, 6] => words.every_day.to_string(),
        [1, 2, 3, 4, 5] => words.weekdays.to_string(),
        [0, 6] => words.weekend.to_string(),
        _ => {
            let names = days.iter().map(|day| words.days_of_week[*day as usize]);
            joined(&names.map(String::from).collect::<Vec<_>>(), words)
        }
    };
    Some(format!("{days}, {time}"))
}

fn joined(items: &[String], words: &Words) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first @ .., last] => format!("{}{}{last}", first.join(", "), words.and),
    }
}

#[cfg(test)]
#[path = "bundle_readme_test.rs"]
mod tests;
