//! Files that identify a project’s stack and checks for its documentation folder.

/// The first of `candidates` (relative to the project) that exists.
fn first_existing_marker(project_path: &std::path::Path, candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .find(|candidate| project_path.join(candidate).exists())
        .map(|candidate| (*candidate).to_string())
}

/// Skills the project's stack suggests, each with the file that triggered it
/// (`("devops", "Dockerfile")`). Pure filesystem look, no logging: the listing
/// calls it on every read.
pub fn detect_project_skill_markers(project_path: &std::path::Path) -> Vec<(String, String)> {
    let mut skills: Vec<(String, String)> = Vec::new();
    let mut push = |id: &str, marker: Option<String>| {
        if let Some(marker) = marker {
            skills.push((id.to_string(), marker));
        }
    };

    // ── Language detection (from package managers / config files) ──
    push("rust", first_existing_marker(project_path, &["Cargo.toml"]));
    if project_path.join("package.json").exists() {
        // Check if TypeScript
        push(
            "typescript",
            first_existing_marker(project_path, &["tsconfig.json", "tsconfig.app.json"]),
        );
    }
    push(
        "python",
        first_existing_marker(
            project_path,
            &["requirements.txt", "pyproject.toml", "setup.py"],
        ),
    );
    push("go", first_existing_marker(project_path, &["go.mod"]));
    push(
        "php",
        first_existing_marker(project_path, &["composer.json"]),
    );

    // ── Domain detection ──
    // DevOps: Dockerfile, CI/CD, IaC
    push(
        "devops",
        first_existing_marker(
            project_path,
            &[
                "Dockerfile",
                "docker-compose.yml",
                "docker-compose.yaml",
                ".github/workflows",
                ".gitlab-ci.yml",
                "Makefile",
            ],
        ),
    );

    // Database: migrations, schema files
    push(
        "database",
        first_existing_marker(project_path, &["migrations", "db", "prisma", "drizzle"]),
    );

    // Security: auth configs, security headers
    push(
        "security",
        first_existing_marker(
            project_path,
            &[
                ".env.example",
                "security.yaml",
                "config/packages/security.yaml",
            ],
        ),
    );

    // ── Business detection ──
    // Web performance: frontend projects with build tools
    push(
        "web-performance",
        first_existing_marker(
            project_path,
            &[
                "webpack.config.js",
                "vite.config.ts",
                "vite.config.js",
                "next.config.js",
                "next.config.ts",
            ],
        ),
    );

    // SEO: robots.txt, sitemap
    push(
        "seo",
        first_existing_marker(project_path, &["robots.txt", "public/robots.txt"]),
    );

    // Filter to only keep skills that actually exist in the system
    skills
        .into_iter()
        .filter(|(id, _)| crate::core::skills::get_skill(id).is_some())
        .collect()
}

/// Auto-detect skills from project filesystem (config files, package managers, etc.)
pub fn detect_project_skills(project_path: &std::path::Path) -> Vec<String> {
    let valid: Vec<String> = detect_project_skill_markers(project_path)
        .into_iter()
        .map(|(id, _)| id)
        .collect();

    tracing::info!(
        "Auto-detected skills for {}: {:?}",
        project_path.display(),
        valid
    );
    valid
}

/// Try to detect permission issues on an existing docs/ directory.
/// Returns Ok(()) if all files are accessible, or Err with description if unfixable.
pub fn check_ai_dir_permissions(ai_dir: &std::path::Path) -> Result<(), String> {
    for entry in walkdir::WalkDir::new(ai_dir).max_depth(5).into_iter() {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => return Err(format!("Cannot traverse {}: {}", ai_dir.display(), e)),
        };
        let path = entry.path();
        if path.is_file() {
            if let Err(e) = std::fs::read(path) {
                return Err(format!("{}: {}", path.display(), e));
            }
        }
    }
    Ok(())
}
