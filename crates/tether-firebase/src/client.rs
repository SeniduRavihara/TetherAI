use crate::value::*;
use gcp_auth::{CustomServiceAccount, TokenProvider};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use tether_core::error::{Result, TetherError};
use tether_core::job::{ApprovalState, DiffStat, Job, JobOptions, JobStatus, TokenUsage};
use tracing::{debug, error};

pub struct FirebaseClient {
    project_id: String,
    auth: Arc<CustomServiceAccount>,
    http: reqwest::Client,
}

impl FirebaseClient {
    pub fn new(project_id: String, service_account_path: &Path) -> Result<Self> {
        let auth = CustomServiceAccount::from_file(service_account_path)
            .map_err(|e| TetherError::Config(format!("Failed to load service account: {e}")))?;

        Ok(Self {
            project_id,
            auth: Arc::new(auth),
            http: reqwest::Client::new(),
        })
    }

    pub async fn get_token(&self) -> Result<String> {
        let token = self
            .auth
            .token(&["https://www.googleapis.com/auth/datastore"])
            .await
            .map_err(|e| TetherError::Config(format!("Failed to obtain GCP OAuth token: {e}")))?;
        Ok(token.as_str().to_string())
    }

    fn base_url(&self) -> String {
        format!(
            "https://firestore.googleapis.com/v1/projects/{}/databases/(default)/documents",
            self.project_id
        )
    }

    pub async fn send_heartbeat(
        &self,
        device_id: &str,
        status: &str,
        version: &str,
        agy_version: &str,
        projects: &[String],
    ) -> Result<()> {
        let token = self.get_token().await?;
        let url = format!("{}/devices/{}", self.base_url(), device_id);

        let proj_values: Vec<Value> = projects.iter().map(|p| string_val(p)).collect();

        let fields = json!({
            "fields": {
                "name": string_val(device_id),
                "status": string_val(status),
                "version": string_val(version),
                "agyVersion": string_val(agy_version),
                "lastSeen": timestamp_now(),
                "projects": array_val(proj_values)
            }
        });

        let resp = self
            .http
            .patch(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&fields)
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            let err = resp.text().await.unwrap_or_default();
            error!("Firestore heartbeat error: {}", err);
            return Err(TetherError::Config(format!("Heartbeat failed: {err}")));
        }

        debug!("Heartbeat sent successfully for {}", device_id);
        Ok(())
    }

    pub async fn fetch_queued_jobs(&self, device_id: &str) -> Result<Vec<Job>> {
        let token = self.get_token().await?;
        let url = format!("{}:runQuery", self.base_url());

        let query = json!({
            "structuredQuery": {
                "from": [{ "collectionId": "jobs" }],
                "where": {
                    "fieldFilter": {
                        "field": { "fieldPath": "deviceId" },
                        "op": "EQUAL",
                        "value": string_val(device_id)
                    }
                }
            }
        });

        let resp = self
            .http
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&query)
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            let err = resp.text().await.unwrap_or_default();
            return Err(TetherError::Config(format!("Query failed: {err}")));
        }

        let results: Vec<Value> = resp
            .json()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        let mut jobs = Vec::new();

        for item in results {
            if let Some(doc) = item.get("document") {
                let name = doc.get("name").and_then(|n| n.as_str()).unwrap_or("");
                let job_id = name.split('/').last().unwrap_or("").to_string();
                let fields = doc.get("fields");

                if let Some(f) = fields {
                    let status_str = f.get("status").and_then(extract_string).unwrap_or_default();
                    if status_str != "queued" {
                        continue;
                    }

                    let prompt = f.get("prompt").and_then(extract_string).unwrap_or_default();
                    let project_id = f.get("projectId").and_then(extract_string).unwrap_or_default();
                    let owner_uid = f.get("ownerUid").and_then(extract_string).unwrap_or_default();
                    let cancel_req = f.get("cancelRequested").and_then(extract_bool).unwrap_or(false);

                    let mut options = JobOptions::default();
                    if let Some(opts) = f.get("options").and_then(|o| o.get("mapValue")).and_then(|m| m.get("fields")) {
                        options.thread_id = opts.get("threadId").and_then(extract_string);
                        options.parent_job_id = opts.get("parentJobId").and_then(extract_string);
                        if let Some(effort) = opts.get("effort").and_then(extract_string) {
                            options.effort = Some(effort);
                        }
                        if let Some(model) = opts.get("model").and_then(extract_string) {
                            options.model = Some(model);
                        }
                    }

                    jobs.push(Job {
                        id: job_id,
                        owner_uid,
                        device_id: device_id.to_string(),
                        project_id,
                        prompt,
                        options,
                        status: JobStatus::Queued,
                        created_at: chrono::Utc::now(),
                        started_at: None,
                        finished_at: None,
                        branch: None,
                        base_branch: None,
                        base_commit: None,
                        head_commit: None,
                        summary: None,
                        diff_stat: None,
                        preview_url: None,
                        screenshots: vec![],
                        usage: None,
                        error: None,
                        approval: None,
                        cancel_requested: cancel_req,
                        agy_conversation_id: None,
                    });
                }
            }
        }

        Ok(jobs)
    }

    pub async fn claim_job(&self, job_id: &str) -> Result<bool> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}?updateMask.fieldPaths=status&updateMask.fieldPaths=startedAt", self.base_url(), job_id);

        let doc: Value = self.http.get(format!("{}/jobs/{}", self.base_url(), job_id))
            .bearer_auth(&token).send().await.and_then(|r| r.error_for_status())
            .map_err(|e| TetherError::Network(e.to_string()))?
            .json().await.map_err(|e| TetherError::Network(e.to_string()))?;
        if doc.pointer("/fields/status/stringValue").and_then(Value::as_str) != Some("queued") {
            return Ok(false);
        }
        let version = doc["updateTime"].as_str().ok_or_else(|| TetherError::Config("Missing job version".into()))?;
        let payload = json!({
            "fields": {
                "status": string_val("preparing"),
                "startedAt": timestamp_now()
            }
        });

        let resp = self
            .http
            .patch(&url)
            .query(&[("currentDocument.updateTime", version)])
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        Ok(resp.status().is_success())
    }

    pub async fn update_job_status(&self, job_id: &str, status: &str) -> Result<()> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}?updateMask.fieldPaths=status", self.base_url(), job_id);

        let payload = json!({
            "fields": {
                "status": string_val(status)
            }
        });

        let resp = self
            .http
            .patch(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            let err = resp.text().await.unwrap_or_default();
            return Err(TetherError::Network(format!("Failed to update job status: {err}")));
        }

        Ok(())
    }

    pub async fn append_log(
        &self,
        job_id: &str,
        seq: u64,
        kind: &str,
        text: &str,
        tool_name: Option<&str>,
    ) -> Result<()> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}/logs/{}", self.base_url(), job_id, seq);

        let mut fields_map = serde_json::Map::new();
        fields_map.insert("seq".into(), int_val(seq as i64));
        fields_map.insert("kind".into(), string_val(kind));
        fields_map.insert("text".into(), string_val(text));
        fields_map.insert("ts".into(), timestamp_now());

        if let Some(tool) = tool_name {
            fields_map.insert("toolName".into(), string_val(tool));
        }

        let payload = json!({ "fields": fields_map });

        let _ = self
            .http
            .patch(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&payload)
            .send()
            .await;

        Ok(())
    }

    pub async fn complete_job(
        &self,
        job_id: &str,
        final_status: &str,
        summary: Option<&str>,
        branch: Option<&str>,
        diff_stat: Option<&DiffStat>,
        usage: Option<&TokenUsage>,
        preview_url: Option<&str>,
        local_preview_url: Option<&str>,
    ) -> Result<()> {
        let token = self.get_token().await?;
        let mut mask_fields = vec![
            "status",
            "finishedAt",
        ];

        let mut fields = json!({
            "status": string_val(final_status),
            "finishedAt": timestamp_now(),
        });

        if let Some(s) = summary {
            fields["summary"] = string_val(s);
            mask_fields.push("summary");
        }

        if let Some(b) = branch {
            fields["branch"] = string_val(b);
            mask_fields.push("branch");
        }

        if let Some(p) = preview_url {
            fields["previewUrl"] = string_val(p);
            mask_fields.push("previewUrl");
        }

        if let Some(lp) = local_preview_url {
            fields["localPreviewUrl"] = string_val(lp);
            mask_fields.push("localPreviewUrl");
        }

        if let Some(diff) = diff_stat {
            let mut diff_fields = serde_json::Map::new();
            diff_fields.insert("filesChanged".into(), int_val(diff.files_changed as i64));
            diff_fields.insert("insertions".into(), int_val(diff.insertions as i64));
            diff_fields.insert("deletions".into(), int_val(diff.deletions as i64));
            if let Some(ref preview) = diff.patch_preview {
                diff_fields.insert("patchPreview".into(), string_val(preview));
            }
            fields["diffStat"] = map_val(diff_fields);
            mask_fields.push("diffStat");
        }

        if let Some(u) = usage {
            let mut usage_fields = serde_json::Map::new();
            usage_fields.insert("inputTokens".into(), int_val(u.input_tokens as i64));
            usage_fields.insert("outputTokens".into(), int_val(u.output_tokens as i64));
            usage_fields.insert("thinkingTokens".into(), int_val(u.thinking_tokens as i64));
            usage_fields.insert("totalTokens".into(), int_val(u.total_tokens as i64));
            fields["usage"] = map_val(usage_fields);
            mask_fields.push("usage");
        }

        let query_mask = mask_fields
            .iter()
            .map(|f| format!("updateMask.fieldPaths={}", f))
            .collect::<Vec<_>>()
            .join("&");

        let url = format!("{}/jobs/{}?{}", self.base_url(), job_id, query_mask);

        let resp = self
            .http
            .patch(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "fields": fields }))
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            let err = resp.text().await.unwrap_or_default();
            return Err(TetherError::Network(format!("Failed to complete job: {err}")));
        }

        Ok(())
    }

    pub async fn mark_resumable(&self, job_id: &str) -> Result<()> {
        self.http.patch(format!("{}/jobs/{}?updateMask.fieldPaths=resumable", self.base_url(), job_id))
            .bearer_auth(self.get_token().await?)
            .json(&json!({"fields": {"resumable": bool_val(true)}}))
            .send().await.and_then(|r| r.error_for_status())
            .map_err(|e| TetherError::Network(e.to_string()))?;
        Ok(())
    }

    pub async fn set_preview_url(&self, job_id: &str, preview_url: &str) -> Result<()> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}?updateMask.fieldPaths=previewUrl", self.base_url(), job_id);
        let fields = json!({
            "previewUrl": string_val(preview_url),
        });

        let resp = self
            .http
            .patch(&url)
            .header("Authorization", format!("Bearer {token}"))
            .json(&json!({ "fields": fields }))
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            let err = resp.text().await.unwrap_or_default();
            error!("Failed to set previewUrl: {}", err);
        }

        Ok(())
    }

    pub async fn is_cancel_requested(&self, job_id: &str) -> Result<bool> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}", self.base_url(), job_id);

        let resp = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            return Ok(false);
        }

        let doc: Value = resp
            .json()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        let cancel = doc
            .get("fields")
            .and_then(|f| f.get("cancelRequested"))
            .and_then(extract_bool)
            .unwrap_or(false);

        Ok(cancel)
    }

    pub async fn check_approval(&self, job_id: &str) -> Result<Option<ApprovalState>> {
        let token = self.get_token().await?;
        let url = format!("{}/jobs/{}", self.base_url(), job_id);

        let resp = self
            .http
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        if !resp.status().is_success() {
            return Ok(None);
        }

        let doc: Value = resp
            .json()
            .await
            .map_err(|e| TetherError::Network(e.to_string()))?;

        let app_field = doc
            .get("fields")
            .and_then(|f| f.get("approval"))
            .and_then(|a| a.get("mapValue"))
            .and_then(|m| m.get("fields"));

        if let Some(fields) = app_field {
            let requested = fields.get("requested").and_then(extract_string).unwrap_or_default();
            let granted = fields.get("granted").and_then(extract_bool).unwrap_or(false);
            return Ok(Some(ApprovalState {
                requested,
                granted,
                decided_at: None,
            }));
        }

        Ok(None)
    }
}
