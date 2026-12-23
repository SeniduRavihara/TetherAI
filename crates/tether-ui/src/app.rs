//! Connects the window to the daemon.
use crate::state::{decode, is_live, State};
use crate::{AppWindow, BranchItem, GraphCommitItem, TurnItem};
use chrono::Utc;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tether_core::job::JobOptions;
use tether_git::GitManager;
use tether_ipc::{socket_path, Client, Reply, Request};
use tokio::sync::Notify;

/// Shared by the window's callbacks and the connection to the daemon.
#[derive(Clone)]
struct App {
    window: slint::Weak<AppWindow>,
    state: Arc<Mutex<State>>,
    client: Arc<Mutex<Option<Client>>>,
    changed: Arc<Notify>,
}

/// Creates the window and keeps it connected. Call inside a Tokio runtime.
pub fn open() -> Result<AppWindow, slint::PlatformError> {
    let window = AppWindow::new()?;
    window.set_turns(Rc::new(VecModel::<TurnItem>::default()).into());
    let app = App {
        window: window.as_weak(),
        state: Arc::default(),
        client: Arc::default(),
        changed: Arc::default(),
    };
    app.connect_callbacks(&window);
    tokio::spawn(app.clone().stay_connected());
    tokio::spawn(app.keep_drawing());
    Ok(window)
}

impl App {
    fn ui(&self, action: impl FnOnce(AppWindow) + Send + 'static) {
        let _ = self.window.upgrade_in_event_loop(action);
    }

    fn notice(&self, text: String) {
        self.ui(move |w| w.set_notice(text.into()));
    }

    async fn request(&self, request: Request) -> Result<Reply, String> {
        let client = self.client.lock().unwrap().clone();
        match client {
            Some(client) => client.request(request).await,
            None => Err("The Tether daemon is not running".into()),
        }
    }

    /// Sends a request whose only visible result is an error.
    fn fire(&self, request: Request) {
        let app = self.clone();
        tokio::spawn(async move {
            if let Err(e) = app.request(request).await {
                app.notice(e);
            }
        });
    }

    async fn stay_connected(self) {
        loop {
            if let Ok((client, mut events)) = Client::connect(&socket_path()).await {
                if let Ok(Reply::Snapshot(snapshot)) = client.request(Request::Snapshot).await {
                    *self.client.lock().unwrap() = Some(client);
                    {
                        let mut state = self.state.lock().unwrap();
                        state.snapshot = Some(*snapshot);
                        state.connected = true;
                        state.settled = true;
                        state.logs.clear();
                    }
                    self.load_thread();
                    self.changed.notify_one();
                    while let Some(event) = events.recv().await {
                        self.state.lock().unwrap().apply(event);
                        self.changed.notify_one();
                    }
                }
            }
            *self.client.lock().unwrap() = None;
            {
                let mut state = self.state.lock().unwrap();
                state.connected = false;
                state.settled = true;
            }
            self.changed.notify_one();
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Redraws after changes, at most ten times a second, and each second for running clocks.
    async fn keep_drawing(self) {
        loop {
            let _ = tokio::time::timeout(Duration::from_secs(1), self.changed.notified()).await;
            self.draw();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn draw(&self) {
        let state = self.state.clone();
        let app = self.clone();
        self.ui(move |w| {
            let state = state.lock().unwrap();
            w.set_connected(state.connected);
            w.set_settled(state.settled);
            let Some(snapshot) = &state.snapshot else {
                return;
            };
            w.set_device(snapshot.device.as_str().into());
            w.set_version(snapshot.version.as_str().into());
            w.set_agent_version(snapshot.agent_version.as_str().into());
            let (phone, tone) = state.phone();
            w.set_phone(phone.into());
            w.set_phone_tone(tone.into());
            let names: Vec<slint::SharedString> = snapshot
                .projects
                .iter()
                .map(|p| p.name.as_str().into())
                .collect();
            if !w.get_projects().iter().eq(names.iter().cloned()) {
                w.set_projects(ModelRc::new(VecModel::from(names.clone())));
            }
            if w.get_project().is_empty() {
                w.set_project(names.first().cloned().unwrap_or_default());
            }
            let threads = state.threads();
            if !w.get_threads().iter().eq(threads.iter().cloned()) {
                w.set_threads(ModelRc::new(VecModel::from(threads)));
            }

            let turns = state.turns();
            let missing: Vec<String> = turns
                .iter()
                .filter(|j| j.screenshot_count > 0 && !state.shots.contains_key(&j.id))
                .map(|j| j.id.clone())
                .collect();
            if let Some(first) = turns.first() {
                w.set_project(first.project_id.as_str().into());
            }
            let title = turns
                .first()
                .map(|j| j.prompt.as_str())
                .or(state.chat().map(|c| c.prompt.as_str()))
                .and_then(|p| p.lines().next())
                .unwrap_or("New conversation");
            w.set_thread(state.thread.as_str().into());
            w.set_thread_title(title.into());
            w.set_project_locked(!turns.is_empty());
            w.set_busy(turns.last().is_some_and(|j| is_live(j.status)));
            w.set_hint(match state.chat() {
                Some(_) => {
                    "It was started in Antigravity. Choose its project, then send a message.".into()
                }
                None => Default::default(),
            });

            // Replace only rows that changed, so that open sections and text selections survive.
            let model = w.get_turns();
            let rows = model
                .as_any()
                .downcast_ref::<VecModel<TurnItem>>()
                .expect("set in main");
            let views = state.turn_views(Utc::now());
            let same_thread = rows.row_count() <= views.len()
                && rows
                    .iter()
                    .zip(&views)
                    .all(|(row, view)| row.id == view.item.id);
            if !same_thread {
                rows.set_vec(vec![]);
            }
            for (index, view) in views.into_iter().enumerate() {
                let mut item = view.item;
                let old = rows.row_data(index);
                item.shots = match &old {
                    Some(old) if old.shots.row_count() == view.shots.len() => old.shots.clone(),
                    _ => ModelRc::new(VecModel::from_iter(
                        view.shots.into_iter().map(slint::Image::from_rgba8),
                    )),
                };
                match old {
                    None => rows.push(item),
                    Some(old) if old != item => rows.set_row_data(index, item),
                    Some(_) => {}
                }
            }
            drop(state);
            for id in missing {
                app.load_shots(id);
            }
        });
    }

    fn load_shots(&self, id: String) {
        // Reserve the entry first, so that the next redraw does not ask again.
        self.state.lock().unwrap().shots.insert(id.clone(), vec![]);
        let app = self.clone();
        tokio::spawn(async move {
            if let Ok(Reply::Screenshots(shots)) =
                app.request(Request::Screenshots { id: id.clone() }).await
            {
                let images = shots.iter().filter_map(|s| decode(&s.data_uri)).collect();
                app.state.lock().unwrap().shots.insert(id, images);
                app.changed.notify_one();
            }
        });
    }

    /// Fetches the logs of the open conversation.
    fn load_thread(&self) {
        let ids: Vec<String> = {
            let state = self.state.lock().unwrap();
            state.turns().iter().map(|j| j.id.clone()).collect()
        };
        for id in ids {
            let app = self.clone();
            tokio::spawn(async move {
                if let Ok(Reply::Logs(logs)) = app.request(Request::Logs { id: id.clone() }).await {
                    let mut state = app.state.lock().unwrap();
                    let known = state.logs.entry(id).or_default();
                    // Lines that arrived while loading are newer than the reply.
                    let last = logs.last().map_or(0, |l| l.seq);
                    let newer: Vec<_> = known.drain(..).filter(|l| l.seq > last).collect();
                    *known = logs;
                    known.extend(newer);
                    app.changed.notify_one();
                }
            });
        }
    }

    fn open_thread(&self, id: String) {
        self.state.lock().unwrap().thread = id;
        self.load_thread();
        self.changed.notify_one();
    }

    fn send(&self, prompt: String, project: String, effort: String, base: String, clear: bool) {
        if prompt.trim().is_empty() {
            return;
        }
        let options = {
            let state = self.state.lock().unwrap();
            let turns = state.turns();
            JobOptions {
                effort: Some(effort),
                thread_id: turns.first().map(|j| j.thread_id().to_string()),
                parent_job_id: turns
                    .iter()
                    .rev()
                    .find(|j| j.resumable)
                    .map(|j| j.id.clone()),
                turn: turns.last().map_or(0, |j| j.options.turn) + 1,
                conversation_id: state.chat().map(|c| c.id.clone()),
                base: Some(base).filter(|b| !b.is_empty() && turns.is_empty()),
                ..Default::default()
            }
        };
        let app = self.clone();
        tokio::spawn(async move {
            let follow_up = options.thread_id.is_some();
            let request = Request::Submit {
                project,
                prompt,
                options,
            };
            match app.request(request).await {
                Ok(Reply::Submitted(id)) => {
                    app.ui(move |w| {
                        if clear {
                            w.invoke_clear_prompt();
                        }
                        w.set_base(Default::default());
                    });
                    if !follow_up {
                        app.open_thread(id);
                    }
                }
                Ok(_) => {}
                Err(e) => app.notice(e),
            }
        });
    }

    fn refresh_git(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let name = window.get_project().to_string();
        let project = {
            let state = self.state.lock().unwrap();
            let projects = state.snapshot.as_ref().map(|s| &s.projects);
            projects
                .and_then(|p| p.iter().find(|p| p.name == name))
                .cloned()
        };
        let Some(project) = project else { return };
        window.set_git_loading(true);
        let app = self.clone();
        tokio::spawn(async move {
            let (branches, commits) = tokio::join!(
                GitManager::get_branches_and_graph(&project.repo, &project.base_branch),
                GitManager::get_visual_git_graph(&project.repo, 80)
            );
            let error = branches
                .as_ref()
                .err()
                .or(commits.as_ref().err())
                .map(|e| e.to_string());
            let branches: Vec<_> = branches.map(|b| b.0).unwrap_or_default();
            let commits = commits.unwrap_or_default();
            app.ui(move |w| {
                w.set_git_loading(false);
                // A slower answer for another project must not replace the current one.
                if w.get_project() != name {
                    return;
                }
                if let Some(error) = error {
                    w.set_notice(error.into());
                }
                let branches: Vec<BranchItem> = branches.into_iter().map(branch_item).collect();
                let commits: Vec<GraphCommitItem> = commits.into_iter().map(commit_item).collect();
                let any = !commits.is_empty();
                w.set_branches(ModelRc::new(VecModel::from(branches)));
                w.set_commits(ModelRc::new(VecModel::from(commits)));
                if any {
                    w.invoke_select_commit(0);
                }
            });
        });
    }

    fn select_commit(&self, index: usize) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(commit) = window.get_commits().row_data(index) else {
            return;
        };
        let name = window.get_project();
        let repo = {
            let state = self.state.lock().unwrap();
            let projects = state.snapshot.as_ref().map(|s| &s.projects);
            projects
                .and_then(|p| p.iter().find(|p| name == p.name.as_str()))
                .map(|p| p.repo.clone())
        };
        let Some(repo) = repo.filter(|_| commit.diff_preview.is_empty()) else {
            return;
        };
        let app = self.clone();
        let sha = commit.sha.to_string();
        tokio::spawn(async move {
            let Ok((stat, patch)) = GitManager::get_commit_diff(&repo, &sha).await else {
                return;
            };
            app.ui(move |w| {
                let commits = w.get_commits();
                if let Some(mut commit) = commits.row_data(index).filter(|c| c.sha == sha) {
                    commit.diff_stat = stat.into();
                    commit.diff_preview = patch.into();
                    commits.set_row_data(index, commit);
                }
            });
        });
    }

    fn connect_callbacks(&self, window: &AppWindow) {
        let app = self.clone();
        window.on_select_thread(move |id| app.open_thread(id.into()));
        window.on_select_project(|_| {});
        let app = self.clone();
        window.on_send(move |prompt| {
            if let Some(w) = app.window.upgrade() {
                let (project, effort, base) = (w.get_project(), w.get_effort(), w.get_base());
                app.send(
                    prompt.into(),
                    project.into(),
                    effort.into(),
                    base.into(),
                    true,
                );
            }
        });
        let app = self.clone();
        window.on_retry(move |id| {
            let job = {
                let state = app.state.lock().unwrap();
                state.jobs().iter().find(|j| id == j.id.as_str()).cloned()
            };
            if let Some(job) = job {
                let effort = job.options.effort.unwrap_or_else(|| "medium".into());
                app.send(job.prompt, job.project_id, effort, String::new(), false);
            }
        });
        let app = self.clone();
        window.on_stop(move |id| {
            let mut state = app.state.lock().unwrap();
            let jobs = state.snapshot.iter_mut().flat_map(|s| &mut s.jobs);
            for job in jobs.filter(|j| id == j.id.as_str()) {
                job.cancel_requested = true;
            }
            drop(state);
            app.changed.notify_one();
            app.fire(Request::Cancel { id: id.into() });
        });
        let app = self.clone();
        window.on_decide(move |id, granted| {
            app.fire(Request::Decide {
                id: id.into(),
                granted,
            })
        });
        let app = self.clone();
        window.on_stop_preview(move |id| app.fire(Request::StopPreview { id: id.into() }));
        let app = self.clone();
        window.on_open_url(move |url| {
            if !url.starts_with("http") {
                return;
            }
            if let Err(e) = tokio::process::Command::new("xdg-open")
                .arg(url.as_str())
                .spawn()
            {
                app.notice(format!("Could not open the browser: {e}"));
            }
        });
        let app = self.clone();
        window.on_start_daemon(move || {
            let app = app.clone();
            tokio::spawn(async move {
                let start = tokio::process::Command::new("systemctl")
                    .args(["--user", "start", "tetherd"])
                    .output()
                    .await;
                let error = match start {
                    Ok(out) if out.status.success() => return,
                    Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
                    Err(e) => e.to_string(),
                };
                app.notice(format!("Could not start the daemon: {error}"));
            });
        });
        let app = self.clone();
        window.set_selftest("Not tested in this session".into());
        window.on_run_selftest(move || {
            let app = app.clone();
            app.ui(|w| w.set_selftest("Testing…".into()));
            tokio::spawn(async move {
                let result = match app.request(Request::Selftest).await {
                    Ok(_) => "Passed. Your files, keys and session are out of reach.".to_string(),
                    Err(e) => format!("Failed: {e}"),
                };
                app.ui(move |w| w.set_selftest(result.into()));
            });
        });
        let app = self.clone();
        window.on_refresh_git(move || app.refresh_git());
        let app = self.clone();
        window.on_select_commit(move |index| app.select_commit(index as usize));
    }
}

fn branch_item(b: tether_git::BranchInfo) -> BranchItem {
    BranchItem {
        name: b.name.into(),
        short_sha: b.short_sha.into(),
        author: b.author.into(),
        time_ago: b.time_ago.into(),
        commit_msg: b.commit_msg.into(),
        is_base: b.is_base,
        has_worktree: b.has_worktree,
        worktree_path: b.worktree_path.into(),
        diff_summary: b.diff_summary.into(),
        diff_preview: b.diff_preview.into(),
        tree_node: b.tree_node.into(),
    }
}

/// Shortens the job id in `tether/<job id>`.
fn short_ref(name: &str) -> String {
    match name.split_once("tether/") {
        Some((_, id)) if id.len() > 8 => {
            format!("tether/{}", id.chars().take(8).collect::<String>())
        }
        _ => name.into(),
    }
}

fn commit_item(n: tether_git::GitGraphNode) -> GraphCommitItem {
    let initials: String = n
        .author
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let target = [n.has_merge_from, n.has_fork_to]
        .into_iter()
        .find(|t| *t >= 0);
    let (left, right) = target.map_or((0, 0), |t| (n.col.min(t), n.col.max(t)));
    let track = |bit: i32| n.tracks_mask & (1 << bit) != 0;
    GraphCommitItem {
        author_initials: initials.into(),
        track0: track(0),
        track1: track(1),
        track2: track(2),
        track3: track(3),
        track4: track(4),
        has_connector: target.is_some(),
        connector_x: 10 + left * 14,
        connector_w: (right - left) * 14,
        sha: n.sha.into(),
        short_sha: n.short_sha.into(),
        author: n.author.into(),
        time_ago: n.time_ago.into(),
        message: n.message.into(),
        ref_badge: short_ref(&n.ref_badge).into(),
        branches_count: n.branches_count,
        all_branches: n.all_branches.into(),
        is_head: n.is_head,
        is_merge: n.is_merge,
        track_col: n.col,
        color_idx: n.color_idx,
        diff_stat: n.diff_stat.into(),
        diff_preview: n.diff_preview.into(),
    }
}
