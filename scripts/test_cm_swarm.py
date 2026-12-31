"""Independent CLI smoke/size benchmark. Uses only synthetic portable databases."""
import argparse
import json
import pathlib
import shutil
import sqlite3
import statistics
import subprocess
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
QUICK = ROOT / "desktop/build/CareerMatrix-3.0-Quick/cm.exe"

def run(exe,*args):
    before = time.perf_counter()
    p = subprocess.run([str(exe),*args],cwd=exe.parent,capture_output=True,timeout=20,creationflags=0x08000000)
    elapsed = (time.perf_counter()-before)*1000
    out = json.loads(p.stdout.decode("utf-8-sig"))
    return p.returncode,out,len(p.stdout),elapsed

def fixture(exe,path):
    path.mkdir(exist_ok=True,parents=True)
    target=path/"cm.exe"
    shutil.copy2(exe,target)
    (path/"portable.txt").touch()
    # status only initializes the isolated schema; no desktop app present.
    code,_,_,_=run(target,"status")
    assert code==0
    db=sqlite3.connect(path/"data/career-v3.sqlite3")
    profile=dict(city="成都",target="AI Agent 实习",keywords="AI Agent,Python 后端",education="本科 2028届",facts="Python 项目")
    db.execute("insert into local_profile values(1,?)",(json.dumps(profile,ensure_ascii=False),))
    for i in range(50):
        site="https://www.zhipin.com/job_detail/" if i%2==0 else "https://www.shixiseng.com/intern/inn_"
        url=site+f"test{i:03d}"+(".html" if i%2==0 else "")
        job=dict(kind="job",title=f"AI Agent 实习 {i}",company="测试公司",url=url,location="成都" if i%5!=0 else "北京",education="本科",description="参与AI Agent开发，Python后端接口维护、测试与项目文档，每周到岗四天。", match_status="matched" if i%5!=0 else "review")
        db.execute("insert into feed(k,payload,created,pinned,done) values(?,?,?,?,0)",(url,json.dumps(job,ensure_ascii=False),i,0))
    db.commit()
    db.close()
    return target

def summarize(exe):
    metrics={}
    for name,args in (("jobs",["jobs"]),("preview",["jobs","run","--limit","50"]),("login",["login"]),("status",["status"])):
        measurements=[run(exe,*args) for _ in range(5)]
        assert all(x[0]==0 for x in measurements),name
        metrics[name] = dict(bytes=measurements[0][2],median_ms=round(statistics.median(x[3] for x in measurements),2))
        if name=="jobs": assert len(measurements[0][1]["untrusted_items"])==50
        if name=="preview":
            result=measurements[0][1]
            assert result["sent"]==0 and result["processed"]==50,result.keys()
    db=sqlite3.connect(exe.parent/"data/career-v3.sqlite3")
    assert db.execute("select count(*) from feed where json_extract(payload,'$.body') is not null").fetchone()[0]==0
    db.close()
    return metrics

def extended(exe):
    """All commands operate exclusively on our isolated synthetic portable dir."""
    results={}
    def check(name, args, expect_ok=True, predicate=lambda v:True):
        rc,value,n,elapsed=run(exe,*args)
        assert (rc==0)==expect_ok,(name,rc,list(value))
        assert predicate(value),(name,list(value))
        results[name]=True
    check("out_of_bounds",["jobs","run","--limit","501"],False)
    check("offline_scan_requires_live_instance",["jobs","run","--live","--limit","50"],False)
    check("offline_login_refresh_rejected",["login","refresh","--site","all"],False)
    check("offline_inspect_rejected",["resume","inspect","--site","boss"],False)
    want=exe.parent/"desired.json"
    snap=exe.parent/"current.json"
    want.write_text(json.dumps({"skills":"Rust","projects":[{"name":"Demo"}]},ensure_ascii=False),encoding="utf8")
    snap.write_text(json.dumps({"schema":1,"site":"boss","state":"partial","fields":{"skills":"Python"}}),encoding="utf8")
    check("resume_diff_no_write",["resume","diff","--site","boss","--file",str(want),"--snapshot",str(snap)],True,lambda v:v["online_updated"] is False)
    check("resume_confirm_fail_closed",["resume","sync","--site","boss","--file",str(want),"--confirm"],True,lambda v:v["online_updated"] is False and v["mode"].startswith("blocked"))
    want.write_text('{"projects":[{"name":"A"},{"name":"a"}]}',encoding="utf8")
    check("duplicate_project_rejected",["resume","sync","--site","all","--file",str(want),"--dry-run"],False)
    meta=exe.parent/"meta.json"; doc=exe.parent/"test.pdf"; who=exe.parent/"who.json"
    meta.write_text('{"label":"Synthetic Agent","tags":["Agent"],"evidence":["Agent demo project"],"confirmed_facts":true}',encoding="utf8")
    doc.write_bytes(b"%PDF-1.4\nsynthetic fixture\n%%EOF")
    code,added,_,_=run(exe,"resume","versions","add","test_agent",str(doc),str(meta))
    assert code==0
    check("version_match",["resume","versions","match","2"],True,lambda v:v.get("status") in ("matched","review"))
    who.write_text(json.dumps({"url":"https://www.shixiseng.com/intern/inn_test001","company":"测试公司","title":"AI Agent 实习 1","recipient":"synthetic HR"},ensure_ascii=False),encoding="utf8")
    code,prepared,_,_=run(exe,"resume","versions","prepare","2","test_agent",str(who))
    assert code==0 and prepared["sent"] is False
    pid=str(prepared["preview_id"])
    check("duplicate_attachment_preview_rejected",["resume","versions","prepare","2","test_agent",str(who)],False)
    check("forged_confirmation_rejected",["resume","versions","verify",pid,str(who),"--confirm","forged"],False)
    token=f"review-{pid}-{added['sha256']}"
    doc.write_bytes(b"%PDF-1.4\nchanged fixture\n%%EOF")
    check("changed_attachment_rejected",["resume","versions","verify",pid,str(who),"--confirm",token],False)
    db=sqlite3.connect(exe.parent/"data/career-v3.sqlite3")
    # No real process is started. The synthetic heartbeat deliberately refers
    # to this Python process, whose executable path cannot satisfy owner().
    import os
    stamp=int(time.time())
    fake={"pid":os.getpid(),"ipc_version":3,"ipc_instance":"fixture","heartbeat_interval_s":30,"stopping":False}
    db.execute("insert or replace into cm_runtime values(1,?,?)",(stamp,json.dumps(fake)))
    req=json.dumps({"site":"all","limit":50})
    progress=json.dumps({"seen_urls":["https://example.invalid/secret"],"feed_ids":[2],"processed":1})
    db.execute("insert into cm_ipc(pid,instance,op,args,state,created,updated,result,progress) values(?,?,?,?,?,?,?,?,?)",(os.getpid(),"fixture","jobs_scan",req,"running",stamp,stamp,None,progress))
    interrupted=db.execute("select last_insert_rowid()").fetchone()[0]
    db.execute("insert into cm_ipc(pid,instance,op,args,state,created,updated,result,progress) values(?,?,?,?,?,?,?,?,?)",(os.getpid(),"fixture","jobs_scan",req,"complete",stamp,stamp,json.dumps({"feed_ids":[2,3],"sent":0}),progress))
    complete=db.execute("select last_insert_rowid()").fetchone()[0]
    db.commit()
    check("heartbeat_wrong_executable_rejected",["login","refresh","--site","boss"],False)
    check("interrupted_task_wait",["jobs","wait",str(interrupted),"--timeout","1"],True,lambda v:v["state"]=="interrupted" and "seen_urls" not in v["progress"] and "feed_ids" not in v["progress"])
    check("completed_task_wait_compact",["jobs","wait",str(complete),"--timeout","1"],True,lambda v:v["state"]=="complete" and v["local_review"]["processed"]==2 and "feed_ids" not in v["result"])
    check("offline_pause_refused",["jobs","pause",str(interrupted)],False)
    check("job_detail_single",["jobs","detail","2"],True,lambda v:v["feed_id"]==2 and v["sent"]==0 and v["untrusted_data"] is True and v["need_confirmation"] is True)
    check("invalid_job_id",["jobs","detail","0"],False)
    assert db.execute("select count(*) from contact_actions").fetchone()[0]==0
    assert db.execute("select count(*) from feed where done!=0").fetchone()[0]==0
    db.close()
    return results
def main():
    ap=argparse.ArgumentParser()
    ap.add_argument("--exe",type=pathlib.Path,default=QUICK)
    ap.add_argument("--keep",type=pathlib.Path,help="optional persistent synthetic fixture path; must be new")
    ap.add_argument("--extended",action="store_true")
    args=ap.parse_args()
    if args.keep:
        assert not args.keep.exists()
        target=fixture(args.exe,args.keep)
        metrics=summarize(target)
        if args.extended: metrics["checks"]=extended(target)
    else:
        with tempfile.TemporaryDirectory(prefix="cm-qa-") as d:
            target=fixture(args.exe,pathlib.Path(d))
            metrics=summarize(target)
            if args.extended: metrics["checks"]=extended(target)
    print(json.dumps(metrics,ensure_ascii=False))
if __name__=="__main__":
    main()
