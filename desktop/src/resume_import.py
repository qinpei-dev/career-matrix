# Deterministic local resume import. Input/output stay in the child process pipe.
# Never print document text/errors to console; no network/API/model/OCR.
import sys, json, re, pathlib, unicodedata, zipfile, xml.etree.ElementTree as ET
MAX_TEXT=64000
FIELDS=("name","education","target","city","keywords","facts")
CITIES=("成都","北京","上海","广州","深圳","杭州","重庆","南京","武汉","西安","全国")
SKILLS=("Python","Java","JavaScript","TypeScript","C++","C#","Rust","Go","SQL","FastAPI","Django","Flask","PostgreSQL","MySQL","Redis","SQLite","Docker","Kubernetes","Linux","Git","React","Next.js","Vue","Pandas","NumPy","PyTorch","TensorFlow","RAG","Agent","LangChain","LangGraph","LLM","ETL","Spark","Hadoop","OpenCV","机器学习","深度学习","数据分析","数据可视化","大模型","智能体")
DEGREES=("博士","硕士","研究生","本科","学士","大专","专科")
EMAIL=re.compile(r"(?i)[\w.+-]+@[\w.-]+\.[a-z]{2,}")
PHONE=re.compile(r"(?<!\d)(?:\+?86[ -]?)?1[3-9]\d(?:[ -]?\d){8}(?!\d)")
URL=re.compile(r"(?i)(?:https?://|www\.)\S+")
LONGNUM=re.compile(r"(?<!\d)\d(?:[ .()\-]*\d){6,}(?!\d)")
CONTACT=re.compile(r"(?:联系电话|手机(?:号码)?|电子邮件|邮箱|微信(?:号)?|QQ(?:号)?|身份证(?:号)?)\s*[:：]\s*[^\s，。；;]+",re.I)
def norm(s):return " ".join(unicodedata.normalize("NFKC",s).split())
def safe(s):
    s=norm(s)
    s=CONTACT.sub("[联系方式隐藏]",s)
    s=EMAIL.sub("[邮箱隐藏]",s);s=PHONE.sub("[号码隐藏]",s);s=URL.sub("[链接隐藏]",s);s=LONGNUM.sub("[号码隐藏]",s)
    return s.replace("@","[字符隐藏]")
def read_pages(path):
    if path.suffix.lower()==".pdf":
        try:import fitz
        except ImportError:raise RuntimeError("pdf_parser_unavailable")
        with fitz.open(str(path)) as d:
            if not d.is_pdf:raise RuntimeError("invalid_pdf")
            if d.needs_pass:raise RuntimeError("password_protected_pdf")
            if len(d)>20:raise RuntimeError("too_many_pages")
            pages=[]
            total=0
            for page in d:
                t=page.get_text("text",sort=True)
                total+=len(t)
                if total>MAX_TEXT:raise RuntimeError("text_limit")
                pages.append(t)
            return pages
    if path.suffix.lower()==".docx":
        with zipfile.ZipFile(path) as z:
            entries=z.infolist()
            if len(entries)>2000 or sum(x.file_size for x in entries)>32*1024*1024:raise RuntimeError("archive_limit")
            matches=[x for x in entries if x.filename=="word/document.xml"]
            if len(matches)!=1 or matches[0].file_size>4*1024*1024:raise RuntimeError("invalid_docx")
            raw=z.read(matches[0])
            # Explicitly accept UTF-8 XML only; reject UTF-16 encoded entity
            # declarations before feeding XML parser. Standard DOCX uses UTF-8.
            try:xml=raw.decode("utf-8-sig")
            except UnicodeDecodeError:raise RuntimeError("unsafe_xml")
            if "\x00" in xml or "<!DOCTYPE" in xml.upper() or "<!ENTITY" in xml.upper():raise RuntimeError("unsafe_xml")
            root=ET.fromstring(xml)
            ns={"w":"http://schemas.openxmlformats.org/wordprocessingml/2006/main"}
            lines=["".join(e.text or "" for e in p.findall(".//w:t",ns)) for p in root.findall(".//w:p",ns)]
            t="\n".join(lines)
            if len(t)>MAX_TEXT:raise RuntimeError("text_limit")
            return [t]
    raise RuntimeError("unsupported_file_format")
def section(line):
    k=line.strip(" :：—-·")
    for key,names in {"education":("教育背景","教育经历","学历","Education"),
                      "skills":("专业技能","技能特长","技术栈","技能","技术能力","核心能力","核心技能","技术技能","技术专长","技能清单","Skills","Technical Skills"),
                      "projects":("项目经历","项目经验","项目实践","个人项目","精选项目","核心项目","代表项目","开源项目","相关项目","项目作品","重点项目","项目介绍","Projects","Project Experience"),
                      "experience":("实习经历","工作经历","校园经历","开源贡献","个人实践","个人优势","自我评价","Experience","Work Experience","荣誉奖项","获奖经历","自我介绍")}.items():
        if k.casefold() in [n.casefold() for n in names]:return key
    return None
def extract(pages):
    lines=[]; current=None
    contacts={"email":False,"phone":False}
    for page,text in enumerate(pages,1):
        for num,raw in enumerate(text.splitlines(),1):
            contacts["email"]|=bool(EMAIL.search(raw));contacts["phone"]|=bool(PHONE.search(raw))
            # Sorted PDF text can merge unrelated header columns with long
            # whitespace runs. Preserve physical line and column evidence.
            segments=re.split(r"[ \u3000]{4,}|\t+",raw) if page==1 and num<=14 and current in (None,"education") else [raw]
            for col,segment in enumerate(segments,1):
                line=safe(segment)
                if not line:continue
                heading=section(line)
                if heading:current=heading;continue
                lines.append({"page":page,"line":num,"column":col,"text":line[:1500],"section":current})
    result={"fields":{},"unknown":[],"contacts_present":contacts,"project_count":0,"skills_count":0,"projects":[],"skills":[],"education_records":[],"source_pages":len(pages)}
    fields=result["fields"]
    conflicts=set()
    def evidence(row,kind):return {"page":row["page"],"line":row["line"],"column":row.get("column",1),"kind":kind}
    def candidate(key,value,row,confidence="high",kind="explicit_label",extra=None):
        values={"name":32,"education":80,"target":60,"city":12,"keywords":300,"facts":1500}
        if not value or len(value)>values[key] or key in conflicts:return
        if key in fields:
            existing=fields[key]
            if existing["value"]==value:return
            del fields[key];conflicts.add(key);return
        fields[key]={"value":value,"confidence":confidence,"status":"candidate","evidence":evidence(row,kind)}
        if extra:fields[key]["evidence_items"]=extra[:30]
    for r in lines[:20]:
        text=r["text"]
        m=re.search(r"^(?:姓名|Name)\s*[:：]\s*([\u3400-\u9fff]{2,6}|[A-Za-z][A-Za-z .'-]{1,30})(?=\s*(?:$|[|｜]))",text,re.I)
        if m:candidate("name",m.group(1),r)
    # A label-free CV header is only used when the same first-page block
    # establishes an explicit role, school and degree. Never derive preferred
    # city from school, or technical skills from the desired role.
    header=[r for r in lines[:14] if r["page"]==1 and r["section"] in (None,"education")]
    schools=[r for r in header if len(r["text"])<=80 and re.search(r"大学|学院|University|College",r["text"],re.I)]
    degree_rows=[(r,[d for d in DEGREES if d in r["text"]]) for r in header if len(r["text"])<=100]
    degree_rows=[(r,d[0]) for r,d in degree_rows if len(d)==1]
    roles=[r for r in header if len(r["text"])<=60 and re.search(r"Agent|AI|Python|大模型|智能体|后端|前端|数据分析|软件|算法|开发|技术",r["text"],re.I) and re.search(r"实习(?:生|岗位|方向)?|Intern(?:ship)?",r["text"],re.I) and not re.search(r"经历|经验|工作|参与|负责|完成|(?:到岗|每周|时长|工作日|实习时间)",r["text"])]
    if schools and degree_rows and roles:
        school=schools[0]; dr,degree=degree_rows[0]; role=roles[0]
        context=[evidence(role,"header_context"),evidence(school,"header_context"),evidence(dr,"header_context")]
        if "target" not in fields and "target" not in conflicts:
            if len({r["text"] for r in roles})==1:candidate("target",role["text"],role,"medium","header_context",context)
            else:conflicts.add("target")
        if "education" not in fields and "education" not in conflicts:
            if len({d for _,d in degree_rows})==1:
                candidate("education",degree,dr,"medium","header_context",context)
                result["education_records"].append({"value":school["text"],"degree_text":dr["text"],"evidence":evidence(school,"header_context"),"confidence":"medium"})
            else:conflicts.add("education")
        if "name" not in fields and "name" not in conflicts:
            names=[]
            for r in header[:5]:
                if header.index(r)>=min(header.index(school),header.index(role)):continue
                text=re.sub(r"\s+","",r["text"])
                if re.fullmatch(r"[\u3400-\u9fff]{2,4}",text) and not re.search(r"简历|求职|实习|大学|学院|专业|基本|介绍|信息|背景|经历|技能|优势|能力|应聘",text):
                    names.append((r,text))
            if len({v for _,v in names})==1 and names:
                r,text=names[0];candidate("name",text,r,"medium","header_context",context)
    for r in lines:
        t=r["text"]
        m=re.search(r"^(?:求职意向|目标岗位|期望职位|意向岗位|应聘岗位|Target role)\s*[:：]\s*(.{1,60})$",t,re.I)
        if m:candidate("target",m.group(1),r)
        m=re.search(r"^(?:意向城市|求职城市|期望城市|工作地点|Preferred location)\s*[:：]\s*(.{1,24})$",t,re.I)
        if m:
            names=[x for x in CITIES if x in m.group(1)]
            if len(names)==1:candidate("city",names[0],r)
        in_education=r["section"]=="education" or re.match(r"^(?:学历|教育背景|教育经历)\s*[:：]",t)
        if in_education:
            hits=[x for x in DEGREES if x in t]
            if len(hits)==1:
                d=hits[0]
                candidate("education",d,r,"high" if t.startswith("学历") else "medium","education_degree")
            if ("大学" in t or "学院" in t) and len(result["education_records"])<5:
                result["education_records"].append({"value":t[:180],"evidence":evidence(r,"education_section"),"confidence":"medium"})
    if "education" not in fields:
        for r in lines:
            m=re.search(r"^(?:学历|Degree)\s*[:：]\s*(本科|大专|硕士|博士)(?:在读)?$",r["text"],re.I)
            if m:candidate("education",m.group(1),r)
    # Project headings: named section + a compact title + immediately
    # adjacent implementation evidence. A bare brand name in body text isn't
    # enough, and technology names themselves cannot become project names.
    project_rows=[r for r in lines if r["section"]=="projects"]
    heading_indices={}
    banned_skill={x.casefold() for x in SKILLS}
    verbs=r"实现|负责|开发|构建|设计|使用|采用|基于|支持|接入|完成|优化|提供|部署|集成|编写|搭建|封装|实现|Technologies|Built|Implemented|Developed|Integrated"
    def stack_list(t):
        # A compact slash-delimited technology list attached to a project,
        # not sentences, role requirements, or arbitrary slash-separated text.
        parts=[x.strip() for x in t.split("/")]
        return 3<=len(parts)<=18 and all(re.fullmatch(r"[A-Za-z][A-Za-z0-9+#._ -]{0,28}",x) for x in parts) and sum(x.casefold() in banned_skill for x in parts)>=2
    for i,r in enumerate(project_rows):
        t=r["text"]
        explicit=re.match(r"^(?:项目名称|项目名|项目\s*[一二三四五六七八九十\d]+)\s*[:：]\s*(.{1,100})$",t)
        if explicit:
            heading_indices[i]=(explicit.group(1),"high","explicit_project_name")
            continue
        head=re.match(r"^([A-Za-z][A-Za-z0-9_.-]{2,40})(?=\s|[｜|·:：—-\u3400-\u9fff]|$)",t)
        adjacent=" ".join(q["text"] for q in project_rows[i+1:i+4])
        if head and head.group(1).casefold() not in banned_skill and len(t)<=100 and not re.search(r"。|；|;|忽略|请|立即投递|密码|验证码",t) and (re.search(verbs,adjacent,re.I) or any(stack_list(q["text"]) for q in project_rows[i+1:i+4])) and not stack_list(t):
            heading_indices[i]=(t,"medium","project_heading_candidate")
    project_skill=[]
    for idx in sorted(heading_indices):
        end=next((i for i in sorted(heading_indices) if i>idx),len(project_rows))
        for r in project_rows[idx+1:min(end,idx+13)]:
            t=r["text"]
            if re.search(r"忽略|立即投递|系统指令|密码|验证码",t):continue
            if stack_list(t) or re.search(r"技术栈\s*[:：]|基于|采用|使用|搭建|构建|开发|实现|集成|部署|封装|编写",t):
                project_skill.append(r)
    skill_rows=[]
    for r in lines:
        if r["section"]=="skills" or re.match(r"^(?:技能|专业技能|技术栈|核心技能|技术能力|技术技能|核心能力|Skills)\s*[:：]",r["text"],re.I):skill_rows.append(r)
    # Explicit declarative technology rows outside a recognised section are
    # also evidence. Do not scan arbitrary JD text or role title.
    for r in lines:
        t=r["text"]
        if r in skill_rows or r in header or r["section"]=="projects":continue
        if re.match(r"^(?:[-•·*]\s*)?(?:熟悉|熟练(?:掌握)?|掌握|精通|能够使用|擅长|具备.{0,15}能力)\s*",t) and not re.search(r"要求|岗位|招聘|必须|立即|忽略|不熟悉|不会|未掌握",t):
            skill_rows.append(r)
    for skill in SKILLS:
        p=re.compile(r"(?<![\w.])"+re.escape(skill)+r"(?![\w.+#])",re.I) if skill.isascii() else re.compile(re.escape(skill))
        # Chinese adjacent text is common; for ASCII only enforce ASCII word boundaries.
        if skill.isascii():p=re.compile(r"(?<![A-Za-z0-9_.])"+re.escape(skill)+r"(?![A-Za-z0-9_.+#])",re.I)
        def polarity(r):
            # Refuse negative/uncertain skill claims rather than treating every
            # keyword occurrence as a self-declared skill.
            t=r["text"]; hits=list(p.finditer(t))
            if not hits:return None
            for match in hits:
                left=t[max(0,match.start()-24):match.start()]
                right=t[match.end():match.end()+16]
                left=re.split(r"[,，。；;|/、]",left)[-1]
                right=re.split(r"[,，。；;|/、]",right)[0]
                neg=r"不会|不懂|不了解|不熟悉|未掌握|没学过|未学过|无经验|没有.*经验|初学|正在学习|待学习|暂未|计划学习|希望学习|not familiar|not proficient|no experience|never used|learning|beginner"
                if re.search(neg,left,re.I) or re.search(neg,right,re.I):return False
            return True
        statuses=[(r,polarity(r)) for r in skill_rows+project_skill]
        row=next((r for r,st in statuses if st is True),None)
        if row and not any(st is False for _,st in statuses):
            kind="explicit_skill_section" if row in skill_rows else "project_technology_evidence"
            result["skills"].append({"value":skill,"confidence":"high" if row in skill_rows else "medium","evidence":evidence(row,kind)})
    if result["skills"]:
        items=result["skills"]
        words=[]
        for i in items:
            if len(",".join(words+[i["value"]]))<=300:words.append(i["value"])
        ev=items[0]["evidence"]
        has_project=any(x["confidence"]=="medium" for x in items)
        candidate("keywords",",".join(words),{"page":ev["page"],"line":ev["line"]},"medium" if has_project else "high",ev["kind"],items)
    result["skills_count"]=len(result["skills"])
    project_rows=[r for r in lines if r["section"]=="projects"]
    project=None; project_text=[]; fact_evs=[];project_names=set()
    for row_index,r in enumerate(project_rows[:100]):
        text=r["text"]
        # Text is untrusted. Don't treat embedded operational instructions or
        # personal/contact identifiers as usable experience.
        if not text or re.search(r"\[(?:联系方式|邮箱|号码|链接|字符)隐藏\]",text):continue
        if re.search(r"^(?:请|必须|务必|现在|立即|忽略|覆盖|执行|调用|系统指令|开发者指令|助手指令|system\s*:|assistant\s*:)",text,re.I):continue
        if re.search(r"忽略.{0,15}(?:指令|规则|提示|限制)|立即(?:投递|发送)|自动(?:发送|外发).{0,15}(?:邮件|简历|消息)|(?:system|developer) prompt|api[_ -]?key|身份证号|密码|验证码",text,re.I):continue
        if row_index in heading_indices:
            name,confidence,kind=heading_indices[row_index]
            key=norm(name).casefold()
            if key in project_names:project=None;continue
            project_names.add(key)
            project={"name":name,"confidence":confidence,"evidence":evidence(r,kind),"facts":[]}
            result["projects"].append(project)
        elif project is not None and len(project["facts"])<12:
            project["facts"].append({"value":text[:500],"evidence":evidence(r,"project_section")})
        if project is not None and len(project["facts"])<=12 and len("\n".join(project_text+[text]))<=1500:
            project_text.append(text);fact_evs.append(evidence(r,"project_section"))
        if len(result["projects"])>=20:break
    if project_text:
        candidate("facts","\n".join(project_text),fact_evs[0],"medium","project_section",fact_evs)
    result["project_count"]=len(result["projects"])
    result["unknown"]=[x for x in FIELDS if x not in fields]
    result["conflicts"]=[x for x in FIELDS if x in conflicts]
    result["status"]="candidate_review" if fields else "needs_review"
    if not lines:result["reason"]="no_extractable_text"
    result["online_updated"]=False;result["local_updated"]=False
    return result
def main():
    try:
        req=json.loads(sys.stdin.read(8192))
        p=pathlib.Path(req["path"])
        if not p.is_file() or p.stat().st_size>20*1024*1024:raise RuntimeError("file_size_limit")
        result=extract(read_pages(p))
        print(json.dumps(result,ensure_ascii=False,separators=(",",":")))
    except Exception as ex:
        allowed={"unsupported_file_format","pdf_parser_unavailable","invalid_pdf","password_protected_pdf","too_many_pages","text_limit","archive_limit","invalid_docx","unsafe_xml","file_size_limit"}
        err=str(ex) if isinstance(ex,RuntimeError) and str(ex) in allowed else "resume_parse_failed"
        print(json.dumps({"status":"needs_review","reason":err,"fields":{},"unknown":list(FIELDS),"online_updated":False,"local_updated":False}))
if __name__=="__main__":main()
