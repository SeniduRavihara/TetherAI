use crate::config::ProjectConfig;

const OPEN: &str = "<tether_context>";
const CLOSE: &str = "</tether_context>";

/// Adds Tether's working rules to the first prompt of a conversation.
/// They travel in the prompt so that no generated file ends up in the user's commits.
pub fn with_context(prompt: &str, project_id: &str, project: &ProjectConfig) -> String {
    let dev = project.dev_cmd.as_deref().unwrap_or("none configured");
    let install = project.install_cmd.as_deref().unwrap_or("none configured");
    format!(
        "{OPEN}
You are working on the project [{project_id}] in an isolated Linux sandbox, for a user who reads your answer on a phone.
- The project is in /work. Only /work and /tmp are writable. There is no sudo.
- Edit files directly. Git is read-only here: Tether commits your changes when you finish and asks the user before pushing.
- Install command: {install}
- Dev server command: {dev}
- After you change files, Tether starts the dev server and shows a preview link by itself. Do not start tunnels or leave servers running.
- If the user asks to run, open or see the app and you changed no files, end your answer with [ACTION:PREVIEW]. Tether then starts it and shows the link. Without a change or this marker there is no link, so do not promise one.
- If the user asks to start a new chat, end your answer with [ACTION:NEW_CHAT].
{CLOSE}

{prompt}"
    )
}

/// Removes the rules again, leaving what the user wrote.
pub fn strip_context(prompt: &str) -> &str {
    match prompt.trim_start().strip_prefix(OPEN) {
        Some(rest) => rest.split_once(CLOSE).map_or(rest, |(_, user)| user).trim(),
        None => prompt.trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_can_be_added_and_removed() {
        let project: ProjectConfig =
            toml::from_str("repo = '/tmp/app'\ndev_cmd = 'npm run dev -- -p {PORT}'").unwrap();
        let prompt = with_context("Fix the title", "app", &project);
        assert!(prompt.contains("npm run dev -- -p {PORT}"));
        assert_eq!(strip_context(&prompt), "Fix the title");
        assert_eq!(strip_context(" plain "), "plain");
    }
}
