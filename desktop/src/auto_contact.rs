fn relevant(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("实习")
        && [
            "agent",
            "智能体",
            "大模型",
            "ai应用",
            "ai工程",
            "rag",
            "python",
            "数据开发",
            "后端开发",
            "全栈开发",
            "ai产品技术开发",
            "ai软件开发",
        ]
        .iter()
        .any(|k| t.contains(k))
        && ![
            "销售", "运营", "标注", "学徒", "硕士", "博士", "27届", "培训", "讲师",
        ]
        .iter()
        .any(|k| t.contains(k))
}
fn pending_jobs(index: &Value) -> Vec<Value> {
    let mut jobs = Vec::new();
    if let Some(list) = index["listings"].as_object() {
        for (id, row) in list {
            let title = row["title"].as_str().unwrap_or("");
            if !relevant(title)
                || !index["contacts"][id].is_null()
                || !index["checked"][id].is_null()
                || id.len() < 6
                || id.len() > 80
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_~".contains(&c))
            {
                continue;
            }
            jobs.push(json!({"url":format!("https://www.zhipin.com/job_detail/{id}.html"),"title":title,"queued":true}));
        }
    }
    jobs.sort_by_key(|r| {
        !["agent", "智能体", "大模型", "ai"]
            .iter()
            .any(|k| r["title"].as_str().unwrap_or("").to_lowercase().contains(k))
    });
    jobs
}
// Legacy global preference never authorizes an external contact.
fn auto_contact(_app: &AppHandle, _epoch: u64, _url: &str) -> R<bool> {
    Ok(false)
}
fn outreach_allowed(_p: &Value) -> bool {
    false
}

#[test]
fn backlog_filters() {
    let mut x = json!({"contacts":{},"listings":{"test123":{"title":"AI产品技术开发实习生"},"test456":{"title":"AI销售实习生"}}});
    assert_eq!(pending_jobs(&x).len(), 1);
    x["contacts"]["test123"] = json!({"greeted":true});
    assert!(pending_jobs(&x).is_empty());
    assert!(!outreach_allowed(&json!({"city":"成都","target":"Agent"})));
}
