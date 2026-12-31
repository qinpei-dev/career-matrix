use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};
type R<T> = Result<T, Box<dyn std::error::Error>>;
const FIELDS: &[&str] = &[
    "advantage",
    "self_evaluation",
    "intention",
    "skills",
    "projects",
    "education",
];

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
// Only fixed, local filesystem paths; reject UNC/device/alternate-stream
// targets before opening. Canonicalize existing paths and recheck the drive.
#[cfg(windows)]
fn fixed_drive(path: &Path) -> R<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    #[link(name = "Kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let drive = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return Err("path must be on a local fixed drive".into()),
        },
        _ => return Err("path must be on a local fixed drive".into()),
    };
    if path.components().any(|c| match c {
        Component::Normal(s) => s.to_string_lossy().contains(':'),
        _ => false,
    }) {
        return Err("alternate stream paths not allowed".into());
    }
    let root = std::ffi::OsString::from(format!("{}:\\", char::from(drive)));
    let wide: Vec<u16> = root.encode_wide().chain(std::iter::once(0)).collect();
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
        return Err("path must be on a local fixed drive".into());
    }
    Ok(())
}
#[cfg(not(windows))]
fn fixed_drive(_path: &Path) -> R<()> {
    Ok(())
}
fn absolute_local(path: &Path) -> R<std::path::PathBuf> {
    use std::path::Component;
    let p = if path.is_absolute() {
        path.to_owned()
    } else {
        if matches!(
            path.components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) {
            return Err("ambiguous path".into());
        }
        std::env::current_dir()?.join(path)
    };
    fixed_drive(&p)?;
    Ok(p)
}
pub(super) fn local_regular_file(path: &Path) -> R<std::path::PathBuf> {
    let p = absolute_local(path)?.canonicalize()?;
    fixed_drive(&p)?;
    if !p.metadata()?.is_file() {
        return Err("input must be a regular local file".into());
    }
    Ok(p)
}
fn read_bounded(path: &str, max: usize) -> R<Value> {
    use std::io::Read;
    let p = local_regular_file(Path::new(path))?;
    let file = std::fs::File::open(p)?;
    if !file.metadata()?.is_file() {
        return Err("resume input must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("resume input exceeds size limit".into());
    }
    Ok(serde_json::from_str(
        std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}'),
    )?)
}
fn read_json(path: &str) -> R<Value> {
    read_bounded(path, 64 * 1024)
}

// New snapshots use current Windows user DPAPI, not machine scope. No fallback
// to plaintext. Legacy schema 1 is only read; no existing file is modified.
#[cfg(windows)]
fn dpapi(input: &[u8], protect: bool) -> R<Vec<u8>> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    if input.is_empty() || input.len() > 256 * 1024 {
        return Err("snapshot payload out of bounds".into());
    }
    let in_blob = Blob {
        len: input.len() as u32,
        data: input.as_ptr() as *mut u8,
    };
    let mut out = Blob {
        len: 0,
        data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &in_blob,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut out,
            )
        }
    };
    let result = if ok != 0 && !out.data.is_null() && out.len > 0 && out.len <= 256 * 1024 {
        Ok(unsafe { std::slice::from_raw_parts(out.data, out.len as usize) }.to_vec())
    } else {
        Err("Windows user-scope snapshot protection failed".into())
    };
    if !out.data.is_null() {
        unsafe {
            LocalFree(out.data.cast());
        }
    }
    result
}
#[cfg(not(windows))]
fn dpapi(_input: &[u8], _protect: bool) -> R<Vec<u8>> {
    Err("encrypted snapshots require Windows user-scope DPAPI".into())
}
fn encode_hex(input: &[u8]) -> String {
    input.iter().map(|b| format!("{b:02x}")).collect()
}
fn decode_hex(input: &str) -> R<Vec<u8>> {
    if !input.is_ascii() || input.len() % 2 != 0 || input.len() > 512 * 1024 {
        return Err("invalid snapshot ciphertext".into());
    }
    input
        .as_bytes()
        .chunks_exact(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b)?, 16).map_err(Into::into))
        .collect()
}
fn allowed_snapshot(v: &Value) -> R<Value> {
    let site = v["site"]
        .as_str()
        .filter(|s| ["boss", "sxs"].contains(s))
        .ok_or("invalid inspection site")?;
    let state = v["state"]
        .as_str()
        .filter(|s| ["partial", "ready"].contains(s))
        .ok_or("invalid inspection state")?;
    if v["schema"] != 1 {
        return Err("invalid inspection schema".into());
    }
    let src = v["fields"].as_object().ok_or("inspection fields missing")?;
    let mut fields = json!({});
    for k in FIELDS {
        // Current adapter only verifies four text controls; structured sections
        // aren't trusted/consumed yet. Store only read-back values actually used
        // by compare, never arbitrary result keys, raw DOM, or page metadata.
        if matches!(*k, "projects" | "education") {
            continue;
        }
        if let Some(s) = src.get(*k).and_then(Value::as_str) {
            if s.chars().count() <= 2000 {
                fields[*k] = json!(s);
            }
        }
    }
    Ok(json!({"schema":1,"site":site,"state":state,"fields":fields}))
}
fn read_snapshot(path: &str) -> R<Value> {
    let v = read_bounded(path, 512 * 1024 + 4096)?;
    if v["schema"] == 1 {
        return allowed_snapshot(&v);
    }
    if v["schema"] != 2
        || v["protection"] != "windows-user-dpapi"
        || v.as_object().is_none_or(|x| x.len() != 3)
    {
        return Err("invalid encrypted snapshot envelope".into());
    }
    let bytes = decode_hex(v["ciphertext"].as_str().ok_or("ciphertext missing")?)?;
    let clear = dpapi(&bytes, false)?;
    allowed_snapshot(&serde_json::from_slice(&clear)?)
}
fn validate(v: &Value) -> R<()> {
    let fields = v
        .as_object()
        .filter(|o| !o.is_empty())
        .ok_or("expected non-empty resume fields object")?;
    for (k, x) in fields {
        if !FIELDS.contains(&k.as_str()) {
            return Err("unsupported resume field".into());
        }
        if matches!(k.as_str(), "projects" | "education") {
            let rows = x
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= 20)
                .ok_or("expected 1..20 entries")?;
            let mut seen = HashSet::new();
            for row in rows {
                let o = row.as_object().ok_or("expected structured entry")?;
                let title_key = if k == "projects" { "name" } else { "school" };
                let n = row[title_key]
                    .as_str()
                    .map(norm)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 100)
                    .ok_or("entry name required")?;
                let key = n
                    .chars()
                    .map(|c| {
                        if ('\u{ff01}'..='\u{ff5e}').contains(&c) {
                            char::from_u32(c as u32 - 0xfee0).unwrap()
                        } else {
                            c
                        }
                    })
                    .collect::<String>()
                    .to_lowercase();
                if !seen.insert(key) {
                    return Err("duplicate entry name or school; resolve manually".into());
                }
                let allowed: &[&str] = if k == "projects" {
                    &["name", "role", "start", "end", "description"]
                } else {
                    &["school", "degree", "major", "start", "end"]
                };
                if o.iter().any(|(key, val)| {
                    !allowed.contains(&key.as_str())
                        || !val
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 1500)
                }) {
                    return Err("invalid structured entry field".into());
                }
                for key in ["start", "end"] {
                    if let Some(s) = row[key].as_str() {
                        let valid = s == "至今" && key == "end"
                            || (s.is_ascii()
                                && s.len() == 7
                                && s.as_bytes()[4] == b'-'
                                && s.as_bytes()[..4].iter().all(u8::is_ascii_digit)
                                && s[..4]
                                    .parse::<u16>()
                                    .is_ok_and(|y| (1900..=2100).contains(&y))
                                && s.as_bytes()[5..].iter().all(u8::is_ascii_digit)
                                && s[5..].parse::<u8>().is_ok_and(|m| (1..=12).contains(&m)));
                        if !valid {
                            return Err("dates must be YYYY-MM, or 至今 for end".into());
                        }
                    }
                }
                if let (Some(a), Some(b)) = (row["start"].as_str(), row["end"].as_str()) {
                    if b != "至今" && a > b {
                        return Err("start later than end".into());
                    }
                }
            }
        } else {
            let limit = match k.as_str() {
                "intention" => 120,
                "skills" => 500,
                _ => 1500,
            };
            if !x
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= limit)
            {
                return Err(format!("invalid {k}: nonempty string, <= {limit} chars").into());
            }
        }
    }
    Ok(())
}
fn compare(site: &str, desired: &Value, current: Option<&Value>) -> R<Value> {
    validate(desired)?;
    let current = current.filter(|v| {
        v["schema"] == 1
            && v["site"] == site
            && matches!(v["state"].as_str(), Some("partial" | "ready"))
            && v["fields"].is_object()
    });
    let mut changes = Vec::new();
    for (k, want) in desired.as_object().unwrap() {
        // Structured rows are not inferred from arbitrary text or unsupported layouts.
        let old = current.and_then(|c| c["fields"].get(k)).filter(|x| {
            x.as_str().is_some_and(|s| {
                !s.contains("[联系方式已隐藏]")
                    && !s.contains("[号码已隐藏]")
                    && !s.contains("[链接已隐藏]")
            }) && !matches!(k.as_str(), "projects" | "education")
        });
        let state = if let Some(old) = old {
            if old == want
                || matches!((old.as_str(),want.as_str()),(Some(a),Some(b)) if norm(a)==norm(b))
            {
                "unchanged"
            } else {
                "would_update"
            }
        } else {
            "needs_inspection"
        };
        changes.push(json!({"field":k,"state":state}));
    }
    Ok(
        json!({"site":site,"changes":changes,"write_capable":false,"requires_confirmation":true,"online_updated":false,"snapshot_available":current.is_some(),"account_verified":false,"identity_reason":"offline preview only; platform account identity not verified"}),
    )
}
fn save_snapshot(path: &str, v: &Value) -> R<()> {
    use std::io::Write;
    let safe = allowed_snapshot(v)?;
    let clear = serde_json::to_vec(&safe)?;
    let cipher = dpapi(&clear, true)?;
    let output = serde_json::to_vec(
        &json!({"schema":2,"protection":"windows-user-dpapi","ciphertext":encode_hex(&cipher)}),
    )?;
    let path = Path::new(path);
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err("snapshot extension must be JSON".into());
    }
    let name = path.file_name().ok_or("snapshot filename required")?;
    if name.to_string_lossy().contains(':') {
        return Err("alternate stream paths not allowed".into());
    }
    let absolute = absolute_local(path)?;
    let parent = absolute
        .parent()
        .ok_or("snapshot parent missing")?
        .canonicalize()?;
    fixed_drive(&parent)?;
    let dest = parent.join(name);
    // Stage only ciphertext then atomically publish with create-new semantics.
    // Hard-link failure (including unsupported filesystems) fails closed.
    let temp = parent.join(format!(
        ".cm-snapshot-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let written = (|| -> R<()> {
        f.write_all(&output)?;
        f.sync_all()?;
        Ok(())
    })();
    drop(f);
    let result = written.and_then(|_| std::fs::hard_link(&temp, &dest).map_err(Into::into));
    // The temporary path is created by this operation; it never contains cleartext.
    let cleanup = std::fs::remove_file(&temp);
    result?;
    cleanup?;
    Ok(())
}
fn inspection_site<'a>(result: &'a Value, site: &str) -> R<&'a str> {
    if result["op"] != "resume_inspect" {
        return Err("request is not a resume inspection".into());
    }
    let request_site = result["args"]["site"]
        .as_str()
        .filter(|s| ["boss", "sxs"].contains(s))
        .ok_or("invalid inspection request site")?;
    if (site != "all" && request_site != site)
        || result["result"]["site"]
            .as_str()
            .is_some_and(|s| s != request_site)
    {
        return Err("inspection site mismatch".into());
    }
    // A completed inspection must identify its own site, not merely echo the request.
    if result["state"] == "complete" && result["result"]["site"] != request_site {
        return Err("inspection result site missing or mismatched".into());
    }
    Ok(request_site)
}
pub fn run(args: &[String]) -> R<Value> {
    let op = args.first().ok_or("resume inspect|diff|sync")?.as_str();
    let mut site = "all".to_owned();
    let (mut file, mut snapshot, mut request) = (None, None, None);
    let (mut dry_run, mut confirm) = (false, false);
    let mut it = args.iter().skip(1);
    let mut seen_flags = HashSet::new();
    while let Some(a) = it.next() {
        if !seen_flags.insert(a.as_str()) {
            return Err("duplicate resume argument".into());
        }
        match a.as_str() {
            "--site" => site = it.next().ok_or("missing site")?.to_owned(),
            "--file" => file = Some(it.next().ok_or("missing file")?),
            "--snapshot" => snapshot = Some(it.next().ok_or("missing snapshot path")?),
            "--request" => request = Some(it.next().ok_or("missing request id")?.parse::<i64>()?),
            "--dry-run" => dry_run = true,
            "--confirm" => confirm = true,
            _ => return Err("unsupported resume argument".into()),
        }
    }
    let sites: Vec<_> = match site.as_str() {
        "all" => vec!["boss", "sxs"],
        "boss" => vec!["boss"],
        "sxs" => vec!["sxs"],
        _ => return Err("site boss|sxs|all".into()),
    };
    if op == "inspect" {
        if file.is_some() || dry_run || confirm {
            return Err("invalid inspect argument".into());
        }
        if let Some(id) = request {
            let result = super::local_ipc::status(id)?;
            let request_site = inspection_site(&result, &site)?;
            if let Some(p) = snapshot {
                if !matches!(
                    result["state"].as_str(),
                    Some("complete" | "completed" | "succeeded")
                ) {
                    return Err("inspection has not completed successfully".into());
                }
                if result["result"]["site"] != request_site {
                    return Err("inspection site missing or mismatched".into());
                }
                save_snapshot(p, &result["result"])?;
                return Ok(
                    json!({"request_id":id,"snapshot_saved":true,"site":result["result"]["site"],"state":result["result"]["state"]}),
                );
            }
            let data = &result["result"];
            let mut sections=json!({});
            for key in ["advantage","intention","education","projects","skills"]{
                let x=&data["sections"][key];
                if x["present"]==true{
                    let state=x["state"].as_str().filter(|s|matches!(*s,"empty_display"|"unstructured_display"|"ambiguous_list"|"unknown")).unwrap_or("unknown");
                    sections[key]=json!({"present":true,"state":state,"display_rows":x["display_rows"].as_u64().map(|n|n.min(100)),"structured":false});
                }
            }
            return Ok(
                json!({"request_id":id,"state":result["state"],"site":request_site,"inspection_state":data["state"].as_str().filter(|s|matches!(*s, "partial"|"ready"|"unavailable"|"verification"|"verification_possible"|"login_required"|"guest"|"unsupported_layout"|"unsupported_or_logged_out"|"unknown"|"rate_limited")), "error":data["error"].is_string().then_some("inspection_failed"),"open_account_required":data["open_account_required"].as_bool().unwrap_or(false),"account_verified":false,"fields_available":data["fields"].as_object().map(|m|m.keys().filter(|k|FIELDS.contains(&k.as_str())).collect::<Vec<_>>()),"unavailable":data["unavailable"].as_array().map(|a|a.iter().filter_map(Value::as_str).filter(|k|FIELDS.contains(k)).collect::<Vec<_>>()),"online_updated":false,"sections":sections}),
            );
        }
        if snapshot.is_some() {
            return Err("use --request ID --snapshot FILE after inspection completes".into());
        }
        let mut queued = Vec::new();
        for site in sites {
            match super::local_ipc::submit("resume_inspect", &json!({"site":site})) {
                Ok(mut v) => {
                    v["site"] = json!(site);
                    queued.push(v)
                }
                Err(e) => {
                    queued.push(json!({"site":site,"state":"not_queued","error":e.to_string()}))
                }
            }
        }
        let count = queued.iter().filter(|v| v["state"] == "queued").count();
        if count == 0 {
            return Err(format!("no inspection queued: {}", json!(queued)).into());
        }
        return Ok(json!({"requests":queued,"queued":count,"online_updated":false}));
    }
    if !matches!(op, "diff" | "sync") || request.is_some() || dry_run && confirm {
        return Err(
            "resume diff --site SITE --file JSON [--snapshot JSON] | sync --dry-run".into(),
        );
    }
    if op == "diff" && (dry_run || confirm) {
        return Err("invalid diff flags".into());
    }
    let desired = read_json(file.ok_or("--file required")?)?;
    let old = snapshot.map(|s| read_snapshot(s)).transpose()?;
    if let Some(v) = &old {
        if v["schema"] != 1
            || !v["site"]
                .as_str()
                .is_some_and(|s| ["boss", "sxs"].contains(&s))
            || !v["fields"].is_object()
        {
            return Err("invalid resume snapshot".into());
        }
        if site != "all" && v["site"] != site {
            return Err("snapshot site mismatch".into());
        }
    }
    let mut results = Vec::new();
    for s in sites {
        results.push(compare(s, &desired, old.as_ref())?);
    }
    // Deliberately no live write route until site-specific write selectors,
    // exact DOM precondition and verified save/readback are observed. A flag
    // alone is not sufficient authorization.
    Ok(
        json!({"mode":if confirm{"blocked_unverified_write_adapter"}else{"dry_run"},"sites":results,"online_updated":false,"reason":if confirm{Some("live resume writes disabled; selectors/save verification not confirmed")}else{None}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn encrypted_snapshot_roundtrip_tamper_and_no_overwrite() {
        let root =
            std::env::temp_dir().join(format!("cm-snapshot-security-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("snapshot.json");
        let original = json!({"schema":1,"site":"boss","state":"partial","fields":{"advantage":"Private resume fixture 314159","skills":"Python","unexpected":"should not persist"},"raw_dom":"extra secret"});
        let path_str = path.to_str().unwrap();
        save_snapshot(path_str, &original).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains("Private resume fixture"));
        assert!(!text.contains("raw_dom"));
        assert!(!text.contains("Python"));
        let loaded = read_snapshot(path_str).unwrap();
        assert_eq!(
            loaded["fields"]["advantage"],
            original["fields"]["advantage"]
        );
        assert!(loaded["fields"]["unexpected"].is_null());
        assert!(!loaded.as_object().unwrap().contains_key("raw_dom"));
        assert_eq!(
            compare("boss", &json!({"skills":"Python"}), Some(&loaded)).unwrap()["changes"][0]
                ["state"],
            "unchanged"
        );
        assert!(save_snapshot(path_str, &original).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let mut envelope: Value = serde_json::from_str(&text).unwrap();
        let mut raw = envelope["ciphertext"].as_str().unwrap().as_bytes().to_vec();
        let idx = raw.len() - 8;
        raw[idx] = if raw[idx] == b'0' { b'1' } else { b'0' };
        envelope["ciphertext"] = json!(String::from_utf8(raw).unwrap());
        let tampered = root.join("tampered.json");
        std::fs::write(&tampered, serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(read_snapshot(tampered.to_str().unwrap()).is_err());
        let legacy = root.join("legacy.json");
        let old = serde_json::to_vec(&original).unwrap();
        std::fs::write(&legacy, &old).unwrap();
        assert_eq!(
            read_snapshot(legacy.to_str().unwrap()).unwrap()["fields"]["skills"],
            "Python"
        );
        assert!(save_snapshot(legacy.to_str().unwrap(), &original).is_err());
        assert_eq!(std::fs::read(&legacy).unwrap(), old);
        assert!(absolute_local(Path::new(r"\\example.invalid\share\test.json")).is_err());
        assert!(absolute_local(Path::new(r"C:\test.json:secret")).is_err());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
        for file in [path, tampered, legacy] {
            std::fs::remove_file(file).unwrap()
        }
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn diff_unknown_not_empty() {
        let want = json!({"advantage":"a","skills":"SQL","projects":[{"name":"A"}]});
        let old = json!({"schema":1,"site":"boss","state":"partial","fields":{"advantage":"a","skills":"Python"}});
        let r = compare("boss", &want, Some(&old)).unwrap();
        assert_eq!(
            r["changes"],
            json!([{"field":"advantage","state":"unchanged"},{"field":"projects","state":"needs_inspection"},{"field":"skills","state":"would_update"}])
        );
        assert_eq!(r["online_updated"], false);
        assert!(
            !compare("sxs", &want, Some(&old)).unwrap()["snapshot_available"]
                .as_bool()
                .unwrap()
        );
    }
    #[test]
    fn request_namespace_and_site_are_checked() {
        let login = json!({"op":"login_refresh","args":{"site":"boss"},"state":"complete","result":{"site":"boss"}});
        assert!(inspection_site(&login, "boss")
            .unwrap_err()
            .to_string()
            .contains("not a resume inspection"));
        let good = json!({"op":"resume_inspect","args":{"site":"sxs"},"state":"complete","result":{"site":"sxs"}});
        assert_eq!(inspection_site(&good, "all").unwrap(), "sxs");
        assert!(inspection_site(&good, "boss").is_err());
        let mut wrong = good.clone();
        wrong["result"]["site"] = json!("boss");
        assert!(inspection_site(&wrong, "sxs").is_err());
        wrong["result"] = Value::Null;
        assert!(inspection_site(&wrong, "sxs").is_err());
    }
    #[test]
    fn redacted_snapshot_not_compared_as_value() {
        let old = json!({"schema":1,"site":"boss","state":"partial","fields":{"advantage":"a [号码已隐藏]" ,"projects":[{"name":"A"}]}});
        let r = compare(
            "boss",
            &json!({"advantage":"a","projects":[{"name":"B"}]}),
            Some(&old),
        )
        .unwrap();
        assert_eq!(
            r["changes"],
            json!([{"field":"advantage","state":"needs_inspection"},{"field":"projects","state":"needs_inspection"}])
        );
        assert_eq!(r["account_verified"], false);
    }
    #[test]
    fn reject_duplicates_and_invalid_dates() {
        assert!(validate(&json!({"projects":[{"name":"Ａ"},{"name":"a"}]})).is_err());
        assert!(validate(&json!({"education":[{"school":"A","start":"0000-01"}]})).is_err());
        assert!(validate(&json!({"projects":[{"name":" X "},{"name":"x"}]})).is_err());
        assert!(validate(&json!({"education":[{"school":"A","start":"2024-13"}]})).is_err());
        assert!(
            validate(&json!({"education":[{"school":"A","start":"2024-09","end":"2028-06"}]}))
                .is_ok()
        );
        assert!(validate(&json!({"advantage":""})).is_err());
        assert!(validate(&json!({"unknown":"x"})).is_err());
    }
}
