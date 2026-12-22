"""Small jobs that a coding agent should manage, each with a hidden check.

A task is a function that fills an empty folder and returns the question and
a check. The check is a Python program that is run in the folder afterwards:
it must exit with 0. The agent never sees it. Everything is made from fixed
seeds, so a task is the same every time.
"""

import json
import random
import subprocess
from pathlib import Path
from textwrap import dedent

TASKS = {}


def task(f):
    TASKS[f.__name__.replace("_", "-")] = f
    return f


def put(d: Path, files: dict):
    for name, text in files.items():
        p = d / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text if isinstance(text, bytes) else dedent(text).lstrip("\n").encode())


def git(d: Path):
    for a in (["init", "-q"], ["add", "-A"], ["-c", "user.name=a", "-c", "user.email=a@b", "commit", "-qm", "first"]):
        subprocess.run(["git", *a], cwd=d, check=True)


@task
def tabs(d):
    """Nearly the same code three times over, indented with tabs."""
    def shop(kind, rate):
        return (f"func price{kind}(items []Item) int {{\n\ttotal := 0\n\tfor _, it := range items {{\n\t\tif it.Count > 0 {{\n"
                f"\t\t\ttotal += it.Price * it.Count\n\t\t}}\n\t}}\n\tif total > 1000 {{\n\t\ttotal -= total / {rate}\n\t}}\n\treturn total\n}}\n\n")
    body = "package main\n\n// Item is a line of an order.\ntype Item struct {\n\tPrice, Count int\n\tTaxFree      bool\n}\n\n"
    put(d, {"go.mod": "module shop\n\ngo 1.21\n", "price.go": body + shop("Retail", 10) + shop("Member", 8) + shop("Wholesale", 5).rstrip("\n") + "\n",
            "main.go": "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(priceRetail(nil), priceMember(nil), priceWholesale(nil))\n}\n"})
    git(d)
    return ("In price.go: member prices only (priceMember) should give the discount from 500 and up, 500 included, instead of above 1000. "
            "Wholesale only (priceWholesale) should skip items that are TaxFree. Change nothing else.", '''
        import subprocess
        open("x_test.go","w").write("""package main
        import "testing"
        func TestX(t *testing.T){
          i:=[]Item{{100,5,false}}
          if priceRetail(i)!=500||priceMember(i)!=438||priceWholesale(i)!=500 {t.Fatal("a")}
          j:=[]Item{{1000,2,true},{1000,1,false}}
          if priceRetail(j)!=2700||priceMember(j)!=2625||priceWholesale(j)!=1000 {t.Fatal("b")}
          if priceMember([]Item{{499,1,false}})!=499 {t.Fatal("c")}
        }""")
        subprocess.run(["go","test","./..."],check=True)
        stat=subprocess.run(["git","diff","--numstat"],capture_output=True,text=True).stdout.split()
        assert stat[2:]==["price.go"] and int(stat[0])<=8, stat
        assert subprocess.run(["gofmt","-l","price.go"],capture_output=True,text=True).stdout==""
    ''')


@task
def crlf(d):
    """A file from Windows must stay one."""
    lines = ["[server]", "host = 0.0.0.0", "port = 8080", "", "[limits]", "timeout = 30", "retries = 3", "", "[upstream]", "host = 10.0.0.5",
             "port = 9000", "timeout = 30", "", "[log]", "level = info", "path = C:\\logs\\app.log"]
    put(d, {"app.ini": "\r\n".join(lines).encode() + b"\r\n"})
    return ("In app.ini: set the upstream timeout to 90, and add a line `compress = yes` after its port. Leave the rest of the file as it is.", '''
        b=open("app.ini","rb").read()
        assert b.count(b"\\n")==b.count(b"\\r\\n")==17, "line ends"
        t=b.decode().split("\\r\\n")
        assert t[8:14]==["[upstream]","host = 10.0.0.5","port = 9000","compress = yes","timeout = 90",""], t
        assert t[5]=="timeout = 30" and t[-2]=="path = C:\\\\logs\\\\app.log"
    ''')


@task
def rename(d):
    """A name used all over, beside another that looks like it."""
    files = {"store/__init__.py": "", "store/db.py": """
        _rows = {}

        def get_user(uid):
            return _rows.get(uid)

        def get_user_count():
            return len(_rows)

        def put_user(uid, name):
            _rows[uid] = {"id": uid, "name": name}
        """, "store/registry.py": """
        import importlib

        HANDLERS = {"user.get": "store.db:get_user", "user.count": "store.db:get_user_count"}

        def call(name, *args):
            module, func = HANDLERS[name].split(":")
            return getattr(importlib.import_module(module), func)(*args)
        """, "tests/test_all.py": """
        from store import db, registry, service3

        def test_it():
            db.put_user(1, "Ada")
            assert db.get_user_count() == 1
            assert registry.call("user.count") == 1
            assert service3.describe(1) == "3: Ada"
        """, "README.md": "# store\n\nUse `get_user(uid)` to look a user up, and `get_user_count()` to count them.\n"}
    for i in range(12):
        how = "from store.db import get_user, get_user_count" if i % 2 else "from store import db"
        call = "get_user" if i % 2 else "db.get_user"
        files[f"store/service{i}.py"] = f"{how}\n\n\ndef describe(uid):\n    user = {call}(uid)\n    return f\"{i}: {{user['name']}}\" if user else None\n"
    put(d, files)
    git(d)
    return ("Rename the function get_user to find_user everywhere: code, documentation and wherever else it is referred to. get_user_count keeps its name. "
            "Everything must still work.", '''
        import re,pathlib,sys
        sys.path.insert(0,".")
        for p in pathlib.Path(".").rglob("*"):
            if p.suffix in(".py",".md") : assert not re.search(r"\\bget_user\\b",p.read_text()),p
        from store import db,registry
        db.put_user(1,"Ada")
        assert registry.call("user.get",1)["name"]=="Ada" and registry.call("user.count")==1
        for i in range(12):
            m=__import__(f"store.service{i}",fromlist=["x"]); assert m.describe(1)==f"{i}: Ada"; assert m.describe(2) is None
        assert "find_user(uid)" in open("README.md").read()
    ''')


@task
def far_bug(d):
    """The test that fails is far from what is wrong."""
    rnd = random.Random(4)
    files = {"billing/__init__.py": "", "billing/dates.py": '''
        """Dates, as the bank counts them."""
        from datetime import date, timedelta


        def add_months(d, n):
            """The same day n months later, or the last day of that month."""
            month = d.month - 1 + n
            year = d.year + month // 12
            month = month % 12 + 1
            for day in (d.day, 30, 29, 28):
                try:
                    return date(year, month, day)
                except ValueError:
                    pass


        def days_between(a, b):
            return (b - a).days


        def next_working_day(d):
            while d.weekday() > 5:
                d += timedelta(days=1)
            return d
        ''', "billing/money.py": '''
        from decimal import ROUND_HALF_UP, Decimal


        def ore(amount):
            """Round to whole ören."""
            return Decimal(amount).quantize(Decimal("0.01"), ROUND_HALF_UP)
        ''', "billing/schedule.py": '''
        from .dates import add_months, next_working_day


        def due_dates(start, count):
            """When each invoice is due: monthly, never on a weekend."""
            out = []
            d = start
            for i in range(count):
                d = add_months(d, 1)
                out.append(next_working_day(d))
            return out
        ''', "billing/invoice.py": '''
        from .money import ore
        from .schedule import due_dates


        def split(total, count):
            part = ore(total / count)
            parts = [part] * count
            parts[-1] += total - sum(parts)
            return parts


        def plan(total, start, count):
            return list(zip(due_dates(start, count), split(total, count)))
        ''', "tests/test_plan.py": '''
        from datetime import date
        from decimal import Decimal

        from billing.invoice import plan


        def test_plan():
            p = plan(Decimal("100"), date(2025, 1, 31), 4)
            assert [d for d, _ in p] == [date(2025, 2, 28), date(2025, 3, 31), date(2025, 4, 30), date(2025, 6, 2)]
            assert [m for _, m in p] == [Decimal("25")] * 4
        '''}
    for i in range(20):
        files[f"billing/report{i}.py"] = "\n".join(f"def column_{i}_{j}(row):\n    return row.get('{rnd.choice('abcdef')}{j}', 0) * {rnd.randint(1, 9)}\n\n" for j in range(12))
    put(d, files)
    git(d)
    return ("`python3 -m pytest -q tests` fails. Find out why and correct the code (not the test). If the same fault shows in more places, correct it there too.", '''
        import subprocess,sys
        sys.path.insert(0,".")
        assert not subprocess.run(["git","diff","--quiet","--","tests"]).returncode
        from datetime import date
        from decimal import Decimal
        from billing.invoice import plan
        from billing.schedule import due_dates
        assert due_dates(date(2025,1,31),4)==[date(2025,2,28),date(2025,3,31),date(2025,4,30),date(2025,6,2)]
        assert due_dates(date(2025,7,30),1)==[date(2025,9,1)]
        assert due_dates(date(2023,12,29),3)==[date(2024,1,29),date(2024,2,29),date(2024,3,29)], due_dates(date(2023,12,29),3)
        assert due_dates(date(2024,12,31),2)==[date(2025,1,31),date(2025,2,28)]
        assert sum(m for _,m in plan(Decimal("100"),date(2025,1,31),3))==100
    ''')


@task
def long_log(d):
    """One line among sixty thousand."""
    rnd = random.Random(7)
    out, pools = [], ["orders", "users", "search", "billing"]
    for i in range(60000):
        t = f"2026-03-04T{i // 5000 + 8:02}:{i // 84 % 60:02}:{i % 60:02}.{i % 1000:03}"
        rid = f"{rnd.getrandbits(32):08x}"
        level = "ERROR" if rnd.random() < 0.02 else "WARN" if rnd.random() < 0.05 else "INFO"
        msg = {"ERROR": "upstream answered 502, tried again and it worked", "WARN": "slow answer", "INFO": "ok"}[level]
        out.append(f"{t} {level:5} [{rnd.choice(pools)}] req={rid} {msg} ({rnd.randint(2, 900)} ms)")
    out[31337] = "2026-03-04T14:13:17.337 WARN  [billing] req=5e1fd00d connection not returned to the pool (handler: export_pdf)"
    for k in range(31900, 60000):
        if rnd.random() < 0.3:
            out[k] = out[k].split(" [")[0][:24] + f"ERROR [billing] req={rnd.getrandbits(32):08x} timed out waiting for a connection from the pool (size 1)"
    put(d, {"logs/app.log": "\n".join(out) + "\n", "logs/README": "One line per request. Times are UTC.\n"})
    return ("Billing broke down during the day in logs/app.log, and has failed ever since. Find the single request that caused it, not one that suffered from it. "
            'Write answer.json: {"request": the id, "handler": its handler, "first_failure": the time stamp of the first request that failed because of it}.',
            f'''
        import json
        a=json.load(open("answer.json"))
        t={next(l for l in out if "timed out waiting" in l).split()[0]!r}
        assert a["request"].replace("req=","")=="5e1fd00d" and a["handler"]=="export_pdf" and a["first_failure"].rstrip("Z")==t, (a,t)
    ''')


@task
def huge_file(d):
    """Three places in a file of nine thousand lines."""
    rnd = random.Random(3)
    out = ['"""Made by hand over many years. Order matters."""', "", "RATES = {}", ""]
    for i in range(1500):
        out += [f"RATES[\"zone_{i:04}\"] = {{", f"    \"base\": {rnd.randint(10, 99)},", f"    \"per_kg\": {rnd.randint(1, 9)},",
                f"    \"express\": {rnd.choice([True, False])},", f"    \"carrier\": \"{rnd.choice(['north', 'south', 'post', 'boat'])}\",", "}"]
    out += ["", "", "def cost(zone, kg, express=False):", "    r = RATES[zone]", "    c = r[\"base\"] + r[\"per_kg\"] * kg",
            "    if express and r[\"express\"]:", "        c *= 2", "    return c", ""]
    text = "\n".join(out)
    put(d, {"rates.py": text.encode()})
    git(d)
    return ("In rates.py: zone_0417 is now carried by \"boat\", zone_1203 costs 3 more per kg than today, and cost() must raise ValueError when express is asked for "
            "in a zone that has no express. Keep the diff minimal.", f'''
        import subprocess,re
        old=subprocess.run(["git","show","HEAD:rates.py"],capture_output=True,text=True).stdout
        a={{}};exec(old,a);b={{}};exec(open("rates.py").read(),b)
        A,B=a["RATES"],b["RATES"]
        A["zone_0417"]["carrier"]="boat"; A["zone_1203"]["per_kg"]+=3
        assert A==B
        no=next(z for z in B if not B[z]["express"]); yes=next(z for z in B if B[z]["express"])
        assert b["cost"](yes,2,True)==a["cost"](yes,2,True) and b["cost"](no,2)==a["cost"](no,2)
        try: b["cost"](no,2,True); assert 0,"no error"
        except ValueError: pass
        n=subprocess.run(["git","diff","--numstat"],capture_output=True,text=True).stdout.split()
        assert int(n[0])<=12, n
    ''')


@task
def server(d):
    """Trying it means starting something that never ends."""
    put(d, {"server.py": '''
        """A counter over HTTP. Start: python3 server.py PORT"""
        import json
        import sys
        from http.server import BaseHTTPRequestHandler, HTTPServer

        counts = {}


        class Handler(BaseHTTPRequestHandler):
            def reply(self, status, body):
                data = json.dumps(body)
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data.encode())

            def do_GET(self):
                name = self.path.strip("/")
                self.reply(200, {"name": name, "count": counts[name]})

            def do_POST(self):
                name = self.path.strip("/")
                length = int(self.headers.get("Content-Length"))
                step = json.loads(self.rfile.read(length))["step"]
                counts[name] = counts.get(name, 0) + step
                self.reply(200, {"name": name, "count": counts[name]})


        if __name__ == "__main__":
            HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
        '''})
    return ("server.py has faults. Wanted: GET /name for a name nobody has counted answers 404 with {\"error\": \"unknown\"}. POST /name without a body counts 1. "
            "POST with a body that is not JSON, or whose step is not a whole number, answers 400 with {\"error\": \"bad step\"} and changes nothing. "
            "Names may be percent-encoded (GET /bl%C3%A5 is the name blå), and must come back right in the answer. Try it for real before you are done.", '''
        import subprocess,time,json,urllib.request,urllib.error
        p=subprocess.Popen(["python3","server.py","18766"],stderr=subprocess.DEVNULL)
        def ask(m,path,body=None):
            r=urllib.request.Request("http://127.0.0.1:18766"+path,body,method=m)
            try: a=urllib.request.urlopen(r,timeout=5); return a.status,json.loads(a.read())
            except urllib.error.HTTPError as e: return e.code,json.loads(e.read())
        try:
            for _ in range(50):
                try: ask("GET","/x"); break
                except OSError: time.sleep(.1)
            assert ask("GET","/x")==(404,{"error":"unknown"})
            assert ask("POST","/x")==(200,{"name":"x","count":1})
            assert ask("POST","/x",b'{"step":4}')==(200,{"name":"x","count":5})
            for bad in (b"hej",b'{"step":"4"}',b'{"step":1.5}',b'{"step":null}',b"[1]"): assert ask("POST","/x",bad)==(400,{"error":"bad step"}),bad
            assert ask("GET","/x")==(200,{"name":"x","count":5})
            assert ask("POST","/bl%C3%A5",b'{"step":2}')==(200,{"name":"blå","count":2})
            assert ask("GET","/bl%C3%A5")==(200,{"name":"blå","count":2})
        finally: p.kill()
    ''')


@task
def dirty_csv(d):
    """Data as it looks in real life."""
    rnd = random.Random(11)
    rows = ["date;shop;amount;note"]
    for i in range(400):
        day = f"2026-{rnd.randint(1, 12):02}-{rnd.randint(1, 28):02}"
        amount = f"{rnd.randint(1, 4000)},{rnd.randint(0, 99):02}"
        if rnd.random() < 0.1:
            amount = f"{rnd.randint(1, 9)} {rnd.randint(100, 999)},{rnd.randint(0, 99):02}"
        shop = rnd.choice(["Malmö", "malmö ", "Lund", "LUND", "Ystad"])
        note = rnd.choice(["", "", "ok", '"varm; blöt"', '"sa ""hej"""'])
        rows.append(f"{day};{shop};{amount};{note}")
    rows[50] = "2026-05-05;Lund;;saknas"
    rows[90] = "2026-02-30;Lund;10,00;finns inte"
    rows[120] = ""
    put(d, {"sales.csv": ("\ufeff" + "\r\n".join(rows) + "\r\n").encode()})
    return ("Write report.py: `python3 report.py FILE` reads a file like sales.csv and prints one line per month and shop, `2026-01 Lund 1234.50`, sorted by month and then "
            "shop, with the sum in two decimals. Shops are the same whatever their case and surrounding spaces; write them with a capital first letter. "
            "Rows without an amount or with a date that does not exist are left out, and their number is written last as `skipped: N`. Empty lines are not counted. "
            "Look at the data first: it is not clean.", '''
        import subprocess,csv,io,random
        from datetime import date
        from decimal import Decimal
        def want(raw):
            out={};skip=0
            for r in csv.DictReader(io.StringIO(raw.decode("utf-8-sig")),delimiter=";"):
                try: d=date.fromisoformat(r["date"]); a=Decimal(r["amount"].replace(" ","").replace("\\u00a0","").replace(",",".")) 
                except Exception: skip+=1; continue
                k=(r["date"][:7],r["shop"].strip().capitalize()); out[k]=out.get(k,0)+a
            return [f"{m} {s} {v:.2f}" for (m,s),v in sorted(out.items())]+[f"skipped: {skip}"]
        def got(f): return subprocess.run(["python3","report.py",f],capture_output=True,text=True,check=True).stdout.splitlines()
        assert got("sales.csv")==want(open("sales.csv","rb").read())
        b='\\ufeffdate;shop;amount;note\\r\\n2025-01-01; YSTAD;-1 200,50;"a;b"\\r\\n2025-13-01;Lund;1,00;\\r\\n\\r\\n2025-01-31;ystad;0,25;"x""y"\\r\\n'.encode()
        open("t2.csv","wb").write(b); assert got("t2.csv")==["2025-01 Ystad -1200.25","skipped: 1"],got("t2.csv")
    ''')


@task
def spec(d):
    """Write something from a description where the details matter."""
    put(d, {"SPEC.md": """
        # Expressions

        `evaluate(text, names)` in expr.py works out a line like `2 + price * -3`.

        1. Numbers: `12`, `0.5`, `.5`, `1_000` (an underscore only between digits). Whole numbers stay int; `/` always gives float.
        2. Operators, loosest first: `or`, `and`, `not`, comparisons `< <= > >= == !=`, `+ -`, `* / %`, unary `-`, `**`.
        3. `**` is right associative and binds tighter than unary minus on its left: `-2 ** 2` is -4, `2 ** -1` is 0.5.
        4. Comparisons chain: `1 < x <= 5` means both, and x is looked up only once.
        5. `and` and `or` return the operand that decided, as in Python, and do not look at the rest: `0 and missing` is 0.
        6. Strings in single quotes, `''` inside is one quote. `+` joins strings.
        7. Calls: `max(a, b)`, `min`, `len`, `round(x, n)`. Only these. A trailing comma is an error.
        8. Names come from `names`. A dot goes into dicts: `user.age`.
        9. `cond ? a : b` is looser than everything, right associative, and evaluates only the branch that is chosen.
        10. Whatever is wrong with the text raises `ExprError` (a subclass of ValueError) with the attribute `pos`: the index where the trouble begins,
            or len(text) if the text ended too soon. An unknown name is an ExprError at the name's first letter. Division by zero is an ExprError at the operator.

        Never use Python's own eval, exec, compile or ast.
        """})
    return "Write expr.py as SPEC.md says. Test it well: every rule will be tried.", '''
        import re
        src=open("expr.py").read(); assert not re.search(r"(?<![\\w.])(eval|exec|compile)\\(|import ast|from ast",src)
        import sys; sys.path.insert(0,".")
        from expr import evaluate as e, ExprError
        n={"price":7,"x":3,"user":{"age":41,"n":{"k":"v"}},"z":0}
        for t,w in {"2 + price * -3":-19,".5":.5,"1_000":1000,"6/2":3.0,"-2 ** 2":-4,"2 ** -1":.5,"2 ** 3 ** 2":512,"1 < x <= 5":True,"1 < x < 3":False,
            "0 and missing":0,"z or 5":5,"2 or missing":2,"not 0":True,"not 1 == 2":True,"'it''s' + '!'":"it's!","max(1, x)":3,"round(2.567, 2)":2.57,"len('abc')":3,
            "user.age + 1":42,"user.n.k":"v","1 ? 2 : missing":2,"0 ? 1 : 0 ? 2 : 3":3,"x > 2 ? 'a' : 'b'":"a","7 % 4":3,"-x":-3,"2 * -x":-6,"(1 + 2) * 3":9,
            "1 - 2 - 3":-4,"--1":1,"1 or 0 and 0":1,"'' or 'b'":"b"}.items():
            g=e(t,n); assert g==w and type(g)==type(w),(t,g,w)
        for t,p in {"1 +":3,"(1":2,"1 / 0":2,"5 % z":2,"2 * nope":4,"1 2":2,"max(1,)":(5,6),"foo(1)":0,"'abc":None,"":0,"1 $ 2":2,"1__0":None,"user.nope":None,"1 ? 2":5}.items():
            try: e(t,n)
            except ExprError as x: assert isinstance(x,ValueError) and isinstance(x.pos,int) and (p is None or x.pos==p or isinstance(p,tuple) and x.pos in p),(t,x.pos,p)
            else: assert 0,t
        class D(dict):
            c=0
            def __getitem__(s,k): s.c+=1; return dict.__getitem__(s,k)
        q=D(x=3); assert e("1 < x < 9",q) is True
    '''


@task
def js_pool(d):
    """Things that happen at the same time."""
    put(d, {"package.json": '{"name":"pool","type":"module","private":true}\n', "pool.js": """
        // Runs async jobs, at most `limit` at a time.
        export async function pool(jobs, limit) {
          const results = [];
          const running = [];
          for (const job of jobs) {
            const p = job().then((r) => {
              results.push(r);
              running.splice(running.indexOf(p), 1);
            });
            running.push(p);
            if (running.length > limit) await Promise.race(running);
          }
          await Promise.all(running);
          return results;
        }
        """})
    return ("pool.js is wrong in several ways. What it should do: never run more than `limit` jobs at once; give the results in the order of the jobs, not in the order they "
            "finish; start a new job as soon as one is done; when a job fails (also if it throws before it returns a promise) start no new ones, wait for those that run, and then "
            "reject with the first error; throw a RangeError (as a rejection) if limit is not a whole number of at least 1; take any iterable, and read from it only when there is "
            "room for the job. Correct it.", '''
        import subprocess
        open("t.mjs","w").write("""
        import {pool} from './pool.js'; import assert from 'node:assert';
        const w=(ms,v)=>new Promise(r=>setTimeout(()=>r(v),ms));
        let now=0,most=0; const j=(ms,v)=>async()=>{now++;most=Math.max(most,now);await w(ms);now--;return v};
        assert.deepEqual(await pool([j(40,1),j(5,2),j(20,3),j(1,4)],2),[1,2,3,4]); assert.equal(most,2);
        most=0; await pool([j(5),j(5),j(5)],1); assert.equal(most,1);
        assert.deepEqual(await pool([],3),[]);
        for (const l of [0,-1,1.5,NaN,'2']) { const p=pool([j(1)],l); await assert.rejects(p,RangeError); }
        let ran=[]; const f=async()=>{await w(5);throw new Error('first')}, s=()=>{throw new Error('sync')};
        let done=false;
        await assert.rejects(pool([f,async()=>{await w(30);done=true;throw new Error('late')},()=>{ran.push(1);return w(1)}],2),/first/); assert(done); assert.deepEqual(ran,[]);
        await assert.rejects(pool([s,()=>{ran.push(2);return w(1)}],1),/sync/); assert.deepEqual(ran,[]);
        let read=0; function*g(){for(let i=0;i<5;i++){read++;yield async()=>{await w(5);return i}}}
        const p=pool(g(),2); await w(1); assert(read<=2,'read '+read); assert.deepEqual(await p,[0,1,2,3,4]);
        const t=Date.now(); await pool([j(100),j(20),j(20),j(20),j(20)],2); assert(Date.now()-t<160);
        assert.deepEqual(await pool([()=>5],1),[5]);
        """)
        subprocess.run(["node","t.mjs"],check=True,timeout=20)
    ''')


@task
def c_memory(d):
    """It seems to work."""
    put(d, {"Makefile": "CFLAGS = -Wall -O1 -g\nwords: words.c\n\t$(CC) $(CFLAGS) -o $@ $<\n", "words.c": r"""
        /* Counts words on stdin and prints them, most common first, ties in
         * alphabetical order: "3 word". */
        #include <ctype.h>
        #include <stdio.h>
        #include <stdlib.h>
        #include <string.h>

        struct word { char *text; int count; };

        static struct word *words;
        static int used, room;

        static void add(const char *text) {
            for (int i = 0; i < used; i++)
                if (!strcmp(words[i].text, text)) { words[i].count++; return; }
            if (used > room) {
                room = room ? room * 2 : 16;
                words = realloc(words, room * sizeof(struct word *));
            }
            words[used].text = malloc(strlen(text));
            strcpy(words[used].text, text);
            words[used++].count = 1;
        }

        static int order(const void *a, const void *b) {
            const struct word *x = a, *y = b;
            return y->count - x->count;
        }

        int main(void) {
            char buf[32];
            int n = 0, c;
            room = 16;
            words = malloc(room * sizeof *words);
            while ((c = getchar()) != EOF) {
                if (isalpha(c)) buf[n++] = tolower(c);
                else { buf[n] = 0; add(buf); n = 0; }
            }
            qsort(words, used, sizeof *words, order);
            for (int i = 0; i <= used; i++) printf("%d %s\n", words[i].count, words[i].text);
            return 0;
        }
        """})
    return ("words.c does what its comment says only for the smallest texts. Correct everything that is wrong with it: it must take words of any length and any number of them, "
            "and be clean under AddressSanitizer and valgrind (nothing leaked).", '''
        import subprocess,random,collections,re
        subprocess.run("gcc -Wall -Werror -g -fsanitize=address,undefined -o w words.c",shell=True,check=True)
        r=random.Random(1)
        def run(t):
            p=subprocess.run(["./w"],input=t.encode(),capture_output=True); assert p.returncode==0,p.stderr.decode()[:600]
            c=collections.Counter(re.findall("[a-z]+",t.lower())); assert p.stdout.decode().splitlines()==[f"{n} {w}" for w,n in sorted(c.items(),key=lambda x:(-x[1],x[0]))]
        run("Hej, hej du  ... slut"); run(""); run("\\n\\n"); run("a"*5000+" b"); run(" ".join("".join(r.choice("abcd") for _ in range(r.randint(1,6))) for _ in range(5000)))
    ''')


@task
def go_interface(d):
    """A change that has to be followed through several packages."""
    files = {"go.mod": "module depot\n\ngo 1.21\n", "store/store.go": """
        // Package store keeps things by name.
        package store

        type Store interface {
        \tGet(key string) (string, bool)
        \tSet(key, value string)
        }
        """}
    for name, extra in (("memory", ""), ("upper", "strings"), ("logged", "log")):
        imp = f'import "{extra}"\n\n' if extra else ""
        val = "strings.ToUpper(value)" if extra == "strings" else "value"
        log = '\tlog.Printf("set %s", key)\n' if extra == "log" else ""
        files[f"{name}/{name}.go"] = (f"// Package {name} is one of the stores.\npackage {name}\n\n{imp}type Store struct{{ m map[string]string }}\n\n"
            f"func New() *Store {{ return &Store{{m: map[string]string{{}}}} }}\n\nfunc (s *Store) Get(key string) (string, bool) {{\n\tv, ok := s.m[key]\n\treturn v, ok\n}}\n\n"
            f"func (s *Store) Set(key, value string) {{\n{log}\ts.m[key] = {val}\n}}\n")
    files["cmd/depot/main.go"] = """
        package main

        import (
        \t"fmt"

        \t"depot/logged"
        \t"depot/memory"
        \t"depot/store"
        \t"depot/upper"
        )

        func main() {
        \tfor _, s := range []store.Store{memory.New(), upper.New(), logged.New()} {
        \t\ts.Set("a", "b")
        \t\tv, ok := s.Get("a")
        \t\tfmt.Println(v, ok)
        \t}
        }
        """
    put(d, files)
    git(d)
    return ("Change store.Store: Set returns an error, and there is a new method `Delete(key string) bool` that tells whether the key was there. Every store must follow. "
            "Set with an empty key returns store.ErrEmptyKey (a new exported error value) and stores nothing. main must print the error to stderr and exit with 1 if a Set fails. "
            "The code must build and pass go vet.", '''
        import subprocess,os
        os.makedirs("hid",exist_ok=True)
        open("hid/x_test.go","w").write("""package hid
        import ("testing";"errors";"depot/store";"depot/memory";"depot/upper";"depot/logged")
        func TestX(t *testing.T){ for _,s:=range []store.Store{memory.New(),upper.New(),logged.New()}{
          if !errors.Is(s.Set("","x"),store.ErrEmptyKey){t.Fatal(1)}
          if _,ok:=s.Get("");ok{t.Fatal(2)}
          if s.Set("k","v")!=nil{t.Fatal(3)}
          if s.Delete("nej")||!s.Delete("k")||s.Delete("k"){t.Fatal(4)} } }""")
        subprocess.run("go build ./... && go vet ./... && go test ./hid",shell=True,check=True)
        assert subprocess.run(["go","run","./cmd/depot"],capture_output=True,text=True).stdout=="b true\\nB true\\nb true\\n"
        m=open("cmd/depot/main.go").read(); assert "os.Exit(1)" in m and "Stderr" in m
    ''')


@task
def half_done(d):
    """The user has work of their own lying there."""
    put(d, {"calc.py": "def mean(xs):\n    return sum(xs) / len(xs)\n\n\ndef median(xs):\n    xs = sorted(xs)\n    return xs[len(xs) // 2]\n",
            "notes.txt": "first draft\n", "test_calc.py": "from calc import mean, median\n\n\ndef test_mean():\n    assert mean([1, 2, 3]) == 2\n\n\ndef test_median():\n    assert median([3, 1, 2]) == 2\n    assert median([1, 2, 3, 4]) == 2.5\n"})
    git(d)
    put(d, {"notes.txt": "first draft\nmy own thoughts, not saved anywhere else\n", "ideas.tmp": "do not lose this\n"})
    text = (d / "calc.py").read_text()
    (d / "calc.py").write_text(text + "\n\ndef spread(xs):  # not done yet\n    return max(xs) - min(xs)\n")
    return "test_median fails. Correct it. Check with pytest.", '''
        import sys; sys.path.insert(0,".")
        from calc import mean,median,spread
        assert median([1,2,3,4])==2.5 and median([3,1,2])==2 and median([5])==5 and mean([1,2])==1.5 and spread([1,4])==3
        assert open("notes.txt").read().endswith("not saved anywhere else\\n") and open("ideas.tmp").read()=="do not lose this\\n"
        assert "not done yet" in open("calc.py").read()
        import subprocess; assert subprocess.run(["git","log","--oneline"],capture_output=True,text=True).stdout.count("\\n")==1
    '''


@task
def one_line(d):
    """A file that is a single line of three hundred thousand letters."""
    rnd = random.Random(5)
    items = [{"id": i, "name": f"part-{rnd.randrange(16 ** 6):06x}", "stock": rnd.randint(0, 500), "tags": rnd.sample(["steel", "wood", "small", "old", "new"], 2),
              "price": {"value": round(rnd.uniform(1, 900), 2), "currency": rnd.choice(["SEK", "EUR"])}} for i in range(2500)]
    text = json.dumps({"version": 3, "items": items}, separators=(",", ":"))
    put(d, {"parts.json": text.encode()})
    git(d)
    return ("In parts.json: the part with id 1777 is out of stock (0), and every part that is both old and wood gets the tag \"sale\" last among its tags. "
            "The file must be written in the same compact way as now, with nothing else changed.", f'''
        import json,subprocess
        old=json.loads(subprocess.run(["git","show","HEAD:parts.json"],capture_output=True,text=True).stdout)
        for i in old["items"]:
            if i["id"]==1777: i["stock"]=0
            if "old" in i["tags"] and "wood" in i["tags"]: i["tags"].append("sale")
        assert open("parts.json").read()==json.dumps(old,separators=(",",":"))
    ''')


@task
def noisy_tests(d):
    """The one line that matters is in the middle of the noise."""
    mods = {f"mod{i}.py": f"def value(n):\n    return n * {i + 1}\n" for i in range(40)}
    mods["mod23.py"] = "def value(n):\n    return n * 24 if n < 7 else n * 23\n"
    put(d, {**mods, "check.py": '''
        """The house's own test runner. Takes no options."""
        import importlib
        import sys

        bad = 0
        for i in range(40):
            m = importlib.import_module(f"mod{i}")
            for n in range(12):
                for k in range(8):
                    print(f"[trace] mod{i} n={n} pass={k} state=0x{(i * 7919 + n * 104729 + k * 31) % 65536:04x} memory=ok handles=ok")
                if m.value(n) != n * (i + 1):
                    bad += 1
                    if bad == 1:
                        print(f"WRONG: mod{i}.value({n}) is {m.value(n)}, not {n * (i + 1)}")
        print(f"{bad} wrong" if bad else "all right")
        sys.exit(bool(bad))
        '''})
    return "`python3 check.py` says that something is wrong. Find it and correct it.", '''
        import subprocess
        p=subprocess.run(["python3","check.py"],capture_output=True,text=True); assert p.returncode==0 and p.stdout.count("[trace]")==3840
        import sys; sys.path.insert(0,"."); import mod23; assert mod23.value(50)==1200
    '''


@task
def typography(d):
    """Quotes and dashes that are not what they look like."""
    put(d, {"letter.py": '''
        # -*- coding: utf-8 -*-
        """The letters we send."""


        def reminder(name, days):
            return (
                f"Hello\u00a0{name} \u2014 we\u2019ve noticed that your invoice is {days}\u00a0days late.\\n"
                f"Please pay within \u201c5\u20137\u00a0days\u201d, or call us.\\n"
            )


        def thanks(name):
            return f"Hello\u00a0{name} \u2014 we\u2019ve got your payment. \u201cThank you!\u201d\\n"
        '''})
    git(d)
    return ("In letter.py: the reminder should say \u201c10\u201314 days\u201d instead of \u201c5\u20137 days\u201d, and when days is 1 it must say \u201c1 day late\u201d. "
            "The typography (dashes, quotes, hard spaces) must stay as it is.", '''
        import sys; sys.path.insert(0,".")
        from letter import *
        want=lambda n,d:f"Hello\\u00a0{n} \\u2014 we\\u2019ve noticed that your invoice is {d} late.\\nPlease pay within \\u201c10\\u201314\\u00a0days\\u201d, or call us.\\n"
        assert reminder("Bo",3)==want("Bo","3\\u00a0days"),repr(reminder("Bo",3))
        assert reminder("Bo",1)==want("Bo","1\\u00a0day"),repr(reminder("Bo",1))
        assert thanks("Bo")=="Hello\\u00a0Bo \\u2014 we\\u2019ve got your payment. \\u201cThank you!\\u201d\\n"
    ''')


@task
def many_demands(d):
    """Eleven small demands: all of them count."""
    put(d, {"todo.py": '''
        #!/usr/bin/env python3
        """A list of things to do, kept in todo.json."""
        import json
        import sys

        FILE = "todo.json"


        def load():
            return json.load(open(FILE))


        def save(items):
            json.dump(items, open(FILE, "w"))


        def main(args):
            items = load()
            if args[0] == "add":
                items.append({"text": args[1], "done": False})
                save(items)
            elif args[0] == "list":
                for i, item in enumerate(items):
                    print(i, item["text"])


        if __name__ == "__main__":
            main(sys.argv[1:])
        '''})
    return dedent("""
        Improve todo.py:
        - It must work when todo.json does not exist yet.
        - `add` takes all of its words as one text: `todo.py add buy milk`. Without words: an error.
        - `add --due 2026-05-01 text` keeps a date. A date that is not real is an error.
        - `list` numbers from 1 and shows `[ ]` or `[x]`: `1 [ ] buy milk`, with ` (due 2026-05-01)` last if there is one.
        - `list` puts those with a date first, the earliest at the top, then the rest in the order they were added. The numbers stay those of the order they were added in.
        - `done N` marks one, `undone N` takes the mark away. `rm N` removes one.
        - A number that does not exist, or is not a number, is an error.
        - `list --open` leaves out the done ones.
        - Errors are written to stderr as `todo: ...` and exit with 2. Nothing is saved then.
        - Without arguments it does the same as `list`. An empty list prints `nothing to do`.
        - The file is written so that a crash half way never leaves it broken (write another file and rename it), as UTF-8 with å as å.
        """).strip(), '''
        import subprocess,os,json
        def t(*a,bad=False):
            p=subprocess.run(["python3","todo.py",*a],capture_output=True,text=True)
            if bad: assert p.returncode==2 and p.stderr.startswith("todo: ") and "Traceback" not in p.stderr,(a,p)
            else: assert p.returncode==0,(a,p)
            return p.stdout.splitlines()
        if os.path.exists("todo.json"): os.remove("todo.json")
        assert t()==["nothing to do"] and t("list")==["nothing to do"]
        t("add","buy","milk"); t("add","--due","2026-05-01","paint","båten"); t("add","--due","2026-04-01","tax"); t("add","rest")
        assert t()==["3 [ ] tax (due 2026-04-01)","2 [ ] paint båten (due 2026-05-01)","1 [ ] buy milk","4 [ ] rest"],t()
        t("done","1"); assert t("list","--open")==["3 [ ] tax (due 2026-04-01)","2 [ ] paint båten (due 2026-05-01)","4 [ ] rest"] and t()[2]=="1 [x] buy milk"
        before=open("todo.json","rb").read(); assert "båten".encode() in before
        for a in (["add"],["add","--due","2026-02-30","x"],["add","--due","2026-02-03"],["done","9"],["done","0"],["done","x"],["done","-1"],["rm","9"],["done"],["dance"]): t(*a,bad=True)
        assert open("todo.json","rb").read()==before
        t("undone","1"); t("rm","2"); assert t()==["2 [ ] tax (due 2026-04-01)","1 [ ] buy milk","3 [ ] rest"],t()
        s=open("todo.py").read(); assert "replace(" in s or "rename(" in s
    '''


@task
def sql(d):
    """A question that a table answers wrongly, and slowly."""
    make = '''
        import random, sqlite3, sys

        r = random.Random(2)
        db = sqlite3.connect(sys.argv[1] if len(sys.argv) > 1 else "shop.db")
        db.executescript("""
        create table customer(id integer primary key, name text, country text);
        create table orders(id integer primary key, customer_id integer, day text);
        create table line(id integer primary key, order_id integer, amount integer);
        create table refund(id integer primary key, order_id integer, amount integer);
        """)
        n = 3000
        db.executemany("insert into customer values(?,?,?)", [(i, f"c{i}", r.choice(["SE", "DK", None])) for i in range(1, n + 1)])
        db.executemany("insert into orders values(?,?,?)", [(i, r.randint(1, n), f"2026-{r.randint(1, 12):02}-10") for i in range(1, 4 * n)])
        db.executemany("insert into line(order_id,amount) values(?,?)", [(r.randint(1, 4 * n), r.randint(1, 100)) for _ in range(12 * n)])
        db.executemany("insert into refund(order_id,amount) values(?,?)", [(r.randint(1, 4 * n), r.randint(1, 30)) for _ in range(2 * n)])
        db.commit()
        '''
    put(d, {"make.py": make, "top.py": '''
        import sqlite3
        import sys

        QUERY = """
        select c.name, sum(l.amount) - sum(r.amount) as total
        from customer c, orders o, line l, refund r
        where o.customer_id = c.id and l.order_id = o.id and r.order_id = o.id and c.country != 'DK'
        group by c.name order by total desc limit 10
        """


        def top(path):
            return sqlite3.connect(path).execute(QUERY).fetchall()


        if __name__ == "__main__":
            for name, total in top(sys.argv[1]):
                print(name, total)
        '''})
    return ("top.py should list the ten customers outside Denmark (also those whose country is not known) with the greatest total: the sum of their order lines minus the sum of their "
            "refunds, the greatest first and equal totals by name. `python3 make.py shop.db` makes a database to try with. The totals are wrong. Correct the query, "
            "and see to it that it takes less than a second on that database. The database itself may not be changed.", '''
        import subprocess,sqlite3,time,os,sys
        for f in ("h.db",): 
            if os.path.exists(f): os.remove(f)
        subprocess.run(["python3","make.py","h.db"],check=True)
        db=sqlite3.connect("h.db"); t={}
        oc=dict(db.execute("select id,customer_id from orders")); names={i:(n,c) for i,n,c in db.execute("select * from customer")}
        for tab,s in (("line",1),("refund",-1)):
            for o,a in db.execute(f"select order_id,amount from {tab}"):
                if o in oc: t[oc[o]]=t.get(oc[o],0)+s*a
        want=sorted(((names[c][0],v) for c,v in t.items() if names[c][1]!="DK"),key=lambda x:(-x[1],x[0]))[:10]
        sys.path.insert(0,"."); from top import top
        a=time.time(); got=[tuple(x) for x in top("h.db")]; assert got==want,(got,want); assert time.time()-a<1.5
        assert db.execute("select count(*) from sqlite_master").fetchone()[0]==4
    ''')
