//! The GitHub environment a connected project supplies at launch.
/// The variables an agent reads a GitHub token from.
pub const GITHUB_ENV_NAMES: [&str; 3] = ["GH_TOKEN", "GITHUB_TOKEN", "COPILOT_GITHUB_TOKEN"];

/// Applies `env_for_launch`'s result to a child: GitHub variables inherited
/// from the backend are removed, values the launch set on purpose (a project
/// MCP's own `GITHUB_TOKEN`) are kept, and a connected project's token wins.
pub fn apply_launch_env(cmd: &mut std::process::Command, github_env: &[(String, String)]) {
    let explicit: Vec<String> = cmd
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    for name in GITHUB_ENV_NAMES {
        if !explicit.iter().any(|set| set == name) {
            cmd.env_remove(name);
        }
    }
    cmd.envs(github_env.iter().map(|(name, value)| (name, value)));
}
