//! KT-2202 — the connections of an export, named by plugin and name (`mcp-github/main`,
//! `model/Team gateway`) instead of the id they have on one Kronn. The name an object first
//! gave a connection is kept with it: its later exports give the same one, and importing it
//! again finds the connection chosen before. An unknown name is a connection to bind, like
//! a foreign id (`core/connection_import.rs`).

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;

use crate::models::{ConnectionImportNote, QuickApi, QuickPrompt};

/// The fields an export holds the objects that name connections in.
const KINDS: [(&str, &str); 3] = [
    ("workflow", "referenced_workflows"),
    ("quick_prompt", "referenced_quick_prompts"),
    ("quick_api", "referenced_quick_apis"),
];
const MODEL: &str = "model";
/// For a connection that is gone and that no export named.
const MISSING: &str = "connection/missing";

/// Whether `id` is a name an export gave, not an id.
pub fn is_name(id: &str) -> bool {
    id.contains('/')
}

/// The name in `id`, without the plugin it is for (`None`: a model connection).
pub fn own_name<'a>(id: &'a str, plugin: Option<&str>) -> Option<&'a str> {
    id.strip_prefix(plugin.unwrap_or(MODEL))?.strip_prefix('/')
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Of {
    Plugin,
    Model,
}

/// One place of an object that names a connection.
struct Place {
    /// Where it is in this document: the file and the copy written from it agree.
    at: String,
    /// Which one it is, whatever moves or is renamed around it: what is kept is kept by it.
    key: String,
}

/// The lists of a workflow that hold steps.
const STEPS: [&str; 2] = ["steps", "on_failure"];

/// Which step of its list: its id, or its name before it had one.
fn step_key(list: &str, step: &Value) -> String {
    let id = step["id"].as_str().or_else(|| step["name"].as_str());
    format!("{list}/{}", id.unwrap_or_default())
}

/// Every connection id of the exported object `value`, with where it is. The places are
/// those `connection_import` reads on the typed objects; a test holds the two together.
fn each(kind: &str, value: &mut Value, visit: &mut dyn FnMut(Of, &Place, &mut String)) {
    let mut at = |place: &str, step: Option<(&str, &str)>, of: Of, value: Option<&mut Value>| {
        if let Some(Value::String(id)) = value {
            if !id.trim().is_empty() {
                let within = |prefix: &str| format!("{prefix}/{place}");
                let place = Place {
                    at: step.map_or_else(|| place.to_string(), |(at, _)| within(at)),
                    key: step.map_or_else(|| place.to_string(), |(_, key)| within(key)),
                };
                visit(of, &place, id);
            }
        }
    };
    match kind {
        "quick_api" => at("api", None, Of::Plugin, value.get_mut("api_config_id")),
        "quick_prompt" => {
            at("own", None, Of::Model, value.get_mut("connection_id"));
            let settings = value.pointer_mut("/agent_settings/connection_id");
            at("settings", None, Of::Model, settings);
        }
        _ => {
            let trigger = value.pointer_mut("/trigger/api_config_id");
            at("trigger", None, Of::Plugin, trigger);
            for list in STEPS {
                let steps = value.get_mut(list).and_then(Value::as_array_mut);
                for (index, step) in steps.into_iter().flatten().enumerate() {
                    let (here, key) = (format!("{list}/{index}"), step_key(list, step));
                    let here = Some((here.as_str(), key.as_str()));
                    at("api", here, Of::Plugin, step.get_mut("api_config_id"));
                    let configs = step.get_mut("mcp_config_ids").and_then(Value::as_array_mut);
                    for id in configs.into_iter().flatten() {
                        at("mcp", here, Of::Plugin, Some(id));
                    }
                    for place in [
                        "agent_settings/connection_id",
                        "decide/connection_id",
                        "shadow_merge/agent/connection_id",
                    ] {
                        let id = step.pointer_mut(&format!("/{place}"));
                        at(place, here, Of::Model, id);
                    }
                    let shadows = step.get_mut("shadows").and_then(Value::as_array_mut);
                    for shadow in shadows.into_iter().flatten() {
                        let place = format!("shadow/{}", shadow["id"].as_str().unwrap_or_default());
                        let id = shadow.pointer_mut("/agent/connection_id");
                        at(&place, here, Of::Model, id);
                    }
                }
            }
        }
    }
}

/// The objects of `bundle` that may name a connection, with their kind.
fn objects(bundle: &mut Value) -> Vec<(&'static str, &mut Value)> {
    let Some(envelope) = bundle.as_object_mut() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (field, value) in envelope.iter_mut() {
        for (kind, list) in KINDS {
            if field == kind {
                found.push((kind, &mut *value));
                break;
            } else if field == list {
                let items = value.as_array_mut().into_iter().flatten();
                found.extend(items.map(|item| (kind, item)));
                break;
            }
        }
    }
    found
}

fn id_of(object: &Value) -> String {
    object["id"].as_str().unwrap_or_default().to_string()
}

/// What an object calls the connection it uses at one place. No connection: the name is
/// still to bind there, and the one chosen for it later takes it.
#[derive(Clone)]
struct Called {
    place: String,
    name: String,
    connection: String,
}

/// The names bound to a connection here, then those still to bind.
type Given = (Vec<Called>, Vec<Called>);

fn recorded(conn: &Connection, kind: &str, id: &str) -> Result<Vec<Called>> {
    let mut statement = conn.prepare_cached(
        "SELECT place, reference, connection_id FROM export_connections
          WHERE kind = ?1 AND target_id = ?2 COLLATE NOCASE ORDER BY id",
    )?;
    let rows = statement.query_map([kind, id], |row| {
        Ok(Called {
            place: row.get(0)?,
            name: row.get(1)?,
            connection: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The plugins of an Agent step are a list: two names there may be one connection here.
fn is_list(place: &str) -> bool {
    place.ends_with("/mcp")
}

fn forget(conn: &Connection, kind: &str, id: &str, place: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM export_connections WHERE kind = ?1 AND target_id = ?2 AND place = ?3",
        params![kind, id, place],
    )?;
    Ok(())
}

fn record(conn: &Connection, kind: &str, id: &str, called: &Called) -> Result<()> {
    if !is_list(&called.place) {
        forget(conn, kind, id, &called.place)?;
    }
    conn.execute(
        "INSERT INTO export_connections (kind, target_id, place, reference, connection_id)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (kind, target_id, place, reference) DO UPDATE SET
             connection_id = excluded.connection_id",
        params![kind, id, called.place, called.name, called.connection],
    )?;
    Ok(())
}

/// The connections of this Kronn, read once for all the objects to name.
pub struct Names<'c> {
    conn: &'c Connection,
    /// Id to the name an export gives one it never named.
    locals: std::cell::OnceCell<BTreeMap<(Of, String), String>>,
}

impl<'c> Names<'c> {
    pub fn new(conn: &'c Connection) -> Self {
        Self {
            conn,
            locals: std::cell::OnceCell::new(),
        }
    }

    fn locals(&self) -> Result<&BTreeMap<(Of, String), String>> {
        if let Some(locals) = self.locals.get() {
            return Ok(locals);
        }
        let conn = self.conn;
        let servers = super::connection_import::plugin_names(conn)?;
        let plugins = crate::db::mcps::list_configs(conn)?.into_iter();
        let models = crate::db::external_api_connections::list(conn)?.into_iter();
        let named = plugins
            .map(|config| (Of::Plugin, config.server_id, config.label, config.id))
            .chain(models.map(|m| (Of::Model, MODEL.to_string(), m.display_name, m.id)));
        let mut names = BTreeMap::new();
        for (of, family, label, id) in named {
            // As the import shows one without a name.
            let label = match label.trim() {
                "" => servers.get(&family).unwrap_or(&family),
                label => label,
            };
            names.insert((of, id), format!("{family}/{label}"));
        }
        Ok(self.locals.get_or_init(|| names))
    }

    /// The object `item` (`kind`) as a file carries it. Nothing is remembered: what a name
    /// becomes is settled when the file is written ([`remember`]). `None`: nothing to name.
    pub fn portable<T>(&self, kind: &'static str, item: &T) -> Result<Option<T>>
    where
        T: serde::Serialize + serde::de::DeserializeOwned,
    {
        let before = serde_json::to_value(item)?;
        let mut bundle = serde_json::json!({ kind: before });
        name_with(self, &mut bundle, false)?;
        let after = bundle[kind].take();
        if after == serde_json::to_value(item)? {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(after)?))
    }
}

/// Settles the names the object `item` (`kind`) gives its connections, before a file says them.
pub fn remember(conn: &Connection, kind: &'static str, item: &impl serde::Serialize) -> Result<()> {
    name(conn, &mut serde_json::json!({ kind: item }))
}

/// Names each connection of the export `bundle`, whose objects still have their ids here.
/// Two connections never get one name, one connection gives back each name it stands for,
/// and one that is gone keeps the name it had.
pub fn name(conn: &Connection, bundle: &mut Value) -> Result<()> {
    name_with(&Names::new(conn), bundle, true)
}

fn name_with(names: &Names<'_>, bundle: &mut Value, keep: bool) -> Result<()> {
    let conn = names.conn;
    // Who has each name, those already given first.
    let mut owners: BTreeMap<String, String> = BTreeMap::new();
    let mut given: BTreeMap<(&str, String), Given> = BTreeMap::new();
    for (kind, object) in objects(bundle) {
        let id = id_of(object);
        let (mut own, pending): (Vec<_>, Vec<_>) = recorded(conn, kind, &id)?
            .into_iter()
            .partition(|called| !called.connection.is_empty());
        own.retain(|called| {
            let owner = owners.entry(called.name.clone());
            *owner.or_insert_with(|| called.connection.clone()) == called.connection
        });
        given.insert((kind, id), (own, pending));
    }
    let mut renamed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (kind, object) in objects(bundle) {
        let id = id_of(object);
        let (own, pending) = given.entry((kind, id.clone())).or_default();
        spread(object, own, &mut renamed);
        // A prompt is stored without the connection it still has to be given.
        let missing = pending.iter().find(|called| called.place == "own");
        if let Some(called) = missing.filter(|_| object["connection_id"].is_null()) {
            object["connection_id"] = called.name.clone().into();
        }
        let mut used = false;
        each(kind, object, &mut |_, place, id| {
            used |= !is_name(id);
            pending.retain(|called| called.place != place.key || called.name != *id);
        });
        if !used {
            continue;
        }
        let locals = names.locals()?;
        let here = keep && crate::db::export_readmes::exists(conn, kind, &id)?;
        let mut new = Vec::new();
        each(kind, object, &mut |of, place, connection| {
            if is_name(connection) {
                return;
            }
            let local = locals.get(&(of, connection.clone()));
            let same = |called: &&Called| called.connection == *connection;
            let there = own.iter().filter(same).find(|c| c.place == place.key);
            let exact = there.is_some();
            let waiting = pending.iter().position(|called| {
                called.place == place.key
                    && local.is_some_and(|name| family(name) == family(&called.name))
                    && owners.get(&called.name).is_none_or(|o| o == connection)
            });
            let name = match (there, waiting) {
                (Some(called), _) => called.name.clone(),
                (None, Some(index)) => pending.remove(index).name,
                (None, None) => match own.iter().find(same) {
                    Some(called) => called.name.clone(),
                    None => {
                        let base = local.map_or(MISSING, String::as_str);
                        let free = |name: &String| owners.get(name).is_none_or(|o| o == connection);
                        let mut name = base.to_string();
                        for number in 2.. {
                            if free(&name) {
                                break;
                            }
                            name = format!("{base} ({number})");
                        }
                        name
                    }
                },
            };
            owners.insert(name.clone(), connection.clone());
            // One that is gone has no name to remember.
            if local.is_some() && !exact {
                let called = Called {
                    place: place.key.clone(),
                    name: name.clone(),
                    connection: connection.clone(),
                };
                new.push(called.clone());
                own.push(called);
            }
            let names = renamed.entry(connection.clone()).or_default();
            names.insert(name.clone());
            *connection = name;
        });
        for called in new.iter().filter(|_| here) {
            record(conn, kind, &id, called)?;
        }
    }
    rename_plugins(bundle, |id| renamed.get(id).cloned());
    Ok(())
}

/// The plugin a name is for, or [`MODEL`].
fn family(name: &str) -> &str {
    name.split_once('/').map_or(name, |(family, _)| family)
}

/// Gives the plugin list of each step of `object` every name its connections stand for there.
fn spread(object: &mut Value, own: &[Called], renamed: &mut BTreeMap<String, BTreeSet<String>>) {
    for list in STEPS {
        let steps = object.get_mut(list).and_then(Value::as_array_mut);
        for step in steps.into_iter().flatten() {
            let place = format!("{}/mcp", step_key(list, step));
            let Some(Value::Array(ids)) = step.get_mut("mcp_config_ids") else {
                continue;
            };
            for id in std::mem::take(ids) {
                let names: Vec<_> = own
                    .iter()
                    .filter(|called| called.place == place && id == called.connection.as_str())
                    .map(|called| called.name.clone())
                    .collect();
                if names.is_empty() {
                    ids.push(id);
                    continue;
                }
                let connection = id.as_str().unwrap_or_default().to_string();
                renamed.entry(connection).or_default().extend(names.clone());
                ids.extend(names.into_iter().map(Value::String));
            }
            // In the order the file had them.
            ids.sort_by_key(|id| {
                let rank = own
                    .iter()
                    .position(|c| c.place == place && id == c.name.as_str());
                rank.unwrap_or(usize::MAX)
            });
        }
    }
}

/// Puts the keys of `connection_plugins` under their new names.
fn rename_plugins(bundle: &mut Value, names: impl Fn(&str) -> Option<BTreeSet<String>>) {
    let plugins = bundle.get_mut("connection_plugins");
    let Some(plugins) = plugins.and_then(Value::as_object_mut) else {
        return;
    };
    for (id, plugin) in std::mem::take(plugins) {
        for name in names(&id).unwrap_or_else(|| BTreeSet::from([id])) {
            plugins.insert(name, plugin.clone());
        }
    }
}

/// The connection an earlier import chose for a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub connection: String,
    /// The one a step that had it uses now, when someone changed it here since.
    pub now: Option<String>,
}

/// What earlier imports of the objects of `content` into `project_id` chose for the
/// connections it names. A name bound apart, or to a connection that is gone, is left for
/// the importer to settle.
pub fn kept(
    conn: &Connection,
    content: &str,
    project_id: Option<&str>,
) -> Result<BTreeMap<String, Kept>> {
    let Ok(mut bundle) = serde_json::from_str::<Value>(content) else {
        return Ok(BTreeMap::new());
    };
    let key = crate::db::resource_identities::project_key(conn, project_id)?;
    kept_by(conn, &mut bundle, |kind, source| {
        let copies =
            crate::db::resource_identities::import_copies(conn, &key, project_id, [source])?;
        let own = crate::db::export_readmes::project_of(conn, kind, source)?
            .filter(|project| project.as_deref() == project_id)
            .map(|_| source.to_string());
        Ok(copies
            .into_iter()
            .map(|(_, copy)| copy)
            .chain(own)
            .collect())
    })
}

fn kept_by(
    conn: &Connection,
    bundle: &mut Value,
    copies: impl Fn(&str, &str) -> Result<Vec<String>>,
) -> Result<BTreeMap<String, Kept>> {
    let names = Names::new(conn);
    let mut found: BTreeMap<(Of, String), (BTreeSet<String>, Option<String>)> = BTreeMap::new();
    for (kind, object) in objects(bundle) {
        let mut wanted: BTreeMap<(Of, String), Vec<String>> = BTreeMap::new();
        each(kind, object, &mut |of, place, id| {
            if is_name(id) {
                let places = wanted.entry((of, id.clone())).or_default();
                places.push(place.key.clone());
            }
        });
        if wanted.is_empty() {
            continue;
        }
        let locals = names.locals()?;
        for copy in copies(kind, &id_of(object))? {
            let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
            each(
                kind,
                &mut stored(conn, kind, &copy)?,
                &mut |_, place, id| {
                    used.entry(place.key.clone()).or_default().push(id.clone());
                },
            );
            let mut calls = recorded(conn, kind, &copy)?;
            let told: BTreeSet<String> = calls.iter().map(|called| called.place.clone()).collect();
            calls.retain(|called| !called.connection.is_empty());
            // A copy made before files named connections still runs on one of that plugin there.
            // Where it knows a name, another one is another connection.
            for ((of, name), places) in &wanted {
                for place in places.iter().filter(|place| !told.contains(*place)) {
                    let fits = |id: &&String| {
                        let local = locals.get(&(*of, (*id).clone()));
                        local.is_some_and(|local| family(local) == family(name))
                    };
                    let here = used.get(place).into_iter().flatten().filter(fits);
                    if let [only] = here.collect::<Vec<_>>()[..] {
                        calls.push(Called {
                            place: place.clone(),
                            name: name.clone(),
                            connection: only.clone(),
                        });
                    }
                }
            }
            for called in calls {
                for of in [Of::Plugin, Of::Model] {
                    let local = |id: &String| locals.contains_key(&(of, id.clone()));
                    let name = (of, called.name.clone());
                    if !wanted.contains_key(&name) || !local(&called.connection) {
                        continue;
                    }
                    let (ids, now) = found.entry(name).or_default();
                    ids.insert(called.connection.clone());
                    // A plugin taken off a list is a change of the step, not of the connection.
                    let there = used.get(&called.place).filter(|_| !is_list(&called.place));
                    let changed = there
                        .and_then(|ids| ids.first())
                        .filter(|id| **id != called.connection && local(id));
                    *now = now.take().or_else(|| changed.cloned());
                }
            }
        }
    }
    let settled = found.into_iter().filter(|(_, (ids, _))| ids.len() == 1);
    Ok(settled
        .filter_map(|((_, name), (ids, now))| {
            let connection = ids.into_iter().next()?;
            Some((name, Kept { connection, now }))
        })
        .collect())
}

/// The object `id` as it is stored here, nothing when it is not.
fn stored(conn: &Connection, kind: &str, id: &str) -> Result<Value> {
    Ok(match kind {
        "workflow" => serde_json::to_value(crate::db::workflows::get_workflow(conn, id)?)?,
        "quick_api" => serde_json::to_value(crate::db::quick_apis::get_quick_api(conn, id)?)?,
        _ => serde_json::to_value(crate::db::quick_prompts::get_quick_prompt(conn, id)?)?,
    })
}

/// Keeps what the objects of the import `content` call the connections `chosen` for their
/// copies, in the transaction that wrote them. `copies`: the id in the file, the id here.
pub fn keep(
    conn: &Connection,
    content: &str,
    copies: &BTreeMap<String, String>,
    chosen: &super::connection_import::ConnectionRemap,
) -> Result<()> {
    let mut bundle: Value = serde_json::from_str(content)?;
    for (kind, object) in objects(&mut bundle) {
        let mut names = Vec::new();
        let mut lists: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        each(kind, object, &mut |of, place, id| {
            let target = chosen.target(of == Of::Plugin, id).map(str::to_string);
            if is_list(&place.key) {
                let ids = lists.entry(place.at.clone()).or_default();
                ids.insert(target.clone().unwrap_or_else(|| id.clone()));
            }
            if is_name(id) {
                names.push((place.at.clone(), id.clone(), target));
            }
        });
        let Some(copy) = copies.get(&id_of(object)).filter(|_| !names.is_empty()) else {
            continue;
        };
        let mut used = BTreeMap::new();
        each(kind, &mut stored(conn, kind, copy)?, &mut |_, place, id| {
            used.insert((place.at.clone(), id.clone()), place.key.clone());
        });
        // A list the copy took from this file is called as the file does, in its order: what an
        // earlier one said of it is over.
        for (at, ids) in lists {
            let here = used.iter().filter(|((of, _), _)| *of == at);
            let (there, keys): (BTreeSet<_>, BTreeSet<_>) =
                here.map(|((_, id), key)| (id.clone(), key)).unzip();
            if there == ids {
                for key in keys {
                    forget(conn, kind, copy, key)?;
                }
            }
        }
        for (at, name, target) in names {
            // A copy left as it was may use another one.
            let id = target.clone().unwrap_or_else(|| name.clone());
            let there = used.get(&(at.clone(), id)).cloned();
            // A prompt is stored without a connection it cannot use.
            let cleared = (kind == "quick_prompt" && at == "own").then_some(at);
            if let Some(place) = there.or(cleared) {
                let called = Called {
                    place,
                    name,
                    connection: target.unwrap_or_default(),
                };
                record(conn, kind, copy, &called)?;
            }
        }
    }
    Ok(())
}

/// The connections of this Kronn for the object `resource` of a repository, which rewrites
/// `existing` or makes a new one: the one chosen for each name before, else the one of that
/// name. `plugins` says what each name is for.
pub fn for_repository(
    conn: &Connection,
    kind: &'static str,
    resource: &Value,
    existing: Option<&str>,
    project_id: &str,
) -> Result<(
    super::connection_import::ConnectionRemap,
    BTreeMap<String, String>,
)> {
    use super::connection_import::{needs, ConnectionRemap, Imported};
    let mut bundle = serde_json::json!({ kind: resource });
    let mut plugins = BTreeMap::new();
    for (kind, object) in objects(&mut bundle) {
        each(kind, object, &mut |of, _, id| {
            if of == Of::Plugin && is_name(id) {
                plugins.insert(id.clone(), family(id).to_string());
            }
        });
    }
    let kept = kept_by(conn, &mut bundle, |_, _| {
        Ok(existing.map(str::to_string).into_iter().collect())
    })?;
    let (mut workflow, mut prompt, mut api) = (None, None, None);
    match kind {
        "workflow" => workflow = Some(serde::Deserialize::deserialize(resource)?),
        "quick_prompt" => prompt = Some(serde::Deserialize::deserialize(resource)?),
        _ => api = Some(serde::Deserialize::deserialize(resource)?),
    }
    let imported = Imported {
        workflows: workflow.iter().collect(),
        quick_prompts: prompt.iter().collect(),
        quick_apis: api.iter().collect(),
        plugins: &plugins,
        kept: &kept,
    };
    let chosen = ConnectionRemap::same_name(&needs(conn, &imported, Some(project_id))?);
    Ok((chosen, plugins))
}

/// Keeps what [`for_repository`] chose for the stored copy `id` of `resource`.
pub fn keep_from_repository(
    conn: &Connection,
    kind: &'static str,
    resource: &Value,
    id: &str,
    chosen: &super::connection_import::ConnectionRemap,
) -> Result<()> {
    let copies = BTreeMap::from([(id_of(resource), id.to_string())]);
    let content = serde_json::json!({ kind: resource }).to_string();
    keep(conn, &content, &copies, chosen)
}

/// Writes the Quick API of the import `content`, on the connection its name finds here, or
/// says it is to choose.
pub fn import_quick_api(
    conn: &Connection,
    api: &mut QuickApi,
    content: &str,
) -> Result<Option<ConnectionImportNote>> {
    use super::connection_import::{needs, quick_api_note, ConnectionRemap, Imported};
    let tx = conn.unchecked_transaction()?;
    let source = source_id(content, "quick_api");
    let kept = kept(&tx, content, api.project_id.as_deref())?;
    let imported = Imported {
        workflows: Vec::new(),
        quick_prompts: Vec::new(),
        quick_apis: vec![api],
        plugins: &BTreeMap::new(),
        kept: &kept,
    };
    let needs = needs(&tx, &imported, api.project_id.as_deref())?;
    let chosen = ConnectionRemap::same_name(&needs);
    chosen.apply_to_quick_api(api);
    crate::db::quick_apis::import_quick_api(&tx, api, content)?;
    keep(
        &tx,
        content,
        &BTreeMap::from([(source, api.id.clone())]),
        &chosen,
    )?;
    let note = quick_api_note(&tx, api)?;
    tx.commit()?;
    Ok(note)
}

/// [`import_quick_api`], for a Quick Prompt: without a usable connection it runs on the
/// default one of its agent.
pub fn import_quick_prompt(
    conn: &Connection,
    prompt: &mut QuickPrompt,
    content: &str,
) -> Result<Option<ConnectionImportNote>> {
    use super::connection_import::{
        clear_unusable_prompt_connection, needs, ConnectionRemap, Imported,
    };
    let tx = conn.unchecked_transaction()?;
    let source = source_id(content, "quick_prompt");
    let project = prompt.project_id.clone();
    let kept = kept(&tx, content, project.as_deref())?;
    let imported = Imported {
        workflows: Vec::new(),
        quick_prompts: vec![prompt],
        quick_apis: Vec::new(),
        plugins: &BTreeMap::new(),
        kept: &kept,
    };
    let needs = needs(&tx, &imported, project.as_deref())?;
    let chosen = ConnectionRemap::same_name(&needs);
    chosen.apply_to_quick_prompt(prompt);
    let note = clear_unusable_prompt_connection(&tx, prompt)?;
    crate::db::quick_prompts::import_quick_prompt(&tx, prompt, content)?;
    keep(
        &tx,
        content,
        &BTreeMap::from([(source, prompt.id.clone())]),
        &chosen,
    )?;
    tx.commit()?;
    Ok(note)
}

fn source_id(content: &str, field: &str) -> String {
    let bundle: Value = serde_json::from_str(content).unwrap_or_default();
    id_of(&bundle[field])
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "connection_names_test.rs"]
mod tests;
