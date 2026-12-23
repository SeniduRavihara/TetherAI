use crate::value::{decode_fields, encode, encode_fields};
use gcp_auth::{CustomServiceAccount, TokenProvider};
use reqwest::{Method, StatusCode};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::Duration;
use tether_core::error::{Result, TetherError};
use tether_core::job::{Job, JobSource, LogEvent, Screenshot};
use tether_core::session::truncate_chars;
use tracing::warn;

/// Fields the daemon writes. The phone owns `approval` and `cancelRequested`.
const JOB_FIELDS: [&str; 16] = [
    "status",
    "startedAt",
    "finishedAt",
    "branch",
    "baseBranch",
    "baseCommit",
    "headCommit",
    "summary",
    "diffStat",
    "previewUrl",
    "localPreviewUrl",
    "screenshotCount",
    "resumable",
    "usage",
    "error",
    "deviceId",
];

/// What the owner has asked for on the phone.
#[derive(Debug, Default, PartialEq)]
pub struct Decision {
    pub cancel: bool,
    pub approval: Option<bool>,
}

pub struct FirebaseClient {
    base: String,
    project: String,
    /// `None` with the local emulator.
    auth: Option<CustomServiceAccount>,
    http: reqwest::Client,
}

fn network(e: impl std::fmt::Display) -> TetherError {
    TetherError::Network(e.to_string())
}

fn refused(status: StatusCode, answer: &Value) -> TetherError {
    let message = answer
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("no details");
    network(format!("Firestore refused ({status}): {message}"))
}

impl FirebaseClient {
    pub fn new(project_id: &str, service_account: &Path) -> Result<Self> {
        let documents = format!("v1/projects/{project_id}/databases/(default)/documents");
        let (base, auth) = match std::env::var("FIRESTORE_EMULATOR_HOST") {
            Ok(host) => (format!("http://{host}/{documents}"), None),
            Err(_) => {
                let auth = CustomServiceAccount::from_file(service_account)
                    .map_err(|e| TetherError::Config(format!("Service account: {e}")))?;
                (
                    format!("https://firestore.googleapis.com/{documents}"),
                    Some(auth),
                )
            }
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(network)?;
        Ok(Self {
            base,
            project: project_id.into(),
            auth,
            http,
        })
    }

    async fn token(&self) -> Result<String> {
        match &self.auth {
            None => Ok("owner".into()),
            Some(auth) => auth
                .token(&[
                    "https://www.googleapis.com/auth/datastore",
                    "https://www.googleapis.com/auth/firebase.messaging",
                ])
                .await
                .map(|t| t.as_str().to_string())
                .map_err(network),
        }
    }

    /// Sends a request, repeating it after network trouble, throttling and server errors.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value)> {
        let mut wait = Duration::from_millis(400);
        for attempt in 1.. {
            let mut request = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .query(query)
                .bearer_auth(self.token().await?);
            if let Some(body) = body {
                request = request.json(body);
            }
            let error = match request.send().await {
                Ok(r) if r.status().is_server_error() || r.status() == 429 => {
                    network(format!("Firestore answered {}", r.status()))
                }
                Ok(response) => {
                    let status = response.status();
                    return Ok((status, response.json().await.unwrap_or(Value::Null)));
                }
                Err(e) => network(e.without_url()),
            };
            if attempt == 4 {
                return Err(error);
            }
            warn!("{error}. Trying again");
            tokio::time::sleep(wait).await;
            wait *= 3;
        }
        unreachable!()
    }

    async fn expect(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let (status, value) = self.send(method, path, query, body).await?;
        if status.is_success() {
            return Ok(value);
        }
        Err(refused(status, &value))
    }

    async fn set(&self, path: &str, document: Value) -> Result<()> {
        let fields = encode_fields(document.as_object().unwrap_or(&Map::new()));
        let body = json!({ "fields": fields });
        self.expect(Method::PATCH, path, &[], Some(&body))
            .await
            .map(drop)
    }

    /// `ownerUid` is what the security rules use to decide who may use this computer.
    pub async fn send_heartbeat(
        &self,
        device: &str,
        owner: &str,
        status: &str,
        agent_version: &str,
        projects: &[String],
    ) -> Result<()> {
        let document = json!({
            "name": device,
            "ownerUid": owner,
            "status": status,
            "version": env!("CARGO_PKG_VERSION"),
            "agyVersion": agent_version,
            "lastSeen": chrono::Utc::now().to_rfc3339(),
            "projects": projects,
        });
        self.set(&format!("/devices/{device}"), document).await
    }

    /// Queued jobs that this computer's owner created. Anyone else's are never read.
    pub async fn queued_jobs(&self, device: &str, owner: &str) -> Result<Vec<Job>> {
        if owner.is_empty() {
            return Ok(vec![]);
        }
        let filter = |field: &str, value: &str| {
            json!({ "fieldFilter": {
                "field": { "fieldPath": field }, "op": "EQUAL", "value": encode(&json!(value))
            }})
        };
        let query = json!({ "structuredQuery": {
            "from": [{ "collectionId": "jobs" }],
            "where": { "compositeFilter": { "op": "AND", "filters": [
                filter("deviceId", device), filter("ownerUid", owner), filter("status", "queued")
            ]}},
            "limit": 20
        }});
        let rows = self
            .expect(Method::POST, ":runQuery", &[], Some(&query))
            .await?;
        let mut jobs: Vec<Job> = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| parse_job(row.get("document")?))
            .filter(|job| job.owner_uid == owner && job.device_id == device)
            .collect();
        jobs.sort_by_key(|job| job.created_at);
        Ok(jobs)
    }

    /// True when this daemon took the job. The version check makes a double claim impossible.
    pub async fn claim_job(&self, id: &str) -> Result<bool> {
        let path = format!("/jobs/{id}");
        let document = self.expect(Method::GET, &path, &[], None).await?;
        if document
            .pointer("/fields/status/stringValue")
            .and_then(Value::as_str)
            != Some("queued")
        {
            return Ok(false);
        }
        let commit = json!({ "writes": [{
            "update": {
                "name": document["name"],
                "fields": { "status": encode(&json!("preparing")) }
            },
            "updateMask": { "fieldPaths": ["status"] },
            "currentDocument": { "updateTime": document["updateTime"] }
        }]});
        let (status, answer) = self
            .send(Method::POST, ":commit", &[], Some(&commit))
            .await?;
        let reason = answer.pointer("/error/status").and_then(Value::as_str);
        match reason {
            _ if status.is_success() => Ok(true),
            // Another daemon changed the job first.
            Some("FAILED_PRECONDITION" | "ABORTED") => Ok(false),
            _ => Err(refused(status, &answer)),
        }
    }

    /// Writes the daemon's view of a job. Fields without a value are removed.
    pub async fn write_job(&self, job: &Job) -> Result<()> {
        let mut job = job.clone();
        job.summary = job.summary.map(|s| truncate_chars(&s, 60_000));
        if let Some(diff) = &mut job.diff_stat {
            diff.patch_preview = diff
                .patch_preview
                .take()
                .map(|p| truncate_chars(&p, 20_000));
        }
        let mut document = serde_json::to_value(&job)?;
        if let Some(map) = document.as_object_mut() {
            map.retain(|key, _| JOB_FIELDS.contains(&key.as_str()));
        }
        let body = json!({ "fields": encode_fields(document.as_object().unwrap_or(&Map::new())) });
        let mut query = vec![("currentDocument.exists", "true")];
        query.extend(JOB_FIELDS.map(|field| ("updateMask.fieldPaths", field)));
        self.expect(
            Method::PATCH,
            &format!("/jobs/{}", job.id),
            &query,
            Some(&body),
        )
        .await
        .map(drop)
    }

    pub async fn append_log(&self, job_id: &str, event: &LogEvent) -> Result<()> {
        let mut event = event.clone();
        event.text = truncate_chars(&event.text, 20_000);
        let path = format!("/jobs/{job_id}/logs/{}", event.seq);
        self.set(&path, serde_json::to_value(event)?).await
    }

    pub async fn save_screenshot(
        &self,
        job_id: &str,
        index: usize,
        shot: &Screenshot,
    ) -> Result<()> {
        let path = format!("/jobs/{job_id}/screenshots/{index}");
        self.set(&path, serde_json::to_value(shot)?).await
    }

    /// Notifies every phone where the owner allowed notifications.
    pub async fn notify(&self, owner: &str, title: &str, body: &str, thread: &str) -> Result<()> {
        let tokens = format!("/users/{owner}/tokens");
        let list = self.expect(Method::GET, &tokens, &[], None).await?;
        // There is no messaging emulator, so stop here when testing.
        if self.auth.is_none() {
            return Ok(());
        }
        let url = format!(
            "https://fcm.googleapis.com/v1/projects/{}/messages:send",
            self.project
        );
        for document in list["documents"].as_array().into_iter().flatten() {
            let fields = decode_fields(&document["fields"]);
            let (Some(token), Some(name)) = (fields["token"].as_str(), document["name"].as_str())
            else {
                continue;
            };
            let message = json!({ "message": {
                "token": token,
                "data": { "title": title, "body": truncate_chars(body, 160), "thread": thread },
                "webpush": { "headers": { "Urgency": "high", "TTL": "3600" } },
            }});
            let response = self
                .http
                .post(&url)
                .bearer_auth(self.token().await?)
                .json(&message)
                .send()
                .await
                .map_err(|e| network(e.without_url()))?;
            match response.status() {
                status if status.is_success() => {}
                // The app was removed from that phone, or its address changed.
                StatusCode::NOT_FOUND => {
                    let id = name.rsplit('/').next().unwrap_or_default();
                    self.expect(Method::DELETE, &format!("{tokens}/{id}"), &[], None)
                        .await?;
                }
                status => warn!("A notification was refused ({status})"),
            }
        }
        Ok(())
    }

    pub async fn decision(&self, job_id: &str) -> Result<Decision> {
        let query = [
            ("mask.fieldPaths", "cancelRequested"),
            ("mask.fieldPaths", "approval"),
        ];
        let document = self
            .expect(Method::GET, &format!("/jobs/{job_id}"), &query, None)
            .await?;
        let fields = decode_fields(&document["fields"]);
        Ok(Decision {
            cancel: fields["cancelRequested"] == true,
            approval: fields.pointer("/approval/granted").and_then(Value::as_bool),
        })
    }
}

fn parse_job(document: &Value) -> Option<Job> {
    let id = document["name"].as_str()?.rsplit('/').next()?;
    let mut fields = decode_fields(&document["fields"]);
    fields["id"] = json!(id);
    let mut job: Job = serde_json::from_value(fields)
        .inspect_err(|e| warn!("Skipping unreadable job {id}: {e}"))
        .ok()?;
    job.source = JobSource::Remote;
    // Only a local client may pick an arbitrary conversation or starting commit.
    job.options.conversation_id = None;
    job.options.base = None;
    Some(job)
}
