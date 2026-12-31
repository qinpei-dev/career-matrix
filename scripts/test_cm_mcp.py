"""MCP economy and safety smoke test, isolated synthetic portable DB only."""
import json, tempfile, pathlib, subprocess
from test_cm_swarm import fixture, ROOT

new=ROOT/"desktop/target/debug/cm.exe"

def call(id,name,args):
    return {"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}

def exchange(exe,requests):
    data=b"".join((r if isinstance(r,bytes) else json.dumps(r,ensure_ascii=False).encode("utf8"))+b"\n" for r in requests)
    proc=subprocess.run([str(exe),"mcp"],cwd=exe.parent,input=data,stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=30,creationflags=0x08000000)
    assert proc.returncode==0
    return [(json.loads(line),len(line)+1) for line in proc.stdout.splitlines()]

def content(r):return json.loads(r["result"]["content"][0]["text"])

with tempfile.TemporaryDirectory(prefix="cm-mcp-qa-") as td:
    base=pathlib.Path(td)
    b=fixture(new,base/"new")
    cases=[
        call(1,"jobs",{}),call(2,"jobs_detail",{"id":2}),call(3,"jobs_detail",{}),
        call(4,"jobs_run",{"limit":501}),call(5,"jobs_run",{"site":"bad"}),
        call(6,"jobs_run",{"target":"A"*61}),call(7,"jobs_run",{"unexpected":"x"}),
        call(8,"jobs_run",{"limit":50}),call(9,"send",{}),
        b"x"*66000, {"jsonrpc":"2.0","id":10,"method":"ping"},
        call(11,"prepare",{"id":2}), call(12,"draft",{"id":2,"source":"feed","body":"x"*241})
    ]
    o=exchange(b,cases)
    assert len(o)==len(cases)
    assert content(o[0][0])["processed"]==50 and content(o[0][0])["sent"]==0
    assert "untrusted_items" not in content(o[0][0])
    assert content(o[1][0])["feed_id"]==2 and content(o[1][0])["sent"]==0
    for i in [2,3,4,5,6,8,9,11,12]:assert "error" in o[i][0],str(i)
    assert o[7][0]["result"]["isError"]
    assert o[10][0]["result"]=={}
    print(json.dumps({"passed":13,"mcp_bytes":o[0][1]},ensure_ascii=False))
