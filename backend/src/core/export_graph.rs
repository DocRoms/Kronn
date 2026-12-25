//! KT-2206 — the graph an export walks. Typed dependencies come first: what
//! they reach is what the file held before KT-2206, and an object among them
//! that cannot be read fails the export as it always did. Then each saved
//! object a carried text cites by id is added with what it uses, on its own:
//! one that cannot be read, that would break a limit, or that the caller may
//! not see is left out with the reason, and the rest of the file stays whole.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use anyhow::Result;

pub use crate::models::CitedReason;

/// `(kind, id)`: `page`, `workflow`, `quick_prompt`, `quick_api`,
/// `quick_exec`, `skill`, `directive` or `profile`.
pub type Key = (&'static str, String);

/// What reading one object gives the walk.
pub struct Loaded<T> {
    pub value: T,
    /// Every id naming the object, its stored id first (a page: id, slug).
    pub ids: Vec<String>,
    /// What it uses by a typed field or a declared ref.
    pub typed: Vec<Key>,
    /// The saved objects its texts (a script, a prompt) write the id of, as
    /// the file writes them (a masked secret cites nothing).
    pub cited: Vec<Key>,
    /// What the buttons of a page run: shown, and carried only when chosen.
    pub offered: Vec<Key>,
    /// What it counts against [`Limits::items`] and [`Limits::bytes`].
    pub items: usize,
    pub bytes: usize,
    /// The caller would get it cut from the file (a bridge token's response
    /// scoping: it names something the token may not see). Only a cited
    /// object is left out for that; a typed one is the caller's to refuse.
    pub hidden: bool,
}

pub struct Node<T> {
    pub kind: &'static str,
    pub id: String,
    pub value: T,
    ids: Vec<String>,
    typed: Vec<Key>,
    cited: Vec<Key>,
    offered: Vec<Key>,
}

/// The most a file may hold, and what to say when the roots and what they
/// use by type would hold more.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub items: usize,
    pub bytes: usize,
    pub items_error: &'static str,
    pub bytes_error: &'static str,
    /// Whether the roots and what they use by type are held to the limits
    /// too; cited objects always are.
    pub bound_roots: bool,
}

/// What a cited object leaves of [`Limits::bytes`] to the envelope and the
/// summary, so the finished file stays within the limit.
pub const REPORT_RESERVE: usize = 1024 * 1024;

/// A limit the walk would break.
#[derive(Debug)]
struct Overflow {
    reason: CitedReason,
    message: &'static str,
}

impl std::fmt::Display for Overflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for Overflow {}

/// One object the summary shows: cited by a carried text, not reached by a
/// typed field from the exported root nor from another such object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: &'static str,
    /// The file carries it, with what it uses.
    pub included: bool,
    /// Why the file could not carry it, or why it carries it although it was
    /// removed ([`CitedReason::BroughtBack`]).
    pub reason: Option<CitedReason>,
    /// With [`CitedReason::BroughtBack`]: the row that uses it by type.
    pub brought_by: Option<String>,
}

pub struct Graph<T> {
    /// What the file carries, the roots first, in the order they were read.
    pub nodes: Vec<Node<T>>,
    /// By id.
    pub rows: BTreeMap<String, Row>,
}

/// How to walk: what to leave out, whether to follow citations at all, the
/// limits, and whether the caller may see a cited object (a bridge token).
pub struct Walk<'a> {
    pub excluded: &'a BTreeSet<String>,
    /// The offered objects the user adds to the file.
    pub added: &'a BTreeSet<String>,
    pub follow_cited: bool,
    pub limits: Limits,
    pub admit: &'a mut dyn FnMut(&Key) -> Result<bool>,
}

/// A caller that may see every object (a human).
pub fn admit_all(_: &Key) -> Result<bool> {
    Ok(true)
}

struct Stage<T> {
    seen: BTreeSet<Key>,
    nodes: Vec<Node<T>>,
    items: usize,
    bytes: usize,
}

impl<T> Default for Stage<T> {
    fn default() -> Self {
        Self {
            seen: BTreeSet::new(),
            nodes: Vec::new(),
            items: 0,
            bytes: 0,
        }
    }
}

impl<T> Stage<T> {
    fn merge(&mut self, other: Self) {
        self.seen.extend(other.seen);
        self.nodes.extend(other.nodes);
        self.items += other.items;
        self.bytes += other.bytes;
    }
}

pub type Load<'a, T> = dyn FnMut(&Key) -> Result<Option<Loaded<T>>> + 'a;

type Admit<'a> = dyn FnMut(&Key) -> Result<bool> + 'a;

fn out_of_scope() -> anyhow::Error {
    Overflow {
        reason: CitedReason::OutOfScope,
        message: "outside the caller's scope",
    }
    .into()
}

/// Reads `start` and what it uses by type into `stage`, over what `base`
/// already holds, within `limits` when there are some. With `admit`, each
/// object is admitted before it is read, so one the caller may not see is
/// only ever out of scope (never too large nor unreadable, which would tell
/// it exists), and one the caller would get cut is out of scope too.
fn expand<T>(
    start: Key,
    base: &Stage<T>,
    stage: &mut Stage<T>,
    limits: Option<Limits>,
    mut admit: Option<&mut Admit<'_>>,
    load: &mut Load<'_, T>,
) -> Result<()> {
    let mut queue = VecDeque::from([start]);
    while let Some(key) = queue.pop_front() {
        if base.seen.contains(&key) || !stage.seen.insert(key.clone()) {
            continue;
        }
        if let Some(admit) = admit.as_mut() {
            if !admit(&key)? {
                return Err(out_of_scope());
            }
        }
        let Some(loaded) = load(&key)? else {
            continue;
        };
        if admit.is_some() && loaded.hidden {
            return Err(out_of_scope());
        }
        let other_name = |id: &String| {
            let alias = (key.0, id.clone());
            base.seen.contains(&alias) || (*id != key.1 && stage.seen.contains(&alias))
        };
        if loaded.ids.iter().any(other_name) {
            continue;
        }
        stage
            .seen
            .extend(loaded.ids.iter().map(|id| (key.0, id.clone())));
        queue.extend(loaded.typed.iter().cloned());
        stage.items += loaded.items;
        stage.bytes = stage.bytes.saturating_add(loaded.bytes);
        if let Some(limits) = limits {
            if base.items + stage.items > limits.items {
                return Err(Overflow {
                    reason: CitedReason::TooMany,
                    message: limits.items_error,
                }
                .into());
            }
            if base.bytes.saturating_add(stage.bytes) > limits.bytes {
                return Err(Overflow {
                    reason: CitedReason::TooLarge,
                    message: limits.bytes_error,
                }
                .into());
            }
        }
        stage.nodes.push(Node {
            kind: key.0,
            id: loaded.ids.first().cloned().unwrap_or(key.1),
            value: loaded.value,
            ids: loaded.ids,
            typed: loaded.typed,
            cited: loaded.cited,
            offered: loaded.offered,
        });
    }
    Ok(())
}

/// Walks `roots` and what they use by type, then, when `follow_cited`, each
/// object a carried text cites (but those `excluded`) with what it uses.
pub fn walk<T>(roots: Vec<Key>, how: Walk<'_>, load: &mut Load<'_, T>) -> Result<Graph<T>> {
    let Walk {
        excluded,
        added,
        follow_cited,
        limits,
        admit,
    } = how;
    let mut main = Stage::default();
    let empty = Stage::default();
    let root_limits = limits.bound_roots.then_some(limits);
    for root in &roots {
        expand(root.clone(), &empty, &mut main, root_limits, None, load)?;
    }
    let cited_limits = Limits {
        bytes: limits.bytes.saturating_sub(REPORT_RESERVE),
        ..limits
    };
    let mut failed = BTreeMap::new();
    if follow_cited {
        let mut queued = 0;
        let mut queue = VecDeque::new();
        loop {
            while let Some(node) = main.nodes.get(queued) {
                queue.extend(node.cited.iter().cloned());
                let chosen = |key: &&Key| added.contains(&key.1.to_ascii_lowercase());
                queue.extend(node.offered.iter().filter(chosen).cloned());
                queued += 1;
            }
            let Some(key) = queue.pop_front() else {
                break;
            };
            if main.seen.contains(&key) || excluded.contains(&key.1) || failed.contains_key(&key) {
                continue;
            }
            let mut staged = Stage::default();
            let expanded = expand(
                key.clone(),
                &main,
                &mut staged,
                Some(cited_limits),
                Some(&mut *admit),
                load,
            );
            let reason = match expanded {
                Ok(()) => None,
                Err(error) => Some(match error.downcast_ref::<Overflow>() {
                    Some(overflow) => overflow.reason,
                    None => {
                        tracing::warn!(target: "kronn::export", kind = key.0, id = %key.1,
                            "a cited object cannot be carried: {error:#}");
                        CitedReason::Unreadable
                    }
                }),
            };
            match reason {
                None => main.merge(staged),
                Some(reason) => {
                    failed.insert(key, reason);
                }
            }
        }
    }
    let rows = rows(&main.nodes, &roots, &failed, excluded);
    Ok(Graph {
        nodes: main.nodes,
        rows,
    })
}

/// What `from` reaches by typed edges, itself included, as node indexes.
fn closure<T>(nodes: &[Node<T>], index: &BTreeMap<Key, usize>, from: &[Key]) -> BTreeSet<usize> {
    let mut reached = BTreeSet::new();
    let mut queue: VecDeque<&Key> = from.iter().collect();
    while let Some(key) = queue.pop_front() {
        if let Some(&at) = index.get(key) {
            if reached.insert(at) {
                queue.extend(&nodes[at].typed);
            }
        }
    }
    reached
}

/// The cited objects the summary shows: those a carried text cites that the
/// roots do not reach by type, but those another such object brings by type
/// (removing that one removes them too). A removed one another brings back
/// stays, saying so.
fn rows<T>(
    nodes: &[Node<T>],
    roots: &[Key],
    failed: &BTreeMap<Key, CitedReason>,
    excluded: &BTreeSet<String>,
) -> BTreeMap<String, Row> {
    let mut index = BTreeMap::new();
    for (at, node) in nodes.iter().enumerate() {
        for id in &node.ids {
            index.insert((node.kind, id.clone()), at);
        }
    }
    let typed = closure(nodes, &index, roots);
    let mut cited: BTreeMap<Key, Option<usize>> = BTreeMap::new();
    for node in nodes {
        for key in node.cited.iter().chain(&node.offered) {
            let at = index.get(key).copied();
            if at.is_none_or(|at| !typed.contains(&at)) {
                cited.insert(key.clone(), at);
            }
        }
    }
    let carried: Vec<(usize, BTreeSet<usize>)> = cited
        .values()
        .flatten()
        .map(|&at| {
            (
                at,
                closure(nodes, &index, &[(nodes[at].kind, nodes[at].id.clone())]),
            )
        })
        .collect();
    let offered: BTreeSet<&Key> = nodes.iter().flat_map(|node| &node.offered).collect();
    let mut rows = BTreeMap::new();
    for (key, at) in cited {
        let mut brought_by = None;
        if let Some(at) = at {
            let by = carried.iter().find(|(other, reach)| {
                *other != at
                    && reach.contains(&at)
                    && (!carried_reach(&carried, at).contains(other) || *other < at)
            });
            if let Some((by, _)) = by {
                if !nodes[at].ids.iter().any(|id| excluded.contains(id)) {
                    continue;
                }
                brought_by = Some(nodes[*by].id.clone());
            }
        }
        rows.insert(
            nodes
                .get(at.unwrap_or(usize::MAX))
                .map_or(key.1.clone(), |node| node.id.clone()),
            Row {
                kind: key.0,
                included: at.is_some(),
                reason: match brought_by {
                    Some(_) => Some(CitedReason::BroughtBack),
                    None if at.is_some() || excluded.contains(&key.1) => None,
                    None => failed
                        .get(&key)
                        .copied()
                        .or_else(|| offered.contains(&key).then_some(CitedReason::PageAction)),
                },
                brought_by,
            },
        );
    }
    rows
}

fn carried_reach(carried: &[(usize, BTreeSet<usize>)], at: usize) -> &BTreeSet<usize> {
    carried
        .iter()
        .find(|(node, _)| *node == at)
        .map(|(_, reach)| reach)
        .expect("every carried row has its reach")
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    const NONE: Limits = Limits {
        items: usize::MAX,
        bytes: usize::MAX,
        items_error: "",
        bytes_error: "",
        bound_roots: false,
    };

    /// `edges`: id → (typed, cited); every id is a workflow.
    fn graph_seen(
        roots: &[&str],
        edges: &[(&str, &[&str], &[&str])],
        excluded: &[&str],
        failing: &[&str],
        limits: Limits,
        hidden: &[&str],
    ) -> Graph<()> {
        let edges: BTreeMap<&str, (&[&str], &[&str])> = edges
            .iter()
            .map(|(id, typed, cited)| (*id, (*typed, *cited)))
            .collect();
        let key = |id: &&str| ("workflow", id.to_string());
        let mut load = |k: &Key| -> Result<Option<Loaded<()>>> {
            if failing.contains(&k.1.as_str()) {
                bail!("cannot read {}", k.1);
            }
            Ok(edges.get(k.1.as_str()).map(|(typed, cited)| Loaded {
                value: (),
                ids: vec![k.1.clone()],
                typed: typed.iter().map(key).collect(),
                cited: cited.iter().map(key).collect(),
                items: 1,
                bytes: 10,
                hidden: false,
                offered: Vec::new(),
            }))
        };
        let mut admit = |k: &Key| Ok(!hidden.contains(&k.1.as_str()));
        walk(
            roots.iter().map(key).collect(),
            Walk {
                excluded: &excluded.iter().map(|id| id.to_string()).collect(),
                added: &BTreeSet::new(),
                follow_cited: true,
                limits,
                admit: &mut admit,
            },
            &mut load,
        )
        .unwrap()
    }

    fn graph(
        roots: &[&str],
        edges: &[(&str, &[&str], &[&str])],
        excluded: &[&str],
        failing: &[&str],
        limits: Limits,
    ) -> Graph<()> {
        graph_seen(roots, edges, excluded, failing, limits, &[])
    }

    fn ids(graph: &Graph<()>) -> Vec<&str> {
        graph.nodes.iter().map(|node| node.id.as_str()).collect()
    }

    fn row_ids(graph: &Graph<()>) -> Vec<(&str, bool)> {
        graph
            .rows
            .iter()
            .map(|(id, row)| (id.as_str(), row.included))
            .collect()
    }

    #[test]
    fn what_a_cited_object_uses_by_type_is_no_row_and_leaves_with_it() {
        // ROOT cites W2; W2 uses QP1 and W3 by type; ROOT also cites W3.
        let edges: &[(&str, &[&str], &[&str])] = &[
            ("root", &["child"], &["w2", "w3"]),
            ("child", &[], &[]),
            ("w2", &["qp1", "w3"], &[]),
            ("w3", &[], &[]),
            ("qp1", &[], &[]),
        ];
        let all = graph(&["root"], edges, &[], &[], NONE);
        assert_eq!(ids(&all), ["root", "child", "w2", "qp1", "w3"]);
        assert_eq!(row_ids(&all), [("w2", true)]);

        // Removing W2 removes QP1 with it; W3, still cited, becomes a row.
        let without = graph(&["root"], edges, &["w2"], &[], NONE);
        assert_eq!(ids(&without), ["root", "child", "w3"]);
        assert_eq!(row_ids(&without), [("w2", false), ("w3", true)]);

        // An excluded id a carried object uses by type stays, as no row.
        let typed = graph(&["root"], edges, &["qp1"], &[], NONE);
        assert_eq!(ids(&typed), ["root", "child", "w2", "qp1", "w3"]);
        assert_eq!(row_ids(&typed), [("w2", true)]);
    }

    #[test]
    fn two_cited_objects_using_each_other_make_one_row_and_a_removed_one_says_it_comes_back() {
        let edges: &[(&str, &[&str], &[&str])] = &[
            ("root", &[], &["b", "a"]),
            ("a", &["b"], &[]),
            ("b", &["a"], &[]),
        ];
        let all = graph(&["root"], edges, &[], &[], NONE);
        assert_eq!(row_ids(&all), [("b", true)]);

        // Removing B: A brings it back, and B's row says so.
        let without = graph(&["root"], edges, &["b"], &[], NONE);
        assert_eq!(ids(&without), ["root", "a", "b"]);
        assert_eq!(
            without.rows["b"],
            Row {
                kind: "workflow",
                included: true,
                reason: Some(CitedReason::BroughtBack),
                brought_by: Some("a".into()),
            }
        );
        assert!(without.rows["a"].included && without.rows["a"].reason.is_none());
    }

    #[test]
    fn a_cited_object_that_cannot_be_carried_is_a_row_with_the_reason() {
        let edges: &[(&str, &[&str], &[&str])] = &[
            ("root", &[], &["big", "bad", "ok"]),
            ("big", &["b1", "b2"], &[]),
            ("b1", &[], &[]),
            ("b2", &[], &[]),
            ("bad", &["broken"], &[]),
            ("ok", &[], &[]),
        ];
        let limits = Limits {
            items: 3,
            items_error: "too many",
            ..NONE
        };
        let found = graph(&["root"], edges, &[], &["broken"], limits);
        assert_eq!(ids(&found), ["root", "ok"]);
        assert_eq!(
            found.rows["big"],
            Row {
                kind: "workflow",
                included: false,
                reason: Some(CitedReason::TooMany),
                brought_by: None,
            }
        );
        assert_eq!(found.rows["bad"].reason, Some(CitedReason::Unreadable));
        assert!(found.rows["ok"].included && found.rows["ok"].reason.is_none());
    }

    #[test]
    fn a_cited_object_keeps_room_for_the_summary_within_the_size_limit() {
        let edges: &[(&str, &[&str], &[&str])] = &[("root", &[], &["w2"]), ("w2", &[], &[])];
        // 10 bytes each: the root fits, W2 would leave less than the reserve.
        let limits = Limits {
            bytes: REPORT_RESERVE + 15,
            bytes_error: "too large",
            bound_roots: true,
            ..NONE
        };
        let found = graph(&["root"], edges, &[], &[], limits);
        assert_eq!(ids(&found), ["root"]);
        assert_eq!(found.rows["w2"].reason, Some(CitedReason::TooLarge));
    }

    #[test]
    fn a_cited_object_the_caller_may_not_see_is_a_row_left_out() {
        // W2 is visible, but uses W3 by type, which is not.
        let edges: &[(&str, &[&str], &[&str])] = &[
            ("root", &[], &["w2", "w4"]),
            ("w2", &["w3"], &[]),
            ("w3", &[], &[]),
            ("w4", &[], &[]),
        ];
        let found = graph_seen(&["root"], edges, &[], &[], NONE, &["w3"]);
        assert_eq!(ids(&found), ["root", "w4"]);
        assert_eq!(found.rows["w2"].reason, Some(CitedReason::OutOfScope));
        assert!(!found.rows["w2"].included);
        assert!(found.rows["w4"].included);
    }

    #[test]
    fn a_cited_object_the_caller_may_not_see_is_out_of_scope_before_any_limit_or_read() {
        // W3 is invisible: too large, unreadable or not, it is only out of
        // scope (any other reason would tell the caller it exists). W5 is
        // visible but would be cut from the file (it names something the
        // caller may not see): out of scope too.
        let mut load = |k: &Key| -> Result<Option<Loaded<()>>> {
            if k.1 == "w3" {
                bail!("cannot read w3");
            }
            Ok(Some(Loaded {
                value: (),
                ids: vec![k.1.clone()],
                typed: Vec::new(),
                cited: match k.1.as_str() {
                    "root" => ["w3", "w4", "w5", "w6"]
                        .iter()
                        .map(|id| ("workflow", id.to_string()))
                        .collect(),
                    _ => Vec::new(),
                },
                offered: Vec::new(),
                items: 1,
                bytes: if k.1 == "w4" { usize::MAX / 2 } else { 1 },
                hidden: k.1 == "w5",
            }))
        };
        let mut admit = |k: &Key| Ok(k.1 != "w3" && k.1 != "w4");
        let walked = walk(
            vec![("workflow", "root".into())],
            Walk {
                excluded: &BTreeSet::new(),
                added: &BTreeSet::new(),
                follow_cited: true,
                limits: Limits {
                    bytes: REPORT_RESERVE + 100,
                    bytes_error: "too large",
                    ..NONE
                },
                admit: &mut admit,
            },
            &mut load,
        )
        .unwrap();
        assert_eq!(ids(&walked), ["root", "w6"]);
        for id in ["w3", "w4", "w5"] {
            assert_eq!(
                walked.rows[id].reason,
                Some(CitedReason::OutOfScope),
                "{id}"
            );
        }
        assert!(walked.rows["w6"].included);
    }

    #[test]
    fn a_typed_dependency_that_cannot_be_read_still_fails_the_export() {
        let mut load = |k: &Key| -> Result<Option<Loaded<()>>> {
            if k.1 == "child" {
                bail!("Missing workflow dependency: child");
            }
            Ok(Some(Loaded {
                value: (),
                ids: vec![k.1.clone()],
                typed: vec![("workflow", "child".into())],
                cited: Vec::new(),
                items: 1,
                bytes: 1,
                hidden: false,
                offered: Vec::new(),
            }))
        };
        let walked = walk(
            vec![("workflow", "root".into())],
            Walk {
                excluded: &BTreeSet::new(),
                added: &BTreeSet::new(),
                follow_cited: true,
                limits: NONE,
                admit: &mut admit_all,
            },
            &mut load,
        );
        assert!(walked.is_err());
    }

    #[test]
    fn without_following_citations_every_cited_object_is_a_row_left_out() {
        let edges: BTreeMap<&str, &[&str]> = [("root", &["w2"][..]), ("w2", &[][..])].into();
        let mut load = |k: &Key| -> Result<Option<Loaded<()>>> {
            Ok(edges.get(k.1.as_str()).map(|cited| Loaded {
                value: (),
                ids: vec![k.1.clone()],
                typed: Vec::new(),
                cited: cited
                    .iter()
                    .map(|id| ("workflow", id.to_string()))
                    .collect(),
                items: 1,
                bytes: 1,
                hidden: false,
                offered: Vec::new(),
            }))
        };
        let walked = walk(
            vec![("workflow", "root".into())],
            Walk {
                excluded: &BTreeSet::new(),
                added: &BTreeSet::new(),
                follow_cited: false,
                limits: NONE,
                admit: &mut admit_all,
            },
            &mut load,
        )
        .unwrap();
        assert_eq!(ids(&walked), ["root"]);
        assert_eq!(row_ids(&walked), [("w2", false)]);
    }

    /// KT-2673 — a button's workflow is shown, and carried only when chosen.
    #[test]
    fn what_a_page_runs_is_offered_and_never_added_alone() {
        let key = |id: &str| ("workflow", id.to_string());
        let run = |added: &[&str], excluded: &[&str]| {
            let mut load = |k: &Key| -> Result<Option<Loaded<()>>> {
                Ok(Some(Loaded {
                    value: (),
                    ids: vec![k.1.clone()],
                    typed: match k.1.as_str() {
                        "root" => vec![("page", "page".into())],
                        "b" => vec![key("child")],
                        _ => Vec::new(),
                    },
                    cited: Vec::new(),
                    offered: match k.0 {
                        "page" => vec![key("root"), key("b"), key("c")],
                        _ => Vec::new(),
                    },
                    items: 1,
                    bytes: 1,
                    hidden: k.1 == "c",
                }))
            };
            let set = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
            walk(
                vec![key("root")],
                Walk {
                    excluded: &set(excluded),
                    added: &set(added),
                    follow_cited: true,
                    limits: NONE,
                    admit: &mut admit_all,
                },
                &mut load,
            )
            .unwrap()
        };
        let carried = |graph: &Graph<()>| -> Vec<String> {
            graph.nodes.iter().map(|node| node.id.clone()).collect()
        };
        let graph = run(&[], &[]);
        assert_eq!(carried(&graph), ["root", "page"]);
        // The page runs the exported workflow too: that cycle is no row.
        assert_eq!(graph.rows.keys().collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(graph.rows["b"].reason, Some(CitedReason::PageAction));
        assert!(!graph.rows["b"].included);

        let graph = run(&["b", "c"], &[]);
        assert_eq!(carried(&graph), ["root", "page", "b", "child"]);
        assert!(graph.rows["b"].included && graph.rows["b"].reason.is_none());
        assert_eq!(graph.rows["c"].reason, Some(CitedReason::OutOfScope));
        // An id chosen that no button runs brings nothing.
        assert_eq!(carried(&run(&["other"], &[])), ["root", "page"]);
    }
}
