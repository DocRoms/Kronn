//! KT-2385 — the hard-delete guard is never wider than on d638668e3, and
//! refuses every root, home folder and folder above one.

use super::*;

fn at(path: &str) -> Project {
    serde_json::from_value(serde_json::json!({
        "id": path, "name": path, "path": path,
        "repo_url": null, "token_override": null,
        "ai_config": {"detected": false, "configs": []},
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap()
}

/// The guard's common parent on d638668e3, kept here as the reference.
fn reference_common_parent(projects: &[Project]) -> Option<String> {
    let paths: Vec<&str> = projects
        .iter()
        .map(|p| p.path.trim_end_matches('/'))
        .collect();
    if paths.is_empty() {
        return None;
    }
    let first: Vec<&str> = paths[0].split('/').collect();
    let mut prefix_len = first.len();
    for path in &paths[1..] {
        let parts: Vec<&str> = path.split('/').collect();
        prefix_len = prefix_len.min(parts.len());
        for i in 0..prefix_len {
            if first[i] != parts[i] {
                prefix_len = i;
                break;
            }
        }
    }
    if paths
        .iter()
        .any(|path| path.split('/').count() == prefix_len)
    {
        prefix_len -= 1;
    }
    if prefix_len <= 1 {
        return None;
    }
    Some(first[..prefix_len].join("/"))
}

/// What the guard admitted on d638668e3 (no scan path, no Docker mapping).
fn admitted_on_reference(path: &str, existing: &[Project], home: &str) -> bool {
    if path == "/" || path == home || path.contains("..") {
        return false;
    }
    reference_common_parent(existing).is_some_and(|cp| path.starts_with(&cp))
}

/// A xorshift stream: the reviewer's tables, the same on every run.
fn stream(mut seed: u64) -> impl FnMut() -> u64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    }
}

/// The reviewer's Windows table: drive, UNC and mixed-separator paths, lone and grouped.
fn windows_sets() -> Vec<Vec<String>> {
    let comps = ["a", "b", "Users", "me", "Repos", "x", ""];
    let roots = ["C:", "D:", "", "\\\\srv"];
    let mut next = stream(0x2545_F491_4F6C_DD1D);
    (0..300_000)
        .map(|_| {
            let n = 1 + (next() % 4) as usize;
            (0..n)
                .map(|_| {
                    let depth = (next() % 5) as usize;
                    let mut path = roots[(next() % roots.len() as u64) as usize].to_string();
                    for _ in 0..depth {
                        path.push(if next().is_multiple_of(4) { '/' } else { '\\' });
                        path.push_str(comps[(next() % comps.len() as u64) as usize]);
                    }
                    if next().is_multiple_of(6) {
                        path.push('\\');
                    }
                    path
                })
                .collect()
        })
        .collect()
}

/// The reviewer's Unix table: `//` roots, `.` and `\` in names, trailing `/`.
fn unix_sets() -> Vec<Vec<String>> {
    let comps = [
        "home", "me", "Users", "Repos", "a", "x", ".", "a\\b", "", "Me", "srv",
    ];
    let roots = ["/", "/", "/", "//", ""];
    let mut next = stream(0x9E37_79B9_7F4A_7C15);
    (0..200_000)
        .map(|_| {
            let n = 1 + (next() % 4) as usize;
            (0..n)
                .map(|_| {
                    let depth = (next() % 5) as usize;
                    let mut path = roots[(next() % roots.len() as u64) as usize].to_string();
                    for i in 0..depth {
                        if i > 0 {
                            path.push(if next().is_multiple_of(10) { '\\' } else { '/' });
                        }
                        path.push_str(comps[(next() % comps.len() as u64) as usize]);
                    }
                    if next().is_multiple_of(6) {
                        path.push('/');
                    }
                    path
                })
                .collect()
        })
        .collect()
}

/// Every path of every set through the guard as a `flavour` host runs it: the
/// paths it admits that the reference refused must be none.
fn assert_never_wider(
    label: &str,
    sets: &[Vec<String>],
    home: &str,
    flavour: PathFlavour,
    cases: u64,
) {
    let (mut checked, mut narrowed) = (0u64, 0u64);
    let mut wider = Vec::new();
    // Paths repeat across sets: each Project is built once.
    let mut projects = std::collections::HashMap::<String, Project>::new();
    for paths in sets {
        let existing: Vec<Project> = paths
            .iter()
            .map(|p| projects.entry(p.clone()).or_insert_with(|| at(p)).clone())
            .collect();
        for path in paths {
            checked += 1;
            let before = admitted_on_reference(path, &existing, home);
            let now =
                hard_delete_refusal_as(path, path, &existing, &[], &[home.to_string()], flavour)
                    .is_none();
            if now && !before {
                wider.push((paths.clone(), path.clone()));
            }
            if before && !now {
                narrowed += 1;
            }
        }
    }
    eprintln!(
        "GUARD_TABLE {label} checked={checked} wider={} narrowed={narrowed}",
        wider.len()
    );
    assert_eq!(checked, cases, "the reviewer's table");
    assert!(
        wider.is_empty(),
        "{label}: {} new accepts, e.g. {:?}",
        wider.len(),
        &wider[..wider.len().min(5)]
    );
}

/// Windows paths, as a Windows host runs the guard, on every host.
#[test]
fn the_guard_admits_nothing_it_refused_before_on_windows_paths_as_windows() {
    let home = r"C:\Users\me";
    assert_never_wider(
        "windows-as-windows",
        &windows_sets(),
        home,
        PathFlavour::Windows,
        749_430,
    );
}

#[test]
fn the_guard_admits_nothing_it_refused_before_on_windows_paths_as_unix() {
    let home = r"C:\Users\me";
    assert_never_wider(
        "windows-as-unix",
        &windows_sets(),
        home,
        PathFlavour::Unix,
        749_430,
    );
}

/// Unix paths with `//` roots and `\` names, as a Unix host runs the guard.
#[test]
fn the_guard_admits_nothing_it_refused_before_on_unix_paths_as_unix() {
    assert_never_wider(
        "unix-as-unix",
        &unix_sets(),
        "/home/me",
        PathFlavour::Unix,
        500_649,
    );
}

#[test]
fn the_guard_admits_nothing_it_refused_before_on_unix_paths_as_windows() {
    assert_never_wider(
        "unix-as-windows",
        &unix_sets(),
        "/home/me",
        PathFlavour::Windows,
        500_649,
    );
}

/// The reviewer's lone cases: a folder in a Windows home as Windows runs the
/// guard, and a Unix project beside a `//` one as Unix runs it, on any host.
#[test]
fn a_lone_folder_in_a_home_or_one_beside_a_double_slash_is_refused() {
    let windows_home = [r"C:\Users\me".to_string()];
    for lone in [
        r"C:\Users\me\Documents",
        r"C:\Users\me\Repos",
        r"\\srv\share\a",
    ] {
        let refusal = hard_delete_refusal_as(
            lone,
            lone,
            &[at(lone)],
            &[],
            &windows_home,
            PathFlavour::Windows,
        );
        assert!(refusal.is_some(), "{lone:?}");
    }
    let set = [at("/Users/Repos"), at(r"//Users/a\b/me/x")];
    let home = ["/home/me".to_string()];
    let refusal = hard_delete_refusal_as(
        "/Users/Repos",
        "/Users/Repos",
        &set,
        &[],
        &home,
        PathFlavour::Unix,
    );
    assert!(refusal.is_some());
}

/// A project registered at exactly a relative home is refused, as on d638668e3.
#[test]
fn a_project_at_a_relative_home_is_refused() {
    assert_eq!(
        hard_delete_refusal(
            "me",
            "me",
            &[at("me")],
            &["me".to_string()],
            &["me".to_string()]
        ),
        Some("Refusing to delete root or home directory")
    );
}

#[test]
fn roots_homes_and_their_ancestors_are_refused_even_under_a_scan_path() {
    let homes = ["/home/me".to_string(), r"C:\Users\me".to_string()];
    let scan = ["/".to_string(), "C:".to_string(), r"\\".to_string()];
    for path in [
        "/",
        "/home",
        "/home/me",
        "/home/me/",
        r"C:\",
        "C:",
        r"C:\Users",
        r"C:\Users\me",
        r"c:\users\me\",
        r"\\srv\share",
        r"\\srv\share\",
    ] {
        assert_eq!(
            hard_delete_refusal(path, path, &[], &scan, &homes),
            Some("Refusing to delete root or home directory"),
            "{path:?}"
        );
    }
    // The folder as this host resolves it counts too (a Docker mount of the home).
    assert!(hard_delete_refusal("/srv/site", "/home/me", &[], &scan, &homes).is_some());
    for path in [
        "/home/me/Repos/site",
        r"C:\Users\me\Repos\site",
        r"\\srv\share\site",
    ] {
        assert_eq!(
            hard_delete_refusal(path, path, &[], &scan, &homes),
            None,
            "{path:?}"
        );
    }
}

#[test]
fn the_host_knows_its_home_folder() {
    let homes = home_folders();
    let os_home = directories::BaseDirs::new().map(|d| d.home_dir().to_string_lossy().into_owned());
    if let Some(os_home) = os_home.filter(|home| !home.is_empty()) {
        assert!(homes.contains(&os_home), "{homes:?}");
    }
    assert!(homes.iter().all(|home| !home.is_empty()));
    let mut once = homes.clone();
    once.dedup();
    assert_eq!(once, homes, "each home once");
}

fn state_scanning(scan_paths: Vec<String>) -> AppState {
    let mut config = crate::core::config::default_config();
    config.scan.paths = scan_paths;
    AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn insert(state: &AppState, id: &str, path: &str) {
    let (id, path) = (id.to_string(), path.to_string());
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES (?1, ?1, ?2, ?3, ?3)",
                rusqlite::params![id, path, now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn hard_delete(state: &AppState, id: &str) -> ApiResponse<()> {
    let Json(response) = delete(
        State(state.clone()),
        Path(id.to_string()),
        Query(DeleteProjectQuery { hard: true }),
    )
    .await;
    response
}

/// The reviewer's probe: a lone project at a Windows home, a folder in it, a
/// share or a drive root is never hard-deleted, and its row stays.
#[tokio::test]
async fn a_lone_windows_home_share_or_drive_is_never_hard_deleted() {
    for path in [
        r"C:\Users\me",
        r"C:\Users\me\Documents",
        r"\\srv\share",
        r"C:\",
    ] {
        let state = state_scanning(vec![]);
        insert(&state, "lone", path).await;
        let response = hard_delete(&state, "lone").await;
        assert!(!response.success, "{path:?} was admitted");
        let kept = state
            .db
            .with_conn(|conn| crate::db::projects::get_project(conn, "lone"))
            .await
            .unwrap();
        assert!(kept.is_some(), "{path:?}");
    }
}

/// The guard still lets a project under a scan path go, its folder with it.
#[tokio::test]
async fn a_project_under_a_scan_path_is_still_hard_deleted() {
    let root = tempfile::TempDir::new().unwrap();
    let repos = root.path().join("Repos");
    let (site, blog) = (repos.join("site"), repos.join("blog"));
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&blog).unwrap();
    let state = state_scanning(vec![repos.to_string_lossy().into_owned()]);
    insert(&state, "site", site.to_str().unwrap()).await;
    insert(&state, "blog", blog.to_str().unwrap()).await;

    let response = hard_delete(&state, "site").await;

    assert!(response.success, "{:?}", response.error);
    assert!(!site.exists());
    assert!(blog.exists());
}
