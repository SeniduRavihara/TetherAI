use serde_json::json;
use std::path::PathBuf;
use tether_firebase::FirebaseClient;

#[tokio::test]
async fn test_live_firebase_heartbeat() {
    let key_path = PathBuf::from("/home/senu/.config/tether/service-account.json");
    if !key_path.exists() {
        eprintln!("Skipping live test: service-account.json not found");
        return;
    }

    let client = FirebaseClient::new("tetherai-d4dfd".into(), &key_path).expect("initialize client");

    // 1. Verify token retrieval
    let token = client.get_token().await.expect("get GCP OAuth token");
    assert!(!token.is_empty(), "OAuth token should not be empty");

    // 2. Send heartbeat
    let res = client
        .send_heartbeat(
            "fedora-workstation",
            "online",
            "0.1.0",
            "1.5.11",
            &["test-repo".into(), "srilankabusiness.lk".into(), "construction.lk".into()],
        )
        .await;

    assert!(res.is_ok(), "Heartbeat to Firestore should succeed: {:?}", res);
}

#[tokio::test]
async fn test_live_dispatch_sample_job() {
    let key_path = PathBuf::from("/home/senu/.config/tether/service-account.json");
    if !key_path.exists() { return; }

    let client = FirebaseClient::new("tetherai-d4dfd".into(), &key_path).expect("client");
    let token = client.get_token().await.expect("token");

    let job_id = uuid::Uuid::new_v4().to_string();
    let url = format!(
        "https://firestore.googleapis.com/v1/projects/tetherai-d4dfd/databases/(default)/documents/jobs/{}",
        job_id
    );

    let doc = json!({
        "fields": {
            "ownerUid": { "stringValue": "test-owner" },
            "deviceId": { "stringValue": "fedora-workstation" },
            "projectId": { "stringValue": "test-repo" },
            "prompt": { "stringValue": "In index.html, add a footer element with 'Powered by Tether Remote Relay'" },
            "status": { "stringValue": "queued" },
            "createdAt": { "timestampValue": chrono::Utc::now().to_rfc3339() },
            "cancelRequested": { "booleanValue": false }
        }
    });

    let resp = reqwest::Client::new()
        .patch(&url)
        .header("Authorization", format!("Bearer {token}"))
        .json(&doc)
        .send()
        .await
        .expect("send job");

    assert!(resp.status().is_success(), "Failed to create sample job: {:?}", resp.text().await);
    println!("Dispatched test job: {}", job_id);
}
