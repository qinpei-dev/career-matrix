"""Build the Windows portable archive and smoke-test a fresh extraction."""
import json
import sqlite3
import subprocess
import tempfile
import time
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
desktop = root / "desktop"
archive = desktop / "build/CareerMatrix-3.0-Quick-Windows-x64.zip"
archive.parent.mkdir(exist_ok=True)
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
    for name in ("CareerMatrix.exe", "cm.exe"):
        z.write(desktop / "target/debug" / name, name)
    z.write(root / "docs/portable-v3.md", "portable.txt")
    z.write(root / "docs/portable-assistants.md", "AGENTS.md")
    z.write(root / "LICENSE", "LICENSE")
    z.write(root / "docs/compact-cli.md", "compact-cli.md")


def cli(*args, body="", fail=False):
    r = subprocess.run([folder / "cm.exe", *args], input=body.encode(),
                       capture_output=True, timeout=12)
    assert (r.returncode != 0) == fail, r.stdout
    return json.loads(r.stdout)


with tempfile.TemporaryDirectory() as temp:
    folder = Path(temp)
    with zipfile.ZipFile(archive) as z:
        z.extractall(folder)
    assert not cli("status")["configured"]
    cli("start", fail=True)
    db = sqlite3.connect(folder / "data/career-v3.sqlite3")
    with db:
        for kind in ("job", "chat"):
            item = {"kind": kind, "title": "模拟岗位", "url": "https://www.zhipin.com/", "body": "", "description": "模拟岗位说明"}
            db.execute("INSERT INTO feed VALUES(?,?,1,0,0)", (kind, json.dumps(item)))
    db.close()
    cli("pin", "1")
    assert cli("jobs")["untrusted_items"][0]["pinned"]
    cli("unpin", "1")
    cli("draft", "2", body="测试草稿")
    assert "测试草稿" not in json.dumps(cli("messages"),ensure_ascii=False)
    db = sqlite3.connect(folder / "data/career-v3.sqlite3")
    assert db.execute("SELECT json_extract(payload,'$.body') FROM feed WHERE rowid=2").fetchone()[0]=="测试草稿"
    db.close()
    cli("draft", "2", body="长"*241, fail=True)
    cli("send", fail=True)
    assert cli("setup","AI Agent","成都","Python,Agent")["search"]["terms"] == ["Python","Agent"]
    cli("setup","test","未知城市",fail=True)
    assert cli("status")["search"]["city"] == "成都"
    calls = [
        ("initialize", {"protocolVersion":"2025-06-18"}),
        ("tools/list", {}),
        ("tools/call", {"name":"jobs","arguments":{}}),
        ("tools/call", {"name":"send","arguments":{}}),
    ]
    wire = "".join(json.dumps({"jsonrpc":"2.0","id":i,"method":m,"params":v})+"\n"
                   for i,(m,v) in enumerate(calls))
    output = subprocess.run([folder / "cm.exe","mcp"],input=wire.encode(),capture_output=True,
                            check=True,timeout=10)
    replies = [json.loads(line) for line in output.stdout.splitlines()]
    assert replies[0]["result"]["protocolVersion"]=="2025-06-18"
    names={tool["name"] for tool in replies[1]["result"]["tools"]}
    assert {"jobs","jobs_run","jobs_wait","jobs_status","draft"} <= names
    assert names.isdisjoint({"send","apply"})
    assert json.loads(replies[2]["result"]["content"][0]["text"])["sent"] == 0
    assert "error" in replies[3]
    proc = subprocess.Popen([folder / "CareerMatrix.exe", "--pause"], cwd=folder,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        for _ in range(60):
            runtime = cli("status").get("runtime") or {}
            if runtime.get("pid")==proc.pid:
                break
            time.sleep(0.25)
        assert runtime.get("pid")==proc.pid and runtime["webview_count"]==0
        assert not any(runtime["enabled"])
        with sqlite3.connect(folder / "data/career-v3.sqlite3") as db:
            for site in ("boss","sxs"):
                db.execute("INSERT OR REPLACE INTO leases VALUES(?,?)",(site,int(time.time())+140))
        db.close()
        job = cli("jobs","run","--live","--site","all","--limit","7")
        task = str(job["request_id"])
        for _ in range(30):
            status = cli("jobs","status",task)
            if (status.get("result") or {}).get("next_batch_at"):
                break
            time.sleep(.25)
        assert status["state"]=="queued" and status["result"]["sites"]==dict(boss="local_cooldown",sxs="local_cooldown")
        assert cli("jobs","pause",task)["state"]=="paused"
        assert cli("jobs","run","--live","--site","all","--limit","7")["state"]=="existing_task"
        other = cli("jobs","run","--live","--site","boss","--limit","1")
        assert other["request_id"]!=int(task)
        cli("jobs","resume",task,fail=True)
        cli("jobs","cancel",str(other["request_id"]))
        assert cli("jobs","resume",task)["state"]=="queued"
        assert cli("jobs","cancel",task)["state"]=="cancelled"
    finally:
        if proc.poll() is None:
            cli("shutdown")
            proc.wait(timeout=12)
print("Verified", archive)
