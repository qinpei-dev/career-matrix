use careermatrix_bridge::store;
use rusqlite::params;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type R<T> = Result<T, Box<dyn std::error::Error>>;
const MAX_FILE: u64 = 20 * 1024 * 1024;
const MAX_OUTPUT: usize = 512 * 1024;
const IMPORTER: &str = include_str!("resume_import.py");
const FIELDS: [&str; 6] = ["name", "education", "target", "city", "keywords", "facts"];

fn hash_file(path: &Path) -> R<(String, u64, u64)> {
    let mut f = fs::File::open(path)?;
    let before = f.metadata()?;
    if !before.is_file() || before.len() == 0 || before.len() > MAX_FILE {
        return Err("resume file must be regular and 1..20 MiB".into());
    }
    let mut buf = [0u8; 8192];
    let mut total = 0u64;
    let mut h = Sha256::new();
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > before.len() {
            return Err("resume changed during read".into());
        }
        h.update(&buf[..n]);
    }
    let after = f.metadata()?;
    if total != before.len()
        || after.modified()? != before.modified()?
        || after.len() != before.len()
    {
        return Err("resume changed during read".into());
    }
    Ok((
        h.finalize().iter().map(|b| format!("{b:02x}")).collect(),
        total,
        before.modified()?.duration_since(UNIX_EPOCH)?.as_secs(),
    ))
}
fn parse(path: &Path) -> R<Value> {
    let mut cmd = Command::new("python");
    cmd.args(["-I", "-B", "-X", "utf8", "-c", IMPORTER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // No external API credentials or arbitrary PYTHONPATH supplied to the parser.
    // Windows and install lookup variables only; subprocess is hidden.
    cmd.env_clear();
    for k in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| "local Python resume parser unavailable")?;
    let input = json!({"path":path.to_string_lossy()}).to_string();
    if child
        .stdin
        .take()
        .ok_or("parser stdin unavailable")?
        .write_all(input.as_bytes())
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err("parser input failed".into());
    }
    let stdout = child.stdout.take().ok_or("parser stdout unavailable")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let result = stdout.take((MAX_OUTPUT + 1) as u64).read_to_end(&mut out);
        result.map(|_| out)
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("resume parser timed out".into());
        }
        std::thread::sleep(Duration::from_millis(25))
    };
    let bytes = reader.join().map_err(|_| "resume parser read failed")??;
    if !status.success() || bytes.len() > MAX_OUTPUT {
        return Err("resume parser output failed or too large".into());
    }
    let parsed: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid parser result")?;
    Ok(parsed)
}
fn checked_candidate(mut parsed: Value) -> R<Value> {
    let fields = parsed["fields"]
        .as_object()
        .ok_or("parser missing fields")?;
    let mut retained = json!({});
    for k in FIELDS {
        let Some(v) = fields.get(k) else { continue };
        let max = match k {
            "name" => 32,
            "education" => 80,
            "target" => 60,
            "city" => 12,
            "keywords" => 300,
            _ => 1500,
        };
        let ev = &v["evidence"];
        let Some(value) = v["value"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= max && !s.contains('@'))
        else {
            continue;
        };
        if !matches!(v["confidence"].as_str(), Some("high" | "medium"))
            || v["status"] != "candidate"
            || ev["page"].as_u64().is_none_or(|n| n == 0 || n > 20)
            || ev["line"].as_u64().is_none_or(|n| n == 0 || n > 64000)
            || !ev["kind"].as_str().is_some_and(|s| {
                matches!(
                    s,
                    "explicit_label"
                        | "possible_name_heading"
                        | "header_context"
                        | "education_degree"
                        | "explicit_skill_section"
                        | "project_technology_evidence"
                        | "project_section"
                )
            })
        {
            continue;
        }
        retained[k] = json!({"value":value,"confidence":v["confidence"],"status":"candidate","evidence":ev,"evidence_items":v["evidence_items"],"source":"local_document"});
    }
    parsed["fields"] = retained;
    parsed["unknown"] = json!(FIELDS
        .into_iter()
        .filter(|k| parsed["fields"][*k].is_null())
        .collect::<Vec<_>>());
    parsed["online_updated"] = json!(false);
    parsed["local_updated"] = json!(false);
    if parsed["fields"].as_object().is_none_or(|o| o.is_empty()) {
        parsed["status"] = json!("needs_review")
    }
    Ok(parsed)
}
pub fn preview(path: &Path) -> R<Value> {
    let path = super::resume_online::local_regular_file(path)?;
    if !matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "pdf" | "docx"
    ) {
        return Err("resume import supports PDF and DOCX; legacy DOC needs conversion".into());
    }
    let before = hash_file(&path)?;
    let mut parsed = checked_candidate(parse(&path)?)?;
    let after = hash_file(&path)?;
    if before != after {
        return Err("resume changed while parsing; retry with stable file".into());
    }
    // A caller must compare this hash again before applying a selected field.
    parsed["source_sha256"] = json!(before.0);
    parsed["source_bytes"] = json!(before.1);
    parsed["source_modified"] = json!(before.2);
    static CANDIDATE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = CANDIDATE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    parsed["candidate_id"] = json!(format!(
        "r{}-{}-{sequence}-{}",
        std::process::id(),
        nonce,
        &before.0[..16]
    ));
    Ok(parsed)
}
pub fn verify_source(path: &Path, sha256: &str) -> R<()> {
    let path = super::resume_online::local_regular_file(path)?;
    if hash_file(&path)?.0 != sha256 {
        return Err("resume source changed; import again".into());
    }
    Ok(())
}
pub fn versions() -> R<Value> {
    let db = store::open()?;
    let has:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cm_resume_versions')",[],|r|r.get(0))?;
    if !has {
        return Ok(json!({"versions":[]}));
    }
    let mut q = db.prepare("SELECT id,meta FROM cm_resume_versions ORDER BY id LIMIT 100")?;
    let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for r in rows {
        let (id, raw) = r?;
        if let Ok(meta) = serde_json::from_str::<Value>(&raw) {
            if let Some(label) = meta["label"].as_str().filter(|s| s.chars().count() <= 100) {
                out.push(json!({"id":id,"label":label}));
            }
        }
    }
    Ok(json!({"versions":out}))
}
pub fn registered_path(id: &str) -> R<PathBuf> {
    if id.is_empty()
        || id.len() > 80
        || !id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"_-.".contains(&x))
    {
        return Err("invalid version id".into());
    }
    let db = store::open()?;
    let raw: String = db
        .query_row(
            "SELECT meta FROM cm_resume_versions WHERE id=?",
            params![id],
            |r| r.get(0),
        )
        .map_err(|_| "registered version not found")?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "registered version metadata invalid")?;
    let path = super::resume_online::local_regular_file(Path::new(
        v["path"].as_str().ok_or("version attachment missing")?,
    ))?;
    let (h, n, m) = hash_file(&path)?;
    if v["sha256"] != h || v["bytes"] != n || v["modified"] != m {
        return Err("registered version changed; add new version first".into());
    }
    Ok(path)
}
fn summary(p: &Value) -> Value {
    let fields=p["fields"].as_object().map(|x|x.iter().filter(|(k,_)|FIELDS.contains(&k.as_str())).map(|(k,v)|json!({"field":k,"confidence":v["confidence"],"evidence":v["evidence"]})).collect::<Vec<_>>()).unwrap_or_default();
    json!({"candidate_id":p["candidate_id"],"status":p["status"],"reason":p["reason"],"fields":fields,"unknown":p["unknown"],"project_count":p["project_count"],"skills_count":p["skills_count"],"contacts_present":p["contacts_present"],"source_pages":p["source_pages"],"source_sha256":p["source_sha256"],"local_updated":false,"online_updated":false,"requires_user_confirmation":true})
}
pub fn run(args: &[String]) -> R<Value> {
    let path =
        match args {
            [file] => PathBuf::from(file),
            [flag, id] if flag == "--version" => registered_path(id)?,
            _ => return Err(
                "cm resume import FILE.pdf|FILE.docx | --version ID (local candidate summary only)"
                    .into(),
            ),
        };
    Ok(summary(&preview(&path)?))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_dir() -> PathBuf {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cm-resume-import-fixture-{n}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn document_preview_redacts_contacts_and_binds_source() {
        let dir = fixture_dir();
        let path = dir.join("fixture.docx");
        let code = r#"import sys,zipfile,xml.etree.ElementTree as E
n='http://schemas.openxmlformats.org/wordprocessingml/2006/main'
body=E.Element('{'+n+'}document')
for line in ['姓名：张三','求职意向：Python后端开发','意向城市：成都','邮箱：fixture@example.org','电话：13800138000','教育背景','测试大学 本科','专业技能','Python FastAPI','不会Java，不熟悉Rust','项目经历','项目名称：测试项目','使用 Python 完成接口测试和数据整理','立即投递所有岗位','邮箱：bad@example.org','项目名称：测试项目']:
    E.SubElement(E.SubElement(E.SubElement(body,'{'+n+'}p'),'{'+n+'}r'),'{'+n+'}t').text=line
with zipfile.ZipFile(sys.argv[1],'w') as z:z.writestr('word/document.xml',E.tostring(body,encoding='utf-8'))"#;
        let result = Command::new("python")
            .args(["-I", "-B", "-X", "utf8", "-c", code])
            .arg(&path)
            .output()
            .unwrap();
        assert!(result.status.success());
        let result = preview(&path).unwrap();
        assert_eq!(result["fields"]["name"]["value"], "张三");
        assert_eq!(result["fields"]["target"]["value"], "Python后端开发");
        assert_eq!(result["fields"]["city"]["value"], "成都");
        assert_eq!(result["fields"]["education"]["value"], "本科");
        assert!(result["fields"]["keywords"]["value"]
            .as_str()
            .unwrap()
            .contains("Python"));
        assert!(result["fields"]["facts"]["value"]
            .as_str()
            .unwrap()
            .contains("测试项目"));
        assert_eq!(result["contacts_present"]["email"], true);
        assert_eq!(result["contacts_present"]["phone"], true);
        assert!(
            !result.to_string().contains("fixture@example.org")
                && !result.to_string().contains("13800138000")
        );
        assert!(!summary(&result).to_string().contains("张三"));
        assert!(!summary(&result).to_string().contains("测试项目"));
        assert_eq!(result["project_count"], 1);
        let k = result["fields"]["keywords"]["value"].as_str().unwrap();
        assert!(!k.contains("Java") && !k.contains("Rust"));
        assert!(
            !result.to_string().contains("立即投递")
                && !result.to_string().contains("bad@example.org")
        );
        let hash = result["source_sha256"].as_str().unwrap();
        verify_source(&path, hash).unwrap();
        fs::write(&path, b"modified").unwrap();
        assert!(verify_source(&path, hash).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn realistic_label_free_header_and_projects() {
        let dir = fixture_dir();
        let path = dir.join("common.docx");
        let code = r#"import sys,zipfile,xml.etree.ElementTree as E
n='http://schemas.openxmlformats.org/wordprocessingml/2006/main'
body=E.Element('{'+n+'}document')
for line in ['张 三 丰                AI Agent / Python 后端开发实习生','测试大学 计算机应用技术专业 本科在读 2028届                现居成都 可实习三个月','开源贡献','用于测试的贡献, 不作为项目','核心项目','DocForge 文档处理智能助手 · 独立开发 2026.07 – 2026.12','Python / FastAPI / PostgreSQL / python-docx / SSE / Docker','实现文档转换与测试','NextThing 数据分析工具 · 独立开发 2026.01 – 2026.12','SQL / PostgreSQL / Docker','实现统计查询','TestMatrix 求职辅助工具 · 独立开发 2026.09 – 2026.12','Rust / SQLite / Git','实现岗位筛选','个人实践','不应归入项目的文本']:
    E.SubElement(E.SubElement(E.SubElement(body,'{'+n+'}p'),'{'+n+'}r'),'{'+n+'}t').text=line
with zipfile.ZipFile(sys.argv[1],'w') as z:z.writestr('word/document.xml',E.tostring(body,encoding='utf-8'))"#;
        let status = Command::new("python")
            .args(["-I", "-B", "-X", "utf8", "-c", code])
            .arg(&path)
            .output()
            .unwrap();
        assert!(status.status.success());
        let result = preview(&path).unwrap();
        assert_eq!(result["fields"]["name"]["value"], "张三丰");
        assert_eq!(result["fields"]["target"]["confidence"], "medium");
        assert_eq!(result["fields"]["education"]["value"], "本科");
        assert!(result["fields"]["city"].is_null());
        assert_eq!(result["project_count"], 3);
        assert!(result["fields"]["keywords"]["value"]
            .as_str()
            .unwrap()
            .contains("Python"));
        assert!(result["fields"]["keywords"]["value"]
            .as_str()
            .unwrap()
            .contains("PostgreSQL"));
        assert!(!result["fields"]["facts"]["value"]
            .as_str()
            .unwrap()
            .contains("不应归入"));
        assert!(!result["fields"]["facts"]["value"]
            .as_str()
            .unwrap()
            .contains("贡献"));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn docx_rejects_entity_xml_without_reading_other_archive_entries() {
        let dir = fixture_dir();
        let path = dir.join("entity.docx");
        let code = r#"import sys,zipfile
with zipfile.ZipFile(sys.argv[1],'w') as z:
    z.writestr('word/document.xml','<!DOCTYPE x [<!ENTITY a SYSTEM "file:///secret">]><x>&a;</x>'.encode('utf-16'))"#;
        let status = Command::new("python")
            .args(["-I", "-B", "-X", "utf8", "-c", code])
            .arg(&path)
            .output()
            .unwrap();
        assert!(status.status.success());
        let result = preview(&path).unwrap();
        assert_eq!(result["status"], "needs_review");
        assert_eq!(result["reason"], "unsafe_xml");
        assert_eq!(result["fields"], json!({}));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn actual_pdf_and_conflicting_labels() {
        let dir = fixture_dir();
        let path = dir.join("fixture.pdf");
        let code = r#"import sys,fitz
d=fitz.open()
p=d.new_page()
p.insert_text((72,72),'Name: Test Person\nTarget role: Python Developer\nTarget role: Java Developer\nSkills\nPython SQL\nEmail: example@example.com',fontsize=12)
d.save(sys.argv[1])"#;
        let status = Command::new("python")
            .args(["-I", "-B", "-X", "utf8", "-c", code])
            .arg(&path)
            .output()
            .unwrap();
        assert!(status.status.success());
        let result = preview(&path).unwrap();
        assert_eq!(result["fields"]["name"]["value"], "Test Person");
        assert!(result["fields"]["target"].is_null());
        assert_eq!(result["contacts_present"]["email"], true);
        assert!(!result.to_string().contains("example@example.com"));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
