// Read local historic review state only. Legacy file-driven remote-page operations are retired.
pub fn resume_checks() -> Value {
    std::fs::read(store::root().join("resume-checks.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}))
}
