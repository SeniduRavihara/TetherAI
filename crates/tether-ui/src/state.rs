//! Turns daemon data into what the window shows. Nothing here touches the window.
use crate::ThreadItem;
use chrono::{DateTime, Local, Utc};
use std::collections::HashMap;
use tether_core::job::{Job, JobStatus, LogEvent, LogKind};
use tether_core::session::{truncate_chars, AgChatDetails};
use tether_ipc::{Event, RemoteState, Snapshot};

pub type Pixels = slint::SharedPixelBuffer<slint::Rgba8Pixel>;

/// Marks a chat that was started in Antigravity rather than in Tether.
const CHAT: &str = "chat:";

#[derive(Default)]
pub struct State {
    pub snapshot: Option<Snapshot>,
    pub connected: bool,
    /// True once the first connection attempt has an answer.
    pub settled: bool,
    /// Empty while a new conversation is being written.
    pub thread: String,
    pub logs: HashMap<String, Vec<LogEvent>>,
    pub shots: HashMap<String, Vec<Pixels>>,
}

/// One turn, in a form that can cross threads.
pub struct TurnView {
    pub item: crate::TurnItem,
    pub shots: Vec<Pixels>,
}

impl State {
    pub fn jobs(&self) -> &[Job] {
        self.snapshot.as_ref().map_or(&[], |s| &s.jobs)
    }

    pub fn apply(&mut self, event: Event) {
        let Some(snapshot) = &mut self.snapshot else {
            return;
        };
        match event {
            Event::Job(job) => match snapshot.jobs.iter_mut().find(|j| j.id == job.id) {
                Some(old) => *old = *job,
                None => snapshot.jobs.insert(0, *job),
            },
            Event::Log { job_id, event } => {
                let logs = self.logs.entry(job_id).or_default();
                if logs.last().is_none_or(|l| l.seq < event.seq) {
                    logs.push(event);
                }
            }
            Event::Remote(remote) => snapshot.remote = remote,
        }
    }

    /// Oldest first.
    pub fn turns(&self) -> Vec<&Job> {
        let mut turns: Vec<_> = self
            .jobs()
            .iter()
            .filter(|j| j.thread_id() == self.thread)
            .collect();
        turns.sort_by_key(|j| (j.options.turn, j.created_at));
        turns
    }

    /// The Antigravity chat that is open, when it has no Tether turns yet.
    pub fn chat(&self) -> Option<&AgChatDetails> {
        let id = self.thread.strip_prefix(CHAT)?;
        self.snapshot.as_ref()?.chats.iter().find(|c| c.id == id)
    }

    pub fn threads(&self) -> Vec<ThreadItem> {
        let mut seen: Vec<&str> = Vec::new();
        let mut items = Vec::new();
        for job in self.jobs() {
            let id = job.thread_id();
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let first = self
                .jobs()
                .iter()
                .filter(|j| j.thread_id() == id)
                .min_by_key(|j| (j.options.turn, j.created_at))
                .unwrap_or(job);
            let tone = match job.status {
                s if is_live(s) => "live",
                JobStatus::AwaitingApproval => "waiting",
                JobStatus::Failed | JobStatus::TimedOut | JobStatus::Rejected => "bad",
                _ => "",
            };
            items.push(ThreadItem {
                id: id.into(),
                title: one_line(&first.prompt).into(),
                detail: format!("{} · {}", job.project_id, when(job.created_at)).into(),
                tone: tone.into(),
            });
        }
        let known: Vec<_> = self
            .jobs()
            .iter()
            .filter_map(|j| j.agy_conversation_id.as_deref())
            .collect();
        for chat in self.snapshot.iter().flat_map(|s| &s.chats) {
            if known.contains(&chat.id.as_str()) {
                continue;
            }
            let time = DateTime::parse_from_rfc3339(&chat.created_at)
                .map(|t| format!(" · {}", when(t.into())))
                .unwrap_or_default();
            items.push(ThreadItem {
                id: format!("{CHAT}{}", chat.id).into(),
                title: one_line(&chat.prompt).into(),
                detail: format!("Antigravity{time}").into(),
                tone: "".into(),
            });
        }
        items
    }

    pub fn turn_views(&self, now: DateTime<Utc>) -> Vec<TurnView> {
        let turns = self.turns();
        let last = turns.last().map(|j| j.id.as_str());
        turns
            .iter()
            .map(|job| {
                let logs = self.logs.get(&job.id).map_or(&[][..], Vec::as_slice);
                TurnView {
                    item: turn_item(job, logs, now, last == Some(job.id.as_str())),
                    shots: self.shots.get(&job.id).cloned().unwrap_or_default(),
                }
            })
            .collect()
    }

    pub fn phone(&self) -> (String, &'static str) {
        match self.snapshot.as_ref().map(|s| &s.remote) {
            Some(RemoteState::Connected) => ("Phone access is on".into(), "ok"),
            Some(RemoteState::Off(reason)) => (reason.clone(), ""),
            Some(RemoteState::Error(e)) => (format!("Phone access failed: {e}"), "bad"),
            _ => ("Connecting to your phone…".into(), "live"),
        }
    }
}

pub fn is_live(status: JobStatus) -> bool {
    !status.is_terminal() && status != JobStatus::AwaitingApproval
}

fn one_line(text: &str) -> String {
    truncate_chars(text.trim().lines().next().unwrap_or_default(), 90)
}

fn when(time: DateTime<Utc>) -> String {
    let time = time.with_timezone(&Local);
    if time.date_naive() == Local::now().date_naive() {
        time.format("%H:%M").to_string()
    } else {
        time.format("%-d %b").to_string()
    }
}

fn label(status: JobStatus) -> (&'static str, &'static str) {
    match status {
        JobStatus::Queued => ("Queued", "live"),
        JobStatus::Preparing => ("Preparing", "live"),
        JobStatus::Running => ("Working", "live"),
        JobStatus::Verifying => ("Building preview", "live"),
        JobStatus::Publishing => ("Pushing", "live"),
        JobStatus::AwaitingApproval => ("Needs your approval", "waiting"),
        JobStatus::Succeeded => ("Done", "ok"),
        JobStatus::SucceededNoPush => ("Saved on this computer", "ok"),
        JobStatus::Failed => ("Failed", "bad"),
        JobStatus::Canceled => ("Canceled", ""),
        JobStatus::Rejected => ("Not started", "bad"),
        JobStatus::TimedOut => ("Timed out", "bad"),
    }
}

/// The window has no Markdown view, so drop the marks that only add noise.
fn plain(markdown: &str) -> String {
    markdown.replace("**", "").replace('`', "")
}

/// Removes the notes the agent leaves for Tether.
fn without_markers(text: &str) -> String {
    text.replace("[ACTION:PREVIEW]", "")
        .replace("[ACTION:NEW_CHAT]", "")
        .trim_end()
        .into()
}

/// One step per line. An answer is stored in pieces that can end inside a word, so those join up.
fn activity(logs: &[LogEvent]) -> String {
    let mut all = String::new();
    let mut in_text = false;
    for log in logs {
        let text = log.kind == LogKind::Text;
        if !(all.is_empty() || all.ends_with('\n') || (text && in_text)) {
            all.push('\n');
        }
        all.push_str(&log.text);
        in_text = text;
    }
    without_markers(&all)
}

fn turn_item(job: &Job, logs: &[LogEvent], now: DateTime<Utc>, last: bool) -> crate::TurnItem {
    let (status, tone) = label(job.status);
    let live = is_live(job.status);
    let streamed = || {
        let text: String = logs
            .iter()
            .filter(|l| l.kind == LogKind::Text)
            .map(|l| l.text.as_str())
            .collect();
        without_markers(&text)
    };
    let answer = match &job.summary {
        Some(summary) => summary.clone(),
        None if live => streamed(),
        None => String::new(),
    };
    let step = logs.iter().rev().find(|l| l.kind != LogKind::Text);
    let elapsed = job.started_at.map(|start| {
        let seconds = (job.finished_at.unwrap_or(now) - start)
            .num_seconds()
            .max(0);
        match seconds {
            0..60 => format!("{seconds}s"),
            _ => format!("{}m {}s", seconds / 60, seconds % 60),
        }
    });
    let diff = job.diff_stat.as_ref().filter(|d| d.files_changed > 0);
    let failed = matches!(
        job.status,
        JobStatus::Failed | JobStatus::TimedOut | JobStatus::Rejected | JobStatus::Canceled
    );
    let text = |value: &Option<String>| value.clone().unwrap_or_default().into();
    crate::TurnItem {
        id: job.id.as_str().into(),
        prompt: job.prompt.as_str().into(),
        status: status.into(),
        tone: tone.into(),
        elapsed: elapsed.unwrap_or_default().into(),
        live,
        stopping: job.cancel_requested,
        answer: plain(&answer).into(),
        step: step.map_or("Getting started…", |l| &l.text).into(),
        error: match &job.error {
            Some(error) if job.status != JobStatus::Canceled => error.message.as_str().into(),
            _ => Default::default(),
        },
        changes: diff
            .map(|d| {
                let files = if d.files_changed == 1 {
                    "file"
                } else {
                    "files"
                };
                format!(
                    "{} {files} changed, +{} −{}",
                    d.files_changed, d.insertions, d.deletions
                )
            })
            .unwrap_or_default()
            .into(),
        patch: diff.map_or_else(Default::default, |d| text(&d.patch_preview)),
        branch: text(&job.branch),
        preview: text(&job.preview_url),
        local_preview: text(&job.local_preview_url),
        approval: job.status == JobStatus::AwaitingApproval,
        retry: last && failed,
        activity: activity(logs).into(),
        shots: Default::default(),
    }
}

pub fn decode(data_uri: &str) -> Option<Pixels> {
    use base64::Engine as _;
    let data = data_uri.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let image = image::load_from_memory(&bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Some(Pixels::clone_from_slice(image.as_raw(), width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::job::JobOptions;

    fn state(jobs: Vec<Job>) -> State {
        State {
            connected: true,
            snapshot: Some(Snapshot {
                device: "laptop".into(),
                version: "1".into(),
                agent_version: "1".into(),
                remote: RemoteState::Connected,
                projects: vec![],
                jobs,
                chats: vec![AgChatDetails {
                    id: "old".into(),
                    prompt: "පරණ කතාව".into(),
                    ..Default::default()
                }],
            }),
            ..Default::default()
        }
    }

    #[test]
    fn turns_are_grouped_and_follow_updates() {
        let mut first = Job::new("app", "First\nmore", JobOptions::default());
        first.status = JobStatus::Succeeded;
        first.options.turn = 1;
        let mut second = Job::new("app", "Second", JobOptions::default());
        second.options.thread_id = Some(first.id.clone());
        second.options.turn = 2;
        let mut state = state(vec![second.clone(), first.clone()]);
        let threads = state.threads();
        assert_eq!(threads.len(), 2);
        assert_eq!(
            (threads[0].title.as_str(), threads[0].tone.as_str()),
            ("First", "live")
        );
        assert!(threads[1].id.starts_with(CHAT));

        state.thread = first.id.clone();
        for (seq, kind, text) in [
            (1, LogKind::Text, "Hello "),
            (2, LogKind::Tool, "run: ls"),
            (2, LogKind::Tool, "repeated"),
            (3, LogKind::Text, "**the"),
            (4, LogKind::Text, "re** [ACTION:PREVIEW]"),
        ] {
            state.apply(Event::Log {
                job_id: second.id.clone(),
                event: LogEvent {
                    seq,
                    ts: Utc::now(),
                    kind,
                    text: text.into(),
                    tool_name: None,
                },
            });
        }
        let turns = state.turn_views(Utc::now());
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].item.answer, "Hello there");
        assert_eq!(turns[1].item.step, "run: ls");
        assert_eq!(turns[1].item.activity, "Hello \nrun: ls\n**there**");
        assert!(turns[1].item.live && !turns[1].item.retry);

        second.status = JobStatus::Failed;
        state.apply(Event::Job(Box::new(second)));
        let turns = state.turn_views(Utc::now());
        assert!(turns[1].item.retry && !turns[0].item.retry);
    }
}
