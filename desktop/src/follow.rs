pub fn tracking_index() -> Value {
    std::fs::read(store::root().join("outreach-index.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"contacts":{},"discovered":[]}))
}

fn persist_index(name: &str, data: &Value) -> R<()> {
    store::write_private_json(name,data).map_err(|_| "本地隐私缓存写入失败".into())
}

fn same_recipient(a: &Value, b: &Value) -> bool {
    let company = |v: &Value| {
        v["title"]
            .as_str()
            .unwrap_or("")
            .split_once("招聘」_")
            .map(|(_, s)| s.trim().to_lowercase())
    };
    a["hr"].is_string() && a["hr"] == b["hr"] && company(a).is_some() && company(a) == company(b)
}

fn candidates(index: &Value, checks: &Value) -> Vec<(String, Value)> {
    let mut items = vec![];
    if let Some(contacts) = index["contacts"].as_object() {
        for (job, c) in contacts {
            if c["greeted"] != true
                || !c["hr"].is_string()
                || !c["title"].is_string()
                || !matches!(
                    checks[job]["state"].as_str(),
                    None | Some("unavailable" | "available" | "unknown")
                )
                || contacts
                    .iter()
                    .any(|(other, v)| other != job && same_recipient(c, v))
                || job.len() > 80
                || job.len() < 5
                || !job
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"~-_".contains(&b))
            {
                continue;
            }
            items.push((job.clone(), c.clone()));
        }
    }
    items.sort_by_key(|(id, _)| checks[id]["at"].as_u64().unwrap_or(0));
    items
}

// A saved filename/toggle is not permission to send to a real recruiter.
// Explicit recipient/attachment review is required by the local CLI flow.
fn follow_one(_app: &AppHandle, _epoch: u64, p: &Value) -> R<Option<String>> {
    Ok((p["follow"] == true).then(|| "简历自动发送已禁止；请先审核具体岗位与附件".into()))
}

#[test]
fn follow_filters_repeats() {
    let a = json!({"hr":"测试","title":"「实习招聘」_公司招聘-BOSS直聘","greeted":true});
    let index = json!({"contacts":{"job001":a}});
    assert_eq!(candidates(&index, &json!({})).len(), 1);
    for state in ["verify", "sent", "personal"] {
        assert!(candidates(&index, &json!({"job001":{"state":state}})).is_empty());
    }
    let b = json!({"hr":"测试","title":"「另一岗位招聘」_公司招聘-BOSS直聘","greeted":true});
    assert!(candidates(&json!({"contacts":{"job001":a,"job002":b}}), &json!({})).is_empty());
}
