/*! Deterministic, conservative matching for untrusted scraped job text.
No network, database, implicit profile defaults, or platform actions. A review result is
a lead, not a confirmed match. Explicit location/qualification conflicts cannot be
overridden by a language-model response. */
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};

const CITY_NAMES: &[&str] = &[
    "成都",
    "北京",
    "上海",
    "广州",
    "深圳",
    "杭州",
    "重庆",
    "南京",
    "武汉",
    "西安",
    "苏州",
    "天津",
    "长沙",
    "郑州",
    "合肥",
    "宁波",
    "青岛",
    "厦门",
    "福州",
    "济南",
    "无锡",
    "东莞",
    "佛山",
    "珠海",
    "贵阳",
    "昆明",
    "南昌",
    "南宁",
    "沈阳",
    "大连",
    "哈尔滨",
    "长春",
    "太原",
    "兰州",
    "石家庄",
    "海口",
    "三亚",
    "徐州",
    "温州",
    "常州",
    "绵阳",
    "德阳",
    "香港",
    "澳门",
    "台北",
];

fn s<'a>(row: &'a Value, field: &str) -> &'a str {
    row.get(field).and_then(Value::as_str).unwrap_or("").trim()
}

fn norm(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

// Identifiers must not match inside another identifier: AI != retail/training,
// C != C++/C#, and Go != Django. Chinese next to an ASCII identifier is allowed.
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '#')
}
fn contains_term(text: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    let start = term.chars().next().unwrap().is_ascii() && word_char(term.chars().next().unwrap());
    let end = term.chars().last().unwrap().is_ascii() && word_char(term.chars().last().unwrap());
    text.match_indices(term).any(|(i, _)| {
        (!start || !text[..i].chars().next_back().is_some_and(word_char))
            && (!end || !text[i + term.len()..].chars().next().is_some_and(word_char))
    })
}

fn variants(token: &str) -> &'static [&'static str] {
    match token {
        "agent" | "智能体" => &["agent", "智能体"],
        "llm" | "大语言模型" | "大模型" => &["llm", "大语言模型", "大模型"],
        "后端" | "backend" | "服务端" => &["后端", "backend", "服务端"],
        "前端" | "frontend" => &["前端", "frontend"],
        "机器学习" | "machine learning" => &["机器学习", "machine learning"],
        "人工智能" | "ai" => &["人工智能", "ai"],
        "nlp" | "自然语言处理" => &["nlp", "自然语言处理"],
        "实习" | "实习生" | "intern" | "internship" => &["实习", "intern", "internship"],
        _ => &[],
    }
}
fn token_hit(text: &str, token: &str) -> bool {
    contains_term(text, token) || variants(token).iter().any(|v| contains_term(text, v))
}
fn generic(token: &str) -> bool {
    matches!(
        token,
        "实习"
            | "实习生"
            | "intern"
            | "internship"
            | "工程师"
            | "开发"
            | "研发"
            | "助理"
            | "专员"
            | "技术"
            | "岗位"
            | "工作人员"
            | "engineer"
            | "developer"
    )
}
fn keyword_terms(profile: &Value) -> Vec<String> {
    let raw = s(profile, "keywords");
    let raw = if raw.is_empty() {
        s(profile, "target")
    } else {
        raw
    };
    let mut seen = HashSet::new();
    raw.split([',', '，', '、', '\n', ';', '；'])
        .map(|x| norm(x.trim()))
        .map(|x| x.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|x| !x.is_empty() && x.chars().count() <= 32 && seen.insert(x.clone()))
        .take(12)
        .collect()
}
fn term_hit(text: &str, term: &str) -> bool {
    // Multiword query is a group (AND), never an OR. A language such as Python
    // plus a role such as 后端 both need evidence, but needn't be adjacent.
    if token_hit(text, term) {
        return true;
    }
    let words = term.split_whitespace().collect::<Vec<_>>();
    words.len() > 1 && words.iter().all(|word| token_hit(text, word))
}
fn specific(term: &str) -> bool {
    term.split_whitespace().any(|word| !generic(word))
}

fn explicit_location(job: &Value) -> String {
    for field in ["location", "city", "region"] {
        let direct = s(job, field);
        if !direct.is_empty() {
            return direct.to_owned();
        }
    }
    if let Some(city) = job["location"]["city"]
        .as_str()
        .filter(|x| !x.trim().is_empty())
    {
        return city.trim().to_owned();
    }
    // Card snippets and descriptions include company and candidate backgrounds.
    // Only use an explicit location label, not city substrings from the full job.
    for field in ["description", "locationText"] {
        for marker in [
            "工作地点：",
            "工作地点:",
            "工作地址：",
            "工作地址:",
            "上班地点：",
            "上班地点:",
        ] {
            if let Some((_, tail)) = s(job, field).split_once(marker) {
                let part = tail
                    .split(['\n', '\r', '。', '；', ';'])
                    .next()
                    .unwrap_or("")
                    .trim();
                if !part.is_empty() && part.chars().count() <= 80 {
                    return part.to_owned();
                }
            }
        }
    }
    String::new()
}
fn cities(text: &str) -> Vec<&'static str> {
    CITY_NAMES
        .iter()
        .copied()
        .filter(|c| text.contains(c))
        .collect()
}

fn degree_ranks(text: &str) -> BTreeSet<u8> {
    let mut out = BTreeSet::new();
    if ["高中", "中专", "技校", "中职"]
        .iter()
        .any(|x| text.contains(x))
    {
        out.insert(1);
    }
    if ["大专", "专科", "高职"].iter().any(|x| text.contains(x)) {
        out.insert(2);
    }
    if text.contains("本科") {
        out.insert(3);
    }
    if ["硕士", "研究生"].iter().any(|x| text.contains(x)) && !text.contains("博士研究生")
    {
        out.insert(4);
    }
    if text.contains("博士") {
        out.insert(5);
    }
    out
}
fn first_degree(text: &str) -> Option<u8> {
    let ranks = degree_ranks(text);
    (ranks.len() == 1).then(|| *ranks.iter().next().unwrap())
}
fn degree_rank_name(rank: u8) -> &'static str {
    match rank {
        1 => "高中/中职",
        2 => "大专",
        3 => "本科",
        4 => "硕士",
        5 => "博士",
        _ => "未知",
    }
}
fn degree_requirement(job: &Value) -> String {
    let education = s(job, "education");
    if !education.is_empty() {
        return education.to_owned();
    }
    let desc = s(job, "description");
    let marker = [
        "学历要求：",
        "学历要求:",
        "学历：",
        "学历:",
        "最低学历：",
        "最低学历:",
    ];
    for label in marker {
        if let Some((_, tail)) = desc.split_once(label) {
            return tail
                .split(['\n', '\r', '。', '；', ';', '，', ','])
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(60)
                .collect();
        }
    }
    if let Some(line) = desc
        .split(['\n', '\r', '。', '；', ';', '，', ','])
        .find(|line| {
            !degree_ranks(line).is_empty()
                && [
                    "及以上",
                    "以上学历",
                    "学历不限",
                    "不限学历",
                    "优先",
                    "仅限",
                    "只招",
                ]
                .iter()
                .any(|marker| line.contains(marker))
                && line.chars().count() <= 60
        })
    {
        return line.trim().to_owned();
    }
    if desc.contains("学历不限") || desc.contains("不限学历") {
        return "学历不限".into();
    }
    String::new()
}
fn degree_conflict(requirement: &str, profile: &Value) -> Option<String> {
    if requirement.is_empty()
        || requirement == "不限"
        || ["学历不限", "不限学历", "优先", "或同等", "或具备"]
            .iter()
            .any(|x| requirement.contains(x))
    {
        return None;
    }
    let required = degree_ranks(requirement).into_iter().next()?;
    let actual = first_degree(s(profile, "education"))?;
    if actual < required {
        return Some(format!(
            "学历明确不符：岗位至少{}，资料为{}",
            degree_rank_name(required),
            degree_rank_name(actual)
        ));
    }
    None
}
fn graduation_years(text: &str) -> BTreeSet<u16> {
    let mut years = BTreeSet::new();
    let chars: Vec<char> = text.chars().collect();
    for i in 0..chars.len().saturating_sub(3) {
        if !chars[i..i + 4].iter().all(char::is_ascii_digit)
            || (i > 0 && chars[i - 1].is_ascii_digit())
        {
            continue;
        }
        let year: u16 = chars[i..i + 4]
            .iter()
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        if !(2000..=2099).contains(&year) {
            continue;
        }
        let rest: String = chars[i + 4..].iter().take(5).collect();
        if rest.starts_with("届") || rest.starts_with("年毕业") {
            years.insert(year);
        } else if rest.starts_with(['/', '-', '~', '—', '至', '、', ',', '，']) {
            // For 2026/2027届, 2026-2028届 and similar groups, retain the
            // first explicit year and avoid falsely excluding a valid year.
            let tail: String = chars[i + 4..].iter().take(9).collect();
            if tail.contains('届') || tail.contains("毕业") {
                years.insert(year);
            }
        }
    }
    years
}
fn cohort_requirement(job: &Value) -> String {
    if !s(job, "graduation").is_empty() {
        return s(job, "graduation").to_string();
    }
    s(job, "description")
        .split(['\n', '\r', '。', '；', ';'])
        .find(|line| {
            !graduation_years(line).is_empty()
                && (line.contains("届") || line.contains("毕业"))
                && [
                    "仅限",
                    "只招",
                    "限",
                    "面向",
                    "招收",
                    "招聘对象",
                    "毕业时间",
                    "届毕业生",
                    "届在校生",
                    "届实习生",
                ]
                .iter()
                .any(|m| line.contains(m))
                && line.chars().count() <= 100
        })
        .unwrap_or("")
        .trim()
        .to_owned()
}
fn check_cohort(requirement: &str, profile: &Value) -> Result<(), Option<String>> {
    if requirement.is_empty() || requirement.contains("优先") || requirement.contains("不限") {
        return Ok(());
    }
    let wanted = graduation_years(requirement);
    let actual = graduation_years(&format!(
        "{} {}",
        s(profile, "education"),
        s(profile, "facts")
    ));
    if wanted.is_empty() || actual.len() != 1 {
        return Err(None);
    }
    let y = *actual.iter().next().unwrap();
    if wanted.contains(&y)
        || (wanted.len() == 1
            && ["及以后", "以后毕业", "及之后"]
                .iter()
                .any(|x| requirement.contains(x))
            && y >= *wanted.iter().next().unwrap())
        || (wanted.len() == 1
            && ["及以前", "以前毕业", "及之前"]
                .iter()
                .any(|x| requirement.contains(x))
            && y <= *wanted.iter().next().unwrap())
    {
        return Ok(());
    }
    let min = *wanted.iter().next().unwrap();
    let max = *wanted.iter().next_back().unwrap();
    if wanted.len() > 1 && requirement.contains(['-', '~', '—', '至']) && (min..=max).contains(&y)
    {
        return Ok(());
    }
    // 届别仍需核对 unless the requirements are a clear restricted cohort.
    if wanted.len() == 1
        && ["或", "以上", "以下", "以后", "以前", "之后", "之前"]
            .iter()
            .any(|x| requirement.contains(x))
    {
        return Err(None);
    }
    if ["仅限", "只招", "限招", "仅招"]
        .iter()
        .any(|m| requirement.contains(m))
    {
        return Err(Some(format!(
            "届别明确不符：岗位限定{:?}届，资料为{}届",
            wanted, y
        )));
    }
    Err(None)
}

fn role_conflict(title: &str, profile: &Value) -> bool {
    let desired = norm(&format!(
        "{} {}",
        s(profile, "target"),
        s(profile, "keywords")
    ));
    // This is only a penalty for explicit target mismatch, not a blacklist of
    // occupations. In mixed-role titles we defer to human review.
    let engineering = [
        "研发",
        "开发",
        "工程师",
        "算法",
        "后端",
        "backend",
        "python",
        "机器学习",
        "智能体",
        "agent",
        "llm",
        "大模型",
    ];
    let technical = engineering.iter().any(|x| contains_term(&desired, x));
    let unwanted = [
        "销售",
        "客服",
        "商务拓展",
        "产品经理",
        "运营",
        "行政",
        "会计",
        "数据标注",
        "标注员",
        "培训讲师",
        "数据录入",
    ];
    technical
        && unwanted
            .iter()
            .any(|role| title.contains(role) && !desired.contains(role))
        && !["开发", "研发", "算法"].iter().any(|x| title.contains(x))
}
fn result(
    status: &str,
    score: i32,
    evidence: Vec<String>,
    notes: Vec<String>,
    profile: &Value,
) -> Value {
    let body = if status == "matched" {
        let goal = s(profile, "target");
        if goal.is_empty() {
            "您好，想了解一下该岗位的具体要求和招聘安排。".to_string()
        } else {
            format!(
                "您好，我正在寻找{}相关机会，想了解该岗位目前是否仍在招聘？",
                goal
            )
        }
    } else {
        String::new()
    };
    json!({
        "match":status=="matched","match_status":status,"partial":status=="review",
        "score":score,"evidence":evidence,"reason":notes.join("；"),"body":body
    })
}

/// Transforms a structured job into a matched/review/rejected decision. A
/// location or qualification not listed is never inferred from profile goal.
pub fn evaluate(job: &Value, profile: &Value) -> Value {
    let title = norm(s(job, "title"));
    let desc = norm(s(job, "description"));
    let terms = keyword_terms(profile);
    let specific_terms = terms.iter().filter(|t| specific(t)).collect::<Vec<_>>();
    let title_hits = specific_terms
        .iter()
        .filter(|t| term_hit(&title, t))
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    let desc_hits = specific_terms
        .iter()
        .filter(|t| term_hit(&desc, t))
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    let combined = format!("{} {}", title, desc);
    let split_hits = specific_terms
        .iter()
        .filter(|t| term_hit(&combined, t) && !term_hit(&title, t) && !term_hit(&desc, t))
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    let mut score = (title_hits.len().min(3) * 50
        + desc_hits.len().min(3) * 15
        + split_hits.len().min(3) * 10) as i32;
    let mut evidence = Vec::new();
    let mut missing = Vec::new();
    if !title_hits.is_empty() {
        evidence.push(format!("标题命中：{}", title_hits.join("、")));
    }
    if !desc_hits.is_empty() {
        evidence.push(format!("正文命中：{}", desc_hits.join("、")));
    }
    if !split_hits.is_empty() {
        evidence.push(format!("标题与正文组合命中：{}", split_hits.join("、")));
    }
    let wanted_city = s(profile, "city");
    let where_text = explicit_location(job);
    let job_cities = cities(&where_text);
    if !wanted_city.is_empty() && wanted_city != "全国" {
        if job_cities.len() == 1
            && job_cities[0] != wanted_city
            && !where_text.contains("远程")
            && !where_text.contains("全国")
        {
            return result(
                "rejected",
                0,
                evidence,
                vec![format!(
                    "明确异地：岗位{}，目标{}",
                    job_cities[0], wanted_city
                )],
                profile,
            );
        }
        if job_cities.len() == 1 && job_cities[0] == wanted_city {
            score += 20;
            evidence.push(format!("工作地点：{}", wanted_city));
        } else if where_text.contains("远程") || where_text.contains("全国") {
            missing.push("需确认远程或工作地点是否适合".into());
        } else {
            missing.push("实际工作地点待核实".into());
        }
    } else if job_cities.is_empty() {
        missing.push("实际工作地点待核实".into());
    }
    let qualification = degree_requirement(job);
    if let Some(reason) = degree_conflict(&qualification, profile) {
        evidence.push(format!("{reason}，保留岗位，可按真实学历申请"));
    } else if qualification.contains("学历不限")
        || qualification == "不限"
        || qualification.contains("不限学历")
    {
        evidence.push("学历：不限".into());
    } else if let (Some(min), Some(actual)) = (
        degree_ranks(&qualification).into_iter().next(),
        first_degree(s(profile, "education")),
    ) {
        if actual >= min {
            score += 10;
            evidence.push("学历资料与所示要求不冲突".into());
        } else {
            missing.push("学历偏好或特殊条件待核实".into());
        }
    } else {
        missing.push("学历及任职条件待核实".into());
    }
    let cohort = cohort_requirement(job);
    match check_cohort(&cohort, profile) {
        Err(Some(reason)) => return result("rejected", 0, evidence, vec![reason], profile),
        Err(None) => missing.push("毕业届别待核实".into()),
        Ok(()) => {
            if !cohort.is_empty() {
                evidence.push("届别未发现明确冲突".into())
            }
        }
    }
    if role_conflict(&title, profile) {
        return result(
            "rejected",
            0,
            evidence,
            vec!["岗位主职责与明确的求职方向不同，关键词可能只是行业背景".into()],
            profile,
        );
    }
    let unknown_title = title.is_empty()
        || title
            .chars()
            .any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c));
    if s(job, "description").chars().count() < 30 {
        missing.push("岗位正文不足，职责及要求待核实".into());
    }
    if title_hits.is_empty() {
        if desc_hits.is_empty() && split_hits.is_empty() && !unknown_title {
            let generic_hit = terms.iter().any(|t| !specific(t) && term_hit(&combined, t));
            if !generic_hit {
                // A named skill in a detailed role may not use the selected
                // term; only incomplete listings/unknown text deserve review.
                if s(job, "description").chars().count() >= 30 {
                    return result(
                        "rejected",
                        0,
                        evidence,
                        vec!["未发现目标关键词或等价角色证据".into()],
                        profile,
                    );
                }
                missing.push("标题未命中，正文不完整，尚不能可靠判断".into());
            } else {
                missing.push("仅泛岗位关键词命中，具体方向待核实".into());
            }
        } else {
            missing.push("标题未明确体现目标方向，正文关联须人工确认".into());
        }
    }
    if non_internship(&title, profile)
    {
        return result(
            "rejected",
            0,
            evidence,
            vec!["岗位明确为非实习招聘".into()],
            profile,
        );
    }
    if missing.is_empty() && !title_hits.is_empty() {
        let mut notes = evidence.clone();
        notes.push("据已展示条件初步匹配，仍需核实完整资格；未经确认不会发送".into());
        result("matched", score, evidence, notes, profile)
    } else {
        let mut notes = evidence.clone();
        notes.extend(missing);
        result("review", score, evidence, notes, profile)
    }
}

/// Use the local assessment as a hard ceiling on model output. Model prose
/// cannot prove eligibility or introduce an unverified claim into a draft.
pub fn adjudicate(local: &Value, ai: Option<Value>) -> Value {
    let mut out = local.clone();
    if local["match_status"] != "matched" {
        return out;
    }
    match ai {
        Some(model) if model["match"] == true => {
            out["ai_review"] = json!("辅助判断未发现疑点（不作为确定性证据）");
        }
        Some(model) if model["match"] == false => {
            out["match"] = json!(false);
            out["match_status"] = json!("review");
            out["partial"] = json!(true);
            out["body"] = json!("");
            out["reason"] = json!(format!(
                "{}；AI 辅助判断有疑点，请本人核对岗位",
                s(local, "reason")
            ));
        }
        _ => {
            out["reason"] = json!(format!(
                "{}；仅本地确定性初筛，AI 未返回有效辅助判断",
                s(local, "reason")
            ));
        }
    }
    out
}

/// Backwards-compatible entry for text-only callers, always conservative:
/// a string cannot establish the title, city, credentials or graduation year.
pub fn draft_text(text: &str, profile: &Value) -> Value {
    let res = evaluate(&json!({"description":text}), profile);
    res
}

/// Stable ranking of public cards; eliminate URL variants and clear explicit
/// location conflicts. Keep unknown titles/details for later verification.
fn non_internship(title: &str, profile: &Value) -> bool {
    s(profile, "target").contains("实习")
        && ["正式岗", "全职", "社会招聘", "社招"].iter().any(|x| title.contains(x))
        && !title.contains("实习")
        && !token_hit(title, "intern")
}

pub fn rank_cards(cards: &[Value], profile: &Value) -> Vec<Value> {
    let terms = keyword_terms(profile);
    let wanted = s(profile, "city");
    let mut kept = Vec::new();
    for card in cards {
        let url = s(card, "url");
        let canonical = url.split(['?', '#']).next().unwrap_or("").to_string();
        if canonical.is_empty() {
            continue;
        }
        let place = explicit_location(card);
        let found = cities(&place);
        if !wanted.is_empty()
            && wanted != "全国"
            && found.len() == 1
            && found[0] != wanted
            && !place.contains("远程")
            && !place.contains("全国")
        {
            continue;
        }
        let title = norm(s(card, "title"));
        if role_conflict(&title, profile) || non_internship(&title, profile) {
            continue;
        }
        let mut score = if s(profile,"target").contains("实习") && token_hit(&title,"intern") { 15 } else { 0 };
        for term in &terms {
            if term_hit(&title, term) {
                score += if specific(term) { 50 } else { 4 };
            } else if specific(term)
                && term
                    .split_whitespace()
                    .any(|t| !generic(t) && token_hit(&title, t))
            {
                score += 8;
            }
        }
        if found.len() == 1 && found[0] == wanted {
            score += 20;
        }
        let mut copy = card.clone();
        copy["url"] = json!(canonical);
        kept.push((score, copy));
    }
    kept.sort_by(|a, b| b.0.cmp(&a.0));
    let mut seen = HashSet::new();
    kept.into_iter()
        .filter(|(_, x)| seen.insert(s(x, "url").trim_end_matches('/').to_string()))
        .map(|(_, x)| x)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn internship_cards_preserve_mixed_roles_and_drop_full_time() {
        let p=json!({"target":"AI Agent 开发实习","keywords":"Agent","city":"成都"});
        let cards=["Agent 开发","Agent 全职","Agent 社招","Agent 实习可转全职","Agent 销售","Agent Intern"];
        let rows=cards.iter().map(|t|json!({"title":t,"url":t})).collect::<Vec<_>>();
        let ranked=rank_cards(&rows,&p);
        assert_eq!(ranked.iter().map(|x|s(x,"title")).collect::<Vec<_>>(),[cards[3],cards[5],cards[0]]);
    }

    fn profile() -> Value {
        json!({"city":"成都","target":"AI 研发实习","keywords":"AI Agent，Python 后端","education":"本科 2027届","facts":"参与过软件项目"})
    }
    fn job(title: &str, location: &str, education: &str, description: &str) -> Value {
        json!({"title":title,"location":location,"education":education,"description":description})
    }
    const DESC: &str =
        "参与项目中的功能迭代、接口维护、测试与文档编写，协助团队定位问题并进行技术评审。";
    #[test]
    fn token_boundaries_and_aliases() {
        assert!(!contains_term(&norm("RETAIL TRAINING Django C++ C#"), "ai"));
        assert!(!contains_term(&norm("Django"), "go"));
        assert!(!contains_term("c++", "c"));
        assert!(contains_term(&norm("ＡＩ智能体工程师"), "ai"));
        assert!(term_hit("python 后端工程师", "python 后端"));
        assert!(!term_hit("python 数据录入", "python 后端"));
        assert!(term_hit("ai 智能体开发", "ai agent"));
    }
    #[test]
    fn strong_match_and_missing() {
        let p = profile();
        let j = job("AI 智能体研发实习", "成都市高新区", "本科及以上", DESC);
        let r = evaluate(&j, &p);
        assert_eq!(r["match_status"], "matched", "{r}");
        assert!(r["body"].as_str().unwrap().contains("AI 研发实习"));
        let r = evaluate(&job("AI 智能体实习", "", "", DESC), &p);
        assert_eq!(r["match_status"], "review", "{r}");
        assert_eq!(r["partial"], true);
        assert_eq!(r["body"], "");
        let j = job("AI 智能体实习", "成都", "学历不限", "");
        assert_eq!(evaluate(&j, &p)["match_status"], "review");
    }
    #[test]
    fn reject_hard_conflicts_and_keep_ambiguous() {
        let p = profile();
        let r = evaluate(&job("AI Agent 实习", "上海", "本科", DESC), &p);
        assert_eq!(r["match_status"], "rejected");
        assert!(r["reason"].as_str().unwrap().contains("异地"));
        let r = evaluate(&job("AI Agent 实习", "成都", "硕士及以上", DESC), &p);
        assert_ne!(r["match_status"], "rejected");
        assert!(r["evidence"].to_string().contains("按真实学历申请"));
        assert_eq!(
            evaluate(&job("AI Agent 实习", "成都", "硕士优先", DESC), &p)["match_status"],
            "review"
        );
        assert_eq!(
            evaluate(&job("AI Agent 实习", "成都/北京", "本科", DESC), &p)["match_status"],
            "review"
        );
        assert_eq!(
            evaluate(
                &job("AI Agent 实习", "北京", "本科", DESC),
                &json!({"city":"全国","target":"AI Agent","education":"本科"})
            )["match_status"],
            "matched"
        );
        assert_eq!(
            evaluate(&job("AI Agent 实习", "北京远程", "本科", DESC), &p)["match_status"],
            "review"
        );
        let desc = format!("{} 仅限2026届毕业生。", DESC);
        assert_eq!(
            evaluate(&job("AI Agent 实习", "成都", "本科", &desc), &p)["match_status"],
            "rejected"
        );
        let desc = format!("{} 仅限2026-2028届毕业生。", DESC);
        assert_eq!(
            evaluate(&job("AI Agent 实习", "成都", "本科", &desc), &p)["match_status"],
            "matched"
        );
        let desc = format!("{} 面向2026届毕业生。", DESC);
        assert_eq!(
            evaluate(&job("AI Agent 实习", "成都", "本科", &desc), &p)["match_status"],
            "review"
        );
    }
    #[test]
    fn title_context_and_model_ceiling() {
        let p = profile();
        let unrelated = job(
            "销售顾问",
            "成都",
            "本科",
            &format!("{} 熟悉 AI Agent Python 后端者优先。", DESC),
        );
        let r = evaluate(&unrelated, &p);
        assert_eq!(r["match_status"], "rejected");
        assert_eq!(
            adjudicate(&r, Some(json!({"match":true,"body":"假履历"})))["match_status"],
            "rejected"
        );
        let good = evaluate(&job("AI 智能体实习", "成都", "本科", DESC), &p);
        assert_eq!(
            adjudicate(&good, Some(json!({"match":true,"body":"假履历"})))["body"],
            good["body"]
        );
        assert_eq!(
            adjudicate(&good, Some(json!({"match":false})))["match_status"],
            "review"
        );
        let partial = draft_text("Python 后端", &p);
        assert_eq!(partial["match_status"], "review");
        let literal = job("人事助理", "成都", "本科", DESC);
        assert_eq!(evaluate(&literal, &p)["match_status"], "rejected");
    }
    #[test]
    fn card_ranking_and_dedup() {
        let p = profile();
        let cards = vec![
            json!({"url":"https://example.test/a?x=1","title":"技术实习","locationText":"北京公司招聘，地点未知"}),
            json!({"url":"https://example.test/a#x","title":"技术实习"}),
            json!({"url":"https://example.test/b","title":"AI 智能体实习","location":"成都"}),
            json!({"url":"https://example.test/c","title":"AI Agent 实习","location":"上海"}),
            json!({"url":"https://example.test/d","title":"AI 销售","location":"成都"}),
            json!({"url":"https://example.test/e","title":"\u{e111}"}),
        ];
        let ranked = rank_cards(&cards, &p);
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0]["url"], "https://example.test/b");
        assert_eq!(ranked[1]["url"], "https://example.test/a");
    }
}
