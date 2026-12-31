use serde_json::{json, Value};
use std::{fs, io, path::Path};

#[cfg(windows)]
mod win {
    use std::{ffi::c_void, io, os::windows::{ffi::OsStrExt, fs::MetadataExt}, path::Path, ptr, slice};
    type Handle = *mut c_void;
    #[repr(C)]
    struct SecAttrs { length:u32, descriptor:*mut c_void, inherit:i32 }
    #[repr(C)]
    struct Acl { revision:u8, sbz1:u8, size:u16, count:u16, sbz2:u16 }
    #[repr(C)]
    struct AceHeader { kind:u8, flags:u8, size:u16 }
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess()->Handle;
        fn CloseHandle(h:Handle)->i32;
        fn LocalFree(h:Handle)->Handle;
        fn CreateDirectoryW(name:*const u16, attrs:*const SecAttrs)->i32;
        fn CreateFileW(name:*const u16,access:u32,share:u32,attrs:*const c_void,creation:u32,flags:u32,template:Handle)->Handle;
        fn GetFileInformationByHandle(file:Handle,info:*mut FileInfo)->i32;
    }
    #[link(name="advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(p:Handle, access:u32, token:*mut Handle)->i32;
        fn GetTokenInformation(token:Handle, class:u32, data:*mut c_void, size:u32, needed:*mut u32)->i32;
        fn ConvertSidToStringSidW(sid:*const c_void, text:*mut *mut u16)->i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(text:*const u16, revision:u32, sd:*mut *mut c_void, size:*mut u32)->i32;
        fn GetNamedSecurityInfoW(name:*const u16, object_type:u32, info:u32, owner:*mut *mut c_void, group:*mut *mut c_void, dacl:*mut *mut Acl, sacl:*mut *mut Acl, sd:*mut *mut c_void)->u32;
        fn GetSecurityDescriptorControl(sd:*const c_void, control:*mut u16, revision:*mut u32)->i32;
        fn GetAce(acl:*const Acl, index:u32, ace:*mut *mut c_void)->i32;
        fn ConvertSecurityDescriptorToStringSecurityDescriptorW(sd:*const c_void, revision:u32, info:u32, text:*mut *mut u16, length:*mut u32)->i32;
        fn GetSecurityDescriptorDacl(sd:*const c_void,present:*mut i32,dacl:*mut *mut Acl,defaulted:*mut i32)->i32;
        fn SetNamedSecurityInfoW(name:*const u16, object_type:u32, info:u32, owner:*mut c_void, group:*mut c_void, dacl:*mut Acl, sacl:*mut Acl)->u32;
    }
    struct Buffer(Handle);
    impl Drop for Buffer {fn drop(&mut self){if !self.0.is_null(){unsafe{LocalFree(self.0);}}}}
    #[repr(C)]
    struct FileInfo{attributes:u32,creation:[u32;2],access:[u32;2],write:[u32;2],volume:u32,size_hi:u32,size_lo:u32,links:u32,index_hi:u32,index_lo:u32}
    pub(super) fn history_object(path:&Path,directory:bool)->io::Result<String>{
        let name=wide(path.as_os_str());
        unsafe{
            // Metadata-only open, no contents or data access. OPEN_REPARSE_POINT avoids following links.
            let h=CreateFileW(name.as_ptr(),0,7,ptr::null(),3,0x00200000 | if directory{0x02000000}else{0},ptr::null_mut());
            if h as isize == -1{return Err(io::Error::last_os_error())}
            let handle=Token(h);let mut info:FileInfo=std::mem::zeroed();
            if GetFileInformationByHandle(handle.0,&mut info)==0{return Err(io::Error::last_os_error())}
            if !directory&&info.links!=1||info.attributes&0x400!=0{return Err(io::Error::new(io::ErrorKind::InvalidInput,"hard link or reparse point"))}
            if (info.attributes&0x10!=0)!=directory{return Err(io::ErrorKind::InvalidInput.into());}
            Ok(format!("{:08x}:{:08x}{:08x}:{:08x}{:08x}",info.volume,info.index_hi,info.index_lo,info.creation[1],info.creation[0]))
        }
    }
    struct Token(Handle);
    impl Drop for Token {fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
    fn wide(s:&std::ffi::OsStr)->Vec<u16>{s.encode_wide().chain(Some(0)).collect()}
    fn sid_text(sid:*const c_void)->io::Result<String>{
        if sid.is_null(){return Err(io::Error::new(io::ErrorKind::InvalidData,"missing owner SID"))}
        unsafe{let mut text=ptr::null_mut(); if ConvertSidToStringSidW(sid,&mut text)==0{return Err(io::Error::last_os_error())}
            let _guard=Buffer(text.cast());let mut len=0;while *text.add(len)!=0{len+=1;}Ok(String::from_utf16_lossy(slice::from_raw_parts(text,len)))}
    }
    fn current_sid()->io::Result<String>{
        unsafe{let mut handle=ptr::null_mut();if OpenProcessToken(GetCurrentProcess(),8,&mut handle)==0{return Err(io::Error::last_os_error());}
            let token=Token(handle);let mut needed=0;GetTokenInformation(token.0,1,ptr::null_mut(),0,&mut needed);
            if needed==0||needed>65536{return Err(io::Error::new(io::ErrorKind::InvalidData,"invalid token information"));}
            let mut data=vec![0usize;(needed as usize+std::mem::size_of::<usize>()-1)/std::mem::size_of::<usize>()];
            if GetTokenInformation(token.0,1,data.as_mut_ptr().cast(),needed,&mut needed)==0{return Err(io::Error::last_os_error())}
            sid_text(*(data.as_ptr() as *const *const c_void))}
    }
    fn create_with_sddl(path:&Path,sddl:&str)->io::Result<()> {
        let name=wide(path.as_os_str());let sddl=wide(std::ffi::OsStr::new(sddl));unsafe{
            let mut sd=ptr::null_mut();if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(),1,&mut sd,ptr::null_mut())==0{return Err(io::Error::last_os_error())}
            let _guard=Buffer(sd);let attrs=SecAttrs{length:std::mem::size_of::<SecAttrs>() as u32,descriptor:sd,inherit:0};
            if CreateDirectoryW(name.as_ptr(),&attrs)==0{return Err(io::Error::last_os_error());}Ok(())
        }
    }
    pub(super) fn create_private_dir(path:&Path)->io::Result<()> {
        let sid=current_sid()?;
        create_with_sddl(path,&format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"))
    }
    pub(super) fn inspect(path:&Path,directory:bool,require_protected:bool)->&'static str {
        let meta=match std::fs::symlink_metadata(path){Ok(v)=>v,Err(e) if e.kind()==io::ErrorKind::NotFound=>return "absent",Err(_)=>return "unverified"};
        if meta.file_attributes()&0x400!=0||meta.is_dir()!=directory{return "unverified";}
        let Ok(current)=current_sid() else{return "unverified"};
        let name=wide(path.as_os_str());
        let mut owner=ptr::null_mut();let mut acl=ptr::null_mut();let mut sd=ptr::null_mut();
        unsafe{
            let rc=GetNamedSecurityInfoW(name.as_ptr(),1,5,&mut owner,ptr::null_mut(),&mut acl,ptr::null_mut(),&mut sd);
            let _guard=Buffer(sd);if rc!=0{return "unverified"}
            if acl.is_null(){return "not_private"} // null DACL grants all
            let allowed=|sid:&str|sid==current||sid=="S-1-5-18"||sid=="S-1-5-32-544";
            let Ok(own)=sid_text(owner) else{return "unverified"};if !allowed(&own){return "not_private"}
            let mut control=0;let mut revision=0;
            if GetSecurityDescriptorControl(sd,&mut control,&mut revision)==0{return "unverified"}
            if require_protected && control&0x1000==0{return "not_private"}
            let mut identities=[false;3];
            for index in 0..(*acl).count as u32 {
                let mut ace=ptr::null_mut();
                if GetAce(acl,index,&mut ace)==0||ace.is_null(){return "unverified"}
                let header=&*(ace as *const AceHeader);
                if header.kind!=0||header.size<20{return "unverified"} // deny/object/callback entries conservatively not certified
                let mask=*(ace.cast::<u8>().add(4).cast::<u32>());
                let Ok(sid)=sid_text(ace.cast::<u8>().add(8).cast())else{return "unverified"};
                if !allowed(&sid){return "not_private"}
                // Require readable/writeable full access for all three trustees;
                // this is deliberately conservative, not an effective-access proof.
                let full=(mask&0x1f01ff)==0x1f01ff||mask&0x10000000!=0;
                let inheritance=!directory||header.flags&3==3;
                let effective=header.flags&8==0;
                if full&&inheritance&&effective{if sid==current{identities[0]=true}if sid=="S-1-5-18"{identities[1]=true}if sid=="S-1-5-32-544"{identities[2]=true}}
            }
            if identities.iter().all(|v|*v){"private"}else{"unverified"}
        }
    }
    /// Snapshot only the existing DACL, not file contents, and refuse foreign owners/reparse points.
    pub(super) fn saved_acl(path:&Path)->io::Result<(String,bool)> {
        let current=current_sid()?;let meta=std::fs::symlink_metadata(path)?;
        if meta.file_attributes()&0x400!=0{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"reparse point"));}
        let name=wide(path.as_os_str());let mut owner=ptr::null_mut();let mut acl=ptr::null_mut();let mut sd=ptr::null_mut();
        unsafe{
            let rc=GetNamedSecurityInfoW(name.as_ptr(),1,5,&mut owner,ptr::null_mut(),&mut acl,ptr::null_mut(),&mut sd);
            let _guard=Buffer(sd);if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32))}
            let owner=sid_text(owner)?;if owner!=current&&owner!="S-1-5-18"&&owner!="S-1-5-32-544"{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"foreign owner"))}
            let mut control=0;let mut revision=0;
            if GetSecurityDescriptorControl(sd,&mut control,&mut revision)==0{return Err(io::Error::last_os_error())}
            let mut text=ptr::null_mut();let mut len=0;
            if ConvertSecurityDescriptorToStringSecurityDescriptorW(sd,1,4,&mut text,&mut len)==0{return Err(io::Error::last_os_error())}
            let _text=Buffer(text.cast());if len<1||len>65536{return Err(io::Error::new(io::ErrorKind::InvalidData,"invalid ACL descriptor length"))}
            let raw=String::from_utf16_lossy(slice::from_raw_parts(text,len as usize)).trim_end_matches('\0').to_owned();
            Ok((raw,control&0x1000!=0))
        }
    }
    pub(super) fn apply_acl(path:&Path,sddl:&str,protected:bool)->io::Result<()> {
        // Recheck owner/reparse status immediately before writing.
        saved_acl(path)?;
        let name=wide(path.as_os_str());let text=wide(std::ffi::OsStr::new(sddl));unsafe{
            let mut sd=ptr::null_mut();if ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(),1,&mut sd,ptr::null_mut())==0{return Err(io::Error::last_os_error())}
            let _guard=Buffer(sd);let mut present=0;let mut defaulted=0;let mut acl=ptr::null_mut();
            if GetSecurityDescriptorDacl(sd,&mut present,&mut acl,&mut defaulted)==0||present==0{return Err(io::Error::new(io::ErrorKind::InvalidData,"not an explicit DACL descriptor"))}
            let rc=SetNamedSecurityInfoW(name.as_ptr(),1,4|if protected{0x80000000}else{0x20000000},ptr::null_mut(),ptr::null_mut(),acl,ptr::null_mut());
            if rc!=0{return Err(io::Error::from_raw_os_error(rc as i32))}Ok(())
        }
    }
    pub(super) fn restrict(path:&Path,directory:bool)->io::Result<()>{
        let sid=current_sid()?;let flags=if directory{"OICI"}else{""};
        apply_acl(path,&format!("D:P(A;{flags};FA;;;{sid})(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)"),true)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn explicit_private_acl_and_child_inheritance(){
            let base=std::env::temp_dir().join(format!("cm-private-test-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            create_private_dir(&base).unwrap();
            assert_eq!(inspect(&base,true,true),"private");
            let child=base.join("fixture.txt");std::fs::write(&child,"synthetic").unwrap();
            assert_eq!(inspect(&child,false,false),"private");
            assert_eq!(std::fs::read_to_string(&child).unwrap(),"synthetic");
            assert!(create_private_dir(&base).is_err()); // never changes existing ACL
            std::fs::remove_file(child).unwrap();std::fs::remove_dir(base).unwrap();
        }
        #[test]
        fn permissive_acl_not_certified(){
            let base=std::env::temp_dir().join(format!("cm-acl-other-test-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
            let sid=current_sid().unwrap();create_with_sddl(&base,&format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FR;;;WD)")).unwrap();
            assert_eq!(inspect(&base,true,true),"not_private");
            std::fs::remove_dir(base).unwrap();
        }
    }
}
pub(super) fn create_data_dir(path:&Path)->io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Ok(()), // existing data never silently changes ACL
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists,"data directory path is not a directory")),
        Err(e) if e.kind()==io::ErrorKind::NotFound => {},
        Err(e) => return Err(e),
    }
    #[cfg(windows)]
    {win::create_private_dir(path).or_else(|e|if e.kind()==io::ErrorKind::AlreadyExists && path.is_dir(){Ok(())}else{Err(e)})}
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder=fs::DirBuilder::new();builder.mode(0o700);
        builder.create(path).or_else(|e|if e.kind()==io::ErrorKind::AlreadyExists && path.is_dir(){Ok(())}else{Err(e)})
    }
}
#[cfg(windows)]
fn state(path:&Path,directory:bool,strict:bool)->&'static str{win::inspect(path,directory,strict)}
#[cfg(not(windows))]
fn state(path:&Path,_directory:bool,_strict:bool)->&'static str {if path.exists(){"unverified"}else{"absent"}}
fn count(statuses:impl Iterator<Item=&'static str>)->Value{
    let mut c=[0u64;4];
    for status in statuses{let i=match status{"private"=>0,"not_private"=>1,"absent"=>2,_=>3};c[i]+=1;}
    json!({"private":c[0],"not_private":c[1],"absent":c[2],"unverified":c[3]})
}
#[cfg(windows)]
fn root_private_file(n:&str)->bool {
    matches!(n,"boss-login-state.json"|"sxs-login-state.json"|"resume-checks.json")
        ||n.starts_with("boss-contact-")&&n.ends_with(".json")||n.starts_with("outreach-index")
}
#[cfg(windows)]
fn targets(root:&Path)->io::Result<Vec<(String,bool)>>{
    let mut out=Vec::new();
    let data=root.join("data");
    // Never follow subdirectories (including WebView2 profiles or junctions).
    // Unknown extant directories are blocked before any ACL change.
    if data.exists(){
        win::saved_acl(&data)?;
        if !data.is_dir(){return Err(io::Error::new(io::ErrorKind::InvalidInput,"invalid data directory"));}
        out.push(("data".into(),true));
        for entry in fs::read_dir(&data)?{
            let entry=entry?; let f=entry.file_name().into_string().map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"invalid filename"))?;
            if !["career-v3.sqlite3","career-v3.sqlite3-wal","career-v3.sqlite3-shm","career-v3.sqlite3-journal"].contains(&f.as_str()) || !entry.file_type()?.is_file() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput,"unrecognized data entry; leave directory unchanged"));
            }
            out.push((format!("data/{f}"),false));
        }
    }
    for entry in fs::read_dir(root)? {
        let entry=entry?;let filename=entry.file_name();let f=filename.to_string_lossy();
        if root_private_file(&f){
            if !entry.file_type()?.is_file(){return Err(io::Error::new(io::ErrorKind::InvalidInput,"unexpected private root entry"))}
            out.push((f.into_owned(),false));
        }
    }
    if out.len()>10000{return Err(io::Error::new(io::ErrorKind::InvalidInput,"too many private files; explicit migration required"))}
    Ok(out)
}
#[cfg(windows)]
fn restore_relative(root:&Path, records:&[Value])->io::Result<usize>{
    if records.len()>10000{return Err(io::Error::new(io::ErrorKind::InvalidData,"too many ACL records"))}
    let mut prepared=Vec::new();let mut unique=std::collections::BTreeSet::new();
    for r in records{
        let rel=r["relative"].as_str().ok_or(io::ErrorKind::InvalidData)?;
        let allowed=rel=="data"||rel.strip_prefix("data/").is_some_and(|n|["career-v3.sqlite3","career-v3.sqlite3-wal","career-v3.sqlite3-shm","career-v3.sqlite3-journal"].contains(&n))||(!rel.contains(['/','\\',':'])&&root_private_file(rel));
        if !allowed||!unique.insert(rel){return Err(io::ErrorKind::InvalidData.into());}
        let path=root.join(rel);let dacl=r["dacl"].as_str().filter(|s|s.starts_with("D:")&&s.len()<=65536).ok_or(io::ErrorKind::InvalidData)?;
        let protected=r["protected"].as_bool().ok_or(io::ErrorKind::InvalidData)?;
        // Verify every record and existing path before doing any restores.
        win::saved_acl(&path)?;prepared.push((path,dacl,protected));
    }
    // Parent first so inherited permissions are re-established prior to child rollback.
    prepared.sort_by_key(|(p,_,_)|p!=&root.join("data"));
    let mut restored=0;
    for (path,dacl,protected) in prepared{win::apply_acl(&path,dacl,protected)?;restored+=1;}
    Ok(restored)
}
#[cfg(windows)]
pub(super) fn protect(root:&Path)->Result<Value,String>{
    let run=|| -> io::Result<Value>{
        let list=targets(root)?;
        if list.is_empty(){return Ok(json!({"changed":0,"scope":"no existing protected targets","application_encryption":false}));}
        // Snapshot ALL old descriptors before a parent directory can propagate inheritable ACLs.
        let mut records=Vec::with_capacity(list.len());
        for (rel,_) in &list{
            let (dacl,protected)=win::saved_acl(&root.join(rel))?;
            records.push(json!({"relative":rel,"dacl":dacl,"protected":protected}));
        }
        let id=format!("cm-privacy-rollback-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        let dir=root.join(&id);win::create_private_dir(&dir)?;
        let manifest=dir.join("acl.json");let raw=json!({"version":1,"records":records}).to_string();
        if raw.len()>8*1024*1024{return Err(io::Error::new(io::ErrorKind::InvalidData,"ACL manifest exceeds limit"));}
        use std::io::Write;
        let mut out=fs::OpenOptions::new().write(true).create_new(true).open(manifest)?;out.write_all(raw.as_bytes())?;out.sync_all()?;drop(out);
        let result=(|| -> io::Result<usize>{
            let mut changed=0;
            for (rel,directory) in &list {
                let path=root.join(rel);win::restrict(&path,*directory)?;
                if state(&path,*directory,true)!="private"{return Err(io::Error::other("ACL verification failed"))}
                changed+=1;
            }
            Ok(changed)
        })();
        match result{
            Ok(changed)=>Ok(json!({"changed":changed,"rollback_id":id,"application_encryption":false,"scope":"data directory and known sensitive root files only","reviews_and_backups_unchanged":true})),
            Err(_)=>{let recovered=restore_relative(root,&records).is_ok();Ok(json!({"changed":if recovered{json!(0)}else{Value::Null},"error":"protection failed","rollback_succeeded":recovered,"rollback_id":id,"application_encryption":false}))}
        }
    };
    run().map_err(|_|"privacy protection refused: invalid target / inaccessible owner or ACL / rollback manifest could not be saved; no protection result certified".into())
}
#[cfg(windows)]
pub(super) fn rollback(root:&Path,id:&str)->Result<Value,String>{
    use std::io::Read;
    let suffix=id.strip_prefix("cm-privacy-rollback-").filter(|s|!s.is_empty()&&s.chars().all(|c|c.is_ascii_digit()||c=='-')).ok_or("invalid rollback ID")?;
    if suffix.len()>80{return Err("invalid rollback ID".into());}
    let dir=root.join(id);
    if state(&dir,true,true)!="private"||state(&dir.join("acl.json"),false,false)!="private"{return Err("unverified rollback manifest location".into())}
    let run=|| -> io::Result<Value>{
        let mut text=Vec::new();fs::File::open(dir.join("acl.json"))?.take(8*1024*1024+1).read_to_end(&mut text)?;
        if text.len()>8*1024*1024{return Err(io::ErrorKind::InvalidData.into())}
        let v:Value=serde_json::from_slice(&text)?;if v["version"]!=1{return Err(io::ErrorKind::InvalidData.into())}
        let records=v["records"].as_array().ok_or(io::ErrorKind::InvalidData)?;
        let restored=restore_relative(root,records)?;Ok(json!({"restored":restored,"application_encryption":false}))
    };
    run().map_err(|_|"rollback blocked or incomplete; manifest retained".into())
}
#[cfg(not(windows))]
pub(super) fn protect(_root:&Path)->Result<Value,String>{Err("explicit ACL protection is Windows-only".into())}
#[cfg(not(windows))]
pub(super) fn rollback(_root:&Path,_id:&str)->Result<Value,String>{Err("explicit ACL rollback is Windows-only".into())}
pub(super) fn new_private_dir(path:&Path)->Result<(),String>{
    #[cfg(windows)] {win::create_private_dir(path).map_err(|_|"new private directory creation failed (must not already exist)".into())}
    #[cfg(not(windows))] {use std::os::unix::fs::DirBuilderExt;let mut b=fs::DirBuilder::new();b.mode(0o700);b.create(path).map_err(|_|"new private directory creation failed (must not already exist)".into())}
}
#[cfg(all(windows,test))]
#[test]
fn protects_and_restores_only_known_targets(){
    let base=std::env::temp_dir().join(format!("cm-privacy-roundtrip-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&base).unwrap();fs::create_dir(base.join("data")).unwrap();
    fs::write(base.join("data/career-v3.sqlite3"),b"synthetic").unwrap();
    fs::write(base.join("boss-contact-fixture.json"),b"synthetic").unwrap();
    fs::write(base.join("unrelated"),b"untouched").unwrap();
    let before=win::saved_acl(&base.join("data")).unwrap();
    let child_before=win::saved_acl(&base.join("data/career-v3.sqlite3")).unwrap();
    let root_file_before=win::saved_acl(&base.join("boss-contact-fixture.json")).unwrap();
    let unrelated=win::saved_acl(&base.join("unrelated")).unwrap();
    let result=protect(&base).unwrap();assert_eq!(result["changed"],3);
    assert_eq!(state(&base.join("data"),true,true),"private");
    assert_eq!(state(&base.join("boss-contact-fixture.json"),false,false),"private");
    assert_eq!(win::saved_acl(&base.join("unrelated")).unwrap(),unrelated);
    let id=result["rollback_id"].as_str().unwrap();
    let reverted=rollback(&base,id).unwrap();assert_eq!(reverted["restored"],3);
    // Windows may add the auto-inherited marker when it reapplies a DACL.
    // Require unchanged protection and the same ordered access entries.
    for (name, original) in [
        ("data", before),
        ("data/career-v3.sqlite3", child_before),
        ("boss-contact-fixture.json", root_file_before),
    ] {
        let restored = win::saved_acl(&base.join(name)).unwrap();
        assert_eq!(original.1, restored.1, "{name}");
        assert!(acl_semantically_equal(&original.0, &restored.0), "{name}");
    }
    assert_eq!(fs::read(base.join("data/career-v3.sqlite3")).unwrap(),b"synthetic");
    fs::remove_file(base.join("data/career-v3.sqlite3")).unwrap();fs::remove_dir(base.join("data")).unwrap();
    fs::remove_file(base.join("boss-contact-fixture.json")).unwrap();fs::remove_file(base.join("unrelated")).unwrap();
    fs::remove_file(base.join(id).join("acl.json")).unwrap();fs::remove_dir(base.join(id)).unwrap();fs::remove_dir(base).unwrap();
}
#[cfg(all(windows,test))]
#[test]
fn unknown_data_child_refused_without_acl_change(){
    let base=std::env::temp_dir().join(format!("cm-privacy-unknown-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&base).unwrap();fs::create_dir(base.join("data")).unwrap();fs::create_dir(base.join("data/subdir")).unwrap();
    let before=win::saved_acl(&base.join("data")).unwrap();
    assert!(protect(&base).is_err());assert_eq!(win::saved_acl(&base.join("data")).unwrap(),before);
    assert_eq!(fs::read_dir(&base).unwrap().count(),1);
    fs::remove_dir(base.join("data/subdir")).unwrap();fs::remove_dir(base.join("data")).unwrap();fs::remove_dir(base).unwrap();
}
#[cfg(windows)]
const HISTORY_MAX:usize=4096;
#[cfg(windows)]
fn history_roots(root:&Path)->io::Result<(std::path::PathBuf,std::path::PathBuf)>{
    let build=root.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if root.file_name().and_then(|s|s.to_str())!=Some("CareerMatrix-3.0-Quick")||build.file_name().and_then(|s|s.to_str())!=Some("build")||!root.join("portable.txt").is_file(){return Err(io::ErrorKind::InvalidInput.into())}
    // Do not permit a portable root or immediate parent to be a junction/reparse point.
    win::saved_acl(root)?;win::saved_acl(build)?;
    Ok((fs::canonicalize(root)?,fs::canonicalize(build)?))
}
#[cfg(windows)]
fn history_resolve(quick:&Path,build:&Path,scope:&str,relative:&str)->io::Result<std::path::PathBuf>{
    let base=match scope{"backup"=>build,"review"=>quick,_=>return Err(io::ErrorKind::InvalidInput.into())};
    let prefix=if scope=="backup"{"backup-"}else{"review-"};
    let chunks:Vec<_>=relative.split('/').collect();
    if chunks.is_empty()||chunks.len()>20||!chunks[0].starts_with(prefix)||chunks.iter().any(|s|s.is_empty()||*s=="."||*s==".."||s.contains(char::from(92))||s.contains(':')||s.ends_with(['.',' '])){return Err(io::ErrorKind::InvalidInput.into())}
    let mut path=base.to_path_buf();
    for chunk in chunks {
        path.push(chunk);
        // Every component must still be owned and not a reparse point.
        win::saved_acl(&path)?;
        let canon=fs::canonicalize(&path)?;
        if !canon.starts_with(base){return Err(io::ErrorKind::InvalidInput.into());}
    }
    Ok(path)
}
#[cfg(windows)]
fn walk_history(base:&Path,scope:&str,rel:String,depth:usize,out:&mut Vec<Value>)->io::Result<()>{
    if depth>20||out.len()>=HISTORY_MAX{return Err(io::ErrorKind::InvalidData.into())}
    let path=base.join(&rel);let canon=fs::canonicalize(&path)?;
    if !canon.starts_with(base){return Err(io::ErrorKind::InvalidInput.into())}
    let (dacl,protected)=win::saved_acl(&path)?;
    let ft=fs::symlink_metadata(&path)?.file_type();
    if !ft.is_file()&&!ft.is_dir(){return Err(io::ErrorKind::InvalidInput.into())}
    let object_id=win::history_object(&path,ft.is_dir())?;
    out.push(json!({"scope":scope,"relative":rel,"directory":ft.is_dir(),"dacl":dacl,"protected":protected,"object_id":object_id}));
    if ft.is_dir(){
        for child in fs::read_dir(&path)? {
            let child=child?;let name=child.file_name().into_string().map_err(|_|io::ErrorKind::InvalidData)?;
            if name.contains(['/',':'])||name.contains(char::from(92))||name.ends_with(['.',' ']){return Err(io::ErrorKind::InvalidInput.into())}
            walk_history(base,scope,format!("{rel}/{name}"),depth+1,out)?;
        }
    }
    Ok(())
}
#[cfg(windows)]
fn history_scan(root:&Path)->io::Result<Vec<Value>>{
    let (quick,build)=history_roots(root)?;let mut rows=Vec::new();
    for (base,scope,prefix) in [(&quick,"review","review-"),(&build,"backup","backup-")]{
        for item in fs::read_dir(base)? {
            let item=item?;let name=item.file_name();let name=name.to_str().ok_or(io::ErrorKind::InvalidData)?;
            if !name.starts_with(prefix){continue}
            if !item.file_type()?.is_dir(){return Err(io::ErrorKind::InvalidInput.into())}
            walk_history(base,scope,name.to_owned(),1,&mut rows)?;
        }
    }
    Ok(rows)
}
#[cfg(windows)]
fn history_validate<'a>(root:&Path,records:&'a[Value])->io::Result<Vec<(std::path::PathBuf,bool,&'a str,bool,&'a str)>>{
    if records.len()>HISTORY_MAX{return Err(io::ErrorKind::InvalidData.into())}
    let (quick,build)=history_roots(root)?;
    let mut prepared=Vec::new();let mut unique=std::collections::BTreeSet::new();
    for record in records {
        let scope=record["scope"].as_str().ok_or(io::ErrorKind::InvalidData)?;
        let rel=record["relative"].as_str().ok_or(io::ErrorKind::InvalidData)?;
        let path=history_resolve(&quick,&build,scope,rel)?;
        if !unique.insert(path.clone()){return Err(io::ErrorKind::InvalidData.into())}
        let directory=record["directory"].as_bool().ok_or(io::ErrorKind::InvalidData)?;
        let t=fs::symlink_metadata(&path)?.file_type();
        if t.is_dir()!=directory||!directory&&!t.is_file(){return Err(io::ErrorKind::InvalidData.into())}
        let object=record["object_id"].as_str().ok_or(io::ErrorKind::InvalidData)?;
        if object!=win::history_object(&path,directory)?{return Err(io::Error::new(io::ErrorKind::InvalidInput,"history object replaced"))}
        let dacl=record["dacl"].as_str().filter(|s|s.starts_with("D:")&&s.len()<=65536).ok_or(io::ErrorKind::InvalidData)?;
        let protected=record["protected"].as_bool().ok_or(io::ErrorKind::InvalidData)?;
        prepared.push((path,directory,dacl,protected,object));
    }
    // Re-scan BEFORE modifying, to refuse newly created descendants that otherwise might
    // inherit changed permissions without a rollback record. Also detects removed entries.
    let actual=history_scan(root)?;
    let actual_set=actual.iter().map(|v|(v["scope"].as_str().unwrap(),v["relative"].as_str().unwrap(),v["directory"].as_bool().unwrap(),v["object_id"].as_str().unwrap())).collect::<std::collections::BTreeSet<_>>();
    let saved_set=records.iter().map(|v|(v["scope"].as_str().unwrap(),v["relative"].as_str().unwrap(),v["directory"].as_bool().unwrap(),v["object_id"].as_str().unwrap())).collect::<std::collections::BTreeSet<_>>();
    if actual_set!=saved_set{return Err(io::Error::new(io::ErrorKind::InvalidInput,"history tree changed; no ACL changes admitted"))}
    prepared.sort_by_key(|(p,_,_,_,_)|p.components().count());
    Ok(prepared)
}
#[cfg(windows)]
fn acl_semantically_equal(before:&str,after:&str)->bool{
    // Win32 SetNamedSecurityInfoW may add the automatically inherited (AI)
    // control marker even when all ACEs and protected/AR state are restored.
    // Compare only this OS-generated marker loosely; do not alter ACEs,
    // order, masks, subjects, inheritance flags, P or AR.
    let normal=|text:&str| -> Option<String>{
        let dacl=text.strip_prefix("D:")?;
        let (prefix,aces)=dacl.split_once('(')?;
        let mut rest=prefix;let mut keep=String::new();
        while !rest.is_empty(){
            if let Some(next)=rest.strip_prefix("AI"){rest=next;}
            else if let Some(next)=rest.strip_prefix("AR"){keep.push_str("AR");rest=next;}
            else if let Some(next)=rest.strip_prefix('P'){keep.push('P');rest=next;}
            else{return None}
        }
        Some(format!("D:{keep}({aces}"))
    };
    before==after||matches!((normal(before),normal(after)),(Some(a),Some(b)) if a==b)
}
#[cfg(all(windows,test))]
#[test]
fn history_acl_compare_ignores_only_auto_inherited_marker(){
    let a="D:PAR(A;OICI;FA;;;SY)(A;ID;FR;;;BA)";
    let b="D:PAIAR(A;OICI;FA;;;SY)(A;ID;FR;;;BA)";
    assert!(acl_semantically_equal(a,b));
    assert!(!acl_semantically_equal(a,"D:AIAR(A;OICI;FA;;;SY)(A;ID;FR;;;BA)"));
    assert!(!acl_semantically_equal(a,"D:PAI(A;OICI;FA;;;SY)(A;ID;FR;;;BA)"));
    assert!(!acl_semantically_equal(a,"D:PAIAR(A;OICI;FR;;;SY)(A;ID;FR;;;BA)"));
    assert!(!acl_semantically_equal(a,"D:PAIAR(A;ID;FR;;;BA)(A;OICI;FA;;;SY)"));
    assert!(!acl_semantically_equal(a,"D:PAIAR(A;OICI;FA;;;SY)(A;CI;FR;;;BA)"));
    assert!(!acl_semantically_equal(a,"D:PAIAR(A;OICI;FA;;;WD)(A;ID;FR;;;BA)"));
    assert!(!acl_semantically_equal("D:NO_ACCESS_CONTROL","D:AINO_ACCESS_CONTROL"));
}
#[cfg(windows)]
fn history_restore(root:&Path,rows:&[Value])->io::Result<usize>{
    let prepared=history_validate(root,rows)?;
    for (p,directory,acl,protected,id) in &prepared{if *id!=win::history_object(p,*directory)?{return Err(io::ErrorKind::InvalidInput.into())}win::apply_acl(p,acl,*protected)?;}
    for (p,_,acl,protected,_) in &prepared {
        let current=win::saved_acl(p)?;
        if !acl_semantically_equal(acl,&current.0)||current.1!=*protected{return Err(io::Error::other("ACL restore entries or inheritance state differ"))}
    }
    Ok(prepared.len())
}
#[cfg(windows)]
pub(super) fn protect_history(root:&Path)->Result<Value,String>{
    let run=|| -> io::Result<Value>{
        let rows=history_scan(root)?;
        if rows.is_empty(){return Ok(json!({"changed":0,"history_objects":0,"application_encryption":false}));}
        let prepared=history_validate(root,&rows)?;
        let id=format!("cm-history-rollback-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        let raw=json!({"version":1,"records":rows}).to_string();
        if raw.len()>8*1024*1024{return Err(io::ErrorKind::InvalidData.into())}
        let dir=root.join(&id);win::create_private_dir(&dir)?;
        use std::io::Write;
        let manifest=dir.join("acl.json");let mut out=fs::OpenOptions::new().write(true).create_new(true).open(manifest)?;
        out.write_all(raw.as_bytes())?;out.sync_all()?;drop(out);
        let applied=(|| -> io::Result<usize>{
            for (p,directory,_,_,id) in &prepared{if *id!=win::history_object(p,*directory)?{return Err(io::ErrorKind::InvalidInput.into())}win::restrict(p,*directory)?;if state(p,*directory,true)!="private"{return Err(io::Error::other("ACL verification failed"));}}
            Ok(prepared.len())
        })();
        match applied{
            Ok(changed)=>Ok(json!({"changed":changed,"history_objects":rows.len(),"rollback_id":id,"application_encryption":false,"scope":"historical backup and review trees only"})),
            Err(_)=>{let recovered=history_restore(root,&rows).is_ok();Ok(json!({"changed":if recovered{json!(0)}else{Value::Null},"error":"history protection failed","rollback_succeeded":recovered,"rollback_id":id,"application_encryption":false}))}
        }
    };
    run().map_err(|_|"history protection refused: portable root, owner, links, bounded tree, or manifest preflight failed; no protection result certified".into())
}
#[cfg(windows)]
pub(super) fn rollback_history(root:&Path,id:&str)->Result<Value,String>{
    use std::io::Read;
    history_roots(root).map_err(|_|"invalid portable root")?;
    let suffix=id.strip_prefix("cm-history-rollback-").filter(|v|!v.is_empty()&&v.len()<80&&v.chars().all(|c|c.is_ascii_digit()||c=='-')).ok_or("invalid history rollback ID")?;
    if suffix.is_empty(){return Err("invalid history rollback ID".into())}
    let dir=root.join(id);let manifest=dir.join("acl.json");
    if state(&dir,true,true)!="private"||state(&manifest,false,false)!="private"{return Err("unverified history rollback manifest".into())}
    let run=|| -> io::Result<Value>{
        let mut text=Vec::new();fs::File::open(manifest)?.take(8*1024*1024+1).read_to_end(&mut text)?;
        if text.len()>8*1024*1024{return Err(io::ErrorKind::InvalidData.into())}
        let v:Value=serde_json::from_slice(&text)?;if v["version"]!=1{return Err(io::ErrorKind::InvalidData.into())}
        let rows=v["records"].as_array().ok_or(io::ErrorKind::InvalidData)?;
        Ok(json!({"restored":history_restore(root,rows)?,"effective_acl_restored":true,"application_encryption":false}))
    };
    run().map_err(|_|"history rollback blocked or incomplete; manifest retained".into())
}
#[cfg(not(windows))]
pub(super) fn protect_history(_root:&Path)->Result<Value,String>{Err("history ACL protection is Windows-only".into())}
#[cfg(not(windows))]
pub(super) fn rollback_history(_root:&Path,_id:&str)->Result<Value,String>{Err("history ACL rollback is Windows-only".into())}
#[cfg(all(windows,test))]
#[test]
fn history_acl_roundtrip_and_hardlink_refusal(){
    let temp=std::env::temp_dir().join(format!("cm-history-test-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let build=temp.join("build");let root=build.join("CareerMatrix-3.0-Quick");
    fs::create_dir_all(&root).unwrap();fs::write(root.join("portable.txt"),b"fixture").unwrap();
    fs::create_dir_all(build.join("backup-test/nested")).unwrap();
    fs::write(build.join("backup-test/nested/synthetic.sqlite3"),b"fixture").unwrap();
    fs::create_dir(root.join("review-test")).unwrap();fs::write(root.join("review-test/synthetic.json"),b"fixture").unwrap();
    fs::write(root.join("unrelated"),b"fixture").unwrap();
    let unrelated=win::saved_acl(&root.join("unrelated")).unwrap();
    let before=history_scan(&root).unwrap();
    // A hard link to unrelated content must block the entire operation before ACL edits.
    fs::hard_link(root.join("unrelated"),root.join("review-test/linked")).unwrap();
    assert!(protect_history(&root).is_err());
    assert_eq!(win::saved_acl(&root.join("unrelated")).unwrap(),unrelated);
    fs::remove_file(root.join("review-test/linked")).unwrap();
    let result=protect_history(&root).unwrap();assert_eq!(result["changed"],5);
    let id=result["rollback_id"].as_str().unwrap();
    for v in history_scan(&root).unwrap(){
        let scope=v["scope"].as_str().unwrap();let rel=v["relative"].as_str().unwrap();let base=if scope=="review"{&root}else{&build};
        assert_eq!(state(&base.join(rel),v["directory"].as_bool().unwrap(),true),"private");
    }
    // Reject same-path replacement even if the tree's names are unchanged.
    let fixture=root.join("review-test/synthetic.json");let original=root.join("temporary-original");
    fs::rename(&fixture,&original).unwrap();fs::write(&fixture,b"replacement").unwrap();
    assert!(rollback_history(&root,id).is_err());
    fs::remove_file(&fixture).unwrap();fs::rename(&original,&fixture).unwrap();
    assert_eq!(rollback_history(&root,id).unwrap()["restored"],5);
    let after=history_scan(&root).unwrap();
    assert_eq!(before.len(),after.len());
    for original in &before {
        let restored=after.iter().find(|v|v["scope"]==original["scope"]&&v["relative"]==original["relative"]).unwrap();
        assert!(acl_semantically_equal(original["dacl"].as_str().unwrap(),restored["dacl"].as_str().unwrap()));
        for key in ["scope","relative","directory","protected","object_id"]{assert_eq!(original[key],restored[key]);}
    }
    assert_eq!(win::saved_acl(&root.join("unrelated")).unwrap(),unrelated);
    assert_eq!(fs::read(build.join("backup-test/nested/synthetic.sqlite3")).unwrap(),b"fixture");
    fs::remove_file(build.join("backup-test/nested/synthetic.sqlite3")).unwrap();fs::remove_dir(build.join("backup-test/nested")).unwrap();fs::remove_dir(build.join("backup-test")).unwrap();
    fs::remove_file(root.join("review-test/synthetic.json")).unwrap();fs::remove_dir(root.join("review-test")).unwrap();fs::remove_file(root.join("unrelated")).unwrap();
    fs::remove_file(root.join(id).join("acl.json")).unwrap();fs::remove_dir(root.join(id)).unwrap();fs::remove_file(root.join("portable.txt")).unwrap();fs::remove_dir(root).unwrap();fs::remove_dir(build).unwrap();fs::remove_dir(temp).unwrap();
}
/// Store only fixed sensitive cache names. Atomic replacement must not
/// inherit the less restrictive ACL of the portable executable directory.
pub(super) fn write_private_json(root:&Path,name:&str,value:&Value)->Result<(),String>{
    if !matches!(name,"boss-login-state.json"|"sxs-login-state.json"|"outreach-index.json"|"resume-checks.json"){return Err("invalid private cache name".into())}
    let bytes=serde_json::to_vec(value).map_err(|_|"private cache JSON serialization failed")?;
    if bytes.len()>8*1024*1024{return Err("private cache exceeds size limit".into())}
    let run=|| -> io::Result<()>{
        let target=root.join(name);
        #[cfg(windows)] {
            win::saved_acl(root)?;
            match fs::symlink_metadata(&target){
                Ok(m) if m.is_file()=>{win::saved_acl(&target)?;win::history_object(&target,false)?;}
                Ok(_)=>return Err(io::ErrorKind::InvalidInput.into()),
                Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
                Err(e)=>return Err(e),
            }
        }
        #[cfg(not(windows))]
        {
            match fs::symlink_metadata(&target){
                Ok(m) if m.is_file()=>{},
                Ok(_)=>return Err(io::ErrorKind::InvalidInput.into()),
                Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
                Err(e)=>return Err(e),
            }
        }
        let dir=root.join(format!("cm-cache-write-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
        new_private_dir(&dir).map_err(io::Error::other)?;
        let temp=dir.join("payload.json");
        let result=(|| -> io::Result<()>{
            use std::io::Write;
            let mut options=fs::OpenOptions::new();options.write(true).create_new(true);
            #[cfg(not(windows))] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
            let mut out=options.open(&temp)?;
            #[cfg(windows)] {
                // New file inherits the private temporary directory; also
                // protect its own DACL before writing, retaining it during move.
                win::restrict(&temp,false)?;
                if state(&temp,false,true)!="private"{return Err(io::Error::other("private temp ACL not certified"))}
            }
            out.write_all(&bytes)?;out.sync_all()?;drop(out);
            #[cfg(windows)]
            {if target.exists(){win::saved_acl(&target)?;win::history_object(&target,false)?;}}
            fs::rename(&temp,&target)?;
            #[cfg(windows)]
            {if state(&target,false,true)!="private"{return Err(io::Error::other("private replacement ACL not certified"))}}
            Ok(())
        })();
        // A failed write/rename never discloses content to a broad temp directory.
        // Never recursively remove any directory or clean other processes' files.
        if temp.exists(){let _=fs::remove_file(&temp);}
        let _=fs::remove_dir(&dir);
        result
    };
    run().map_err(|_|"private cache write failed; check local storage".into())
}
#[cfg(all(windows,test))]
#[test]
fn private_cache_replacements_keep_acl_and_refuse_links(){
    let base=std::env::temp_dir().join(format!("cm-cache-acl-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&base).unwrap();
    let name="boss-login-state.json";let target=base.join(name);
    // Existing legacy file may inherit a broad parent; every replacement must
    // have explicit private ACL despite that parent's permissions.
    fs::write(&target,b"legacy").unwrap();
    for i in 0..3 {
        let value=json!({"synthetic":i});
        write_private_json(&base,name,&value).unwrap();
        assert_eq!(state(&target,false,true),"private");
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&target).unwrap()).unwrap(),value);
        assert_eq!(fs::read_dir(&base).unwrap().count(),1);
    }
    assert!(write_private_json(&base,"../other.json",&json!({})).is_err());
    let link=base.join("outside-fixture");fs::hard_link(&target,&link).unwrap();
    assert!(write_private_json(&base,name,&json!({"synthetic":99})).is_err());
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&link).unwrap()).unwrap()["synthetic"],2);
    fs::remove_file(link).unwrap();fs::remove_file(target).unwrap();fs::remove_dir(base).unwrap();
}
/// Only file metadata / ACLs. No path, contents, SID or identifying filename returned.
pub(super) fn status(root:&Path)->Value{
    let folder=root.join("data");
    let db_files=count(["career-v3.sqlite3","career-v3.sqlite3-wal","career-v3.sqlite3-shm","career-v3.sqlite3-journal"].into_iter().map(|n|state(&folder.join(n),false,false)));
    let root_files=fs::read_dir(root).ok().map(|list|count(list.filter_map(Result::ok).filter(|e| {
        let f=e.file_name();let f=f.to_string_lossy();
        matches!(f.as_ref(),"boss-login-state.json"|"sxs-login-state.json"|"resume-checks.json")||f.starts_with("boss-contact-")&&f.ends_with(".json")||f.starts_with("outreach-index")
    }).map(|e|state(&e.path(),false,false)))).unwrap_or(json!(null));
    let review_dirs=fs::read_dir(root).ok().map(|list|count(list.filter_map(Result::ok).filter(|e|e.file_name().to_string_lossy().starts_with("review-")).map(|e|state(&e.path(),true,true)))).unwrap_or(json!(null));
    let backup_dirs=root.parent().and_then(|p|fs::read_dir(p).ok()).map(|list|count(list.filter_map(Result::ok).filter(|e|e.file_name().to_string_lossy().starts_with("backup-")).filter(|e|e.file_type().is_ok_and(|t|t.is_dir())).map(|e|state(&e.path(),true,true)))).unwrap_or(json!(null));
    json!({"data_directory":state(&folder,true,true),"sqlite_files":db_files,"sensitive_root_files":root_files,"review_directories_only":review_dirs,"backup_directories_only":backup_dirs,"application_encryption":false,"acl_scope":"current user, SYSTEM, Administrators; does not protect same-user processes, offline disk copies, or arbitrary files outside inspected categories","actual_data_changed":false})
}
