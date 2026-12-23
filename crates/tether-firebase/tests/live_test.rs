//! Runs against the Firestore emulator only, never the live project:
//! `firebase emulators:exec --only firestore --project demo-tether "cargo test -p tether-firebase"`
use serde_json::json;
use tether_core::job::{Job, JobStatus, LogEvent, LogKind};
use tether_firebase::{value::encode_fields, FirebaseClient};

#[tokio::test]
async fn a_job_travels_through_firestore() {
    let Ok(host) = std::env::var("FIRESTORE_EMULATOR_HOST") else {
        eprintln!("Skipping: the Firestore emulator is not running");
        return;
    };
    let client = FirebaseClient::new("demo-tether", "/none".as_ref()).unwrap();
    let base = format!("http://{host}/v1/projects/demo-tether/databases/(default)/documents");
    let http = reqwest::Client::new();
    for (id, owner) in [("mine", "me"), ("theirs", "stranger")] {
        let doc = json!({
            "ownerUid": owner, "deviceId": "laptop", "projectId": "app", "prompt": "Fix it",
            "status": "queued", "createdAt": "2026-01-01T00:00:00Z", "cancelRequested": false,
            "options": { "effort": "high", "threadId": id, "turn": 1, "conversationId": "steal", "base": "x" }
        });
        let body = json!({ "fields": encode_fields(doc.as_object().unwrap()) });
        let sent = http
            .patch(format!("{base}/jobs/{id}"))
            .bearer_auth("owner")
            .json(&body)
            .send()
            .await
            .unwrap();
        let ok = sent.status().is_success();
        assert!(ok, "{}", sent.text().await.unwrap());
    }
    assert!(client.queued_jobs("laptop", "").await.unwrap().is_empty());
    let jobs: Vec<Job> = client.queued_jobs("laptop", "me").await.unwrap();
    assert_eq!(jobs.len(), 1, "a stranger's job must never be returned");
    let mut job = jobs.into_iter().next().unwrap();
    assert_eq!((job.id.as_str(), job.options.turn), ("mine", 1));
    assert_eq!(job.options.effort.as_deref(), Some("high"));
    assert!(job.options.conversation_id.is_none() && job.options.base.is_none());

    assert!(client.claim_job("mine").await.unwrap());
    assert!(!client.claim_job("mine").await.unwrap());
    job.status = JobStatus::AwaitingApproval;
    job.preview_url = Some("https://x.test".into());
    client.write_job(&job).await.unwrap();
    job.preview_url = None;
    client.write_job(&job).await.unwrap();
    let event = LogEvent {
        seq: 1,
        ts: chrono::Utc::now(),
        kind: LogKind::Text,
        text: "hi".into(),
        tool_name: None,
    };
    client.append_log("mine", &event).await.unwrap();
    let stored: serde_json::Value = http
        .get(format!("{base}/jobs/mine"))
        .bearer_auth("owner")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        stored["fields"]["status"]["stringValue"],
        "awaiting_approval"
    );
    assert!(stored["fields"].get("previewUrl").is_none());
    assert_eq!(stored["fields"]["prompt"]["stringValue"], "Fix it");
    assert_eq!(client.decision("mine").await.unwrap(), Default::default());
    client.notify("me", "Done", "Fixed", "mine").await.unwrap();
    client
        .send_heartbeat("laptop", "me", "online", "1.0", &["app".into()])
        .await
        .unwrap();
}
