#!/usr/bin/env python3
"""A pretend Himalaya 3 with one letter in the inbox, for the tests. It answers
as the real one does, and writes down what it was asked and given."""

import email, email.policy, email.utils, json, os, subprocess, sys, tomllib
from email.message import EmailMessage

args = sys.argv[1:]
if "--version" in args:
    print("himalaya v3.0.0 +imap +smtp")
    sys.exit()
with open(args[args.index("-c") + 1], "rb") as f:
    (address, account), = tomllib.load(f)["accounts"].items()
key = subprocess.run(account["imap"]["sasl"]["plain"]["password"]["command"], capture_output=True, text=True).stdout.strip()
args = [a for i, a in enumerate(args) if a not in ("-c", "--json") and args[i - 1] != "-c"]
given = sys.stdin.buffer.read()
with open(os.environ["HIMALAYA_LOG"], "a") as f:
    f.write(json.dumps({"args": args, "given": given.decode()}) + "\n")


def say(v, status=0):
    print(json.dumps(v))
    sys.exit(status)


def people(value):
    return [{"name": n or None, "email": a} for n, a in email.utils.getaddresses([str(value or "")]) if a]


def option(name):
    return [a.split("=", 1)[1] for a in args if a.startswith(f"--{name}=")]


what = " ".join(args[:2])
# The real one knows no others, and what is not known is an error.
known = {
    "account check": "", "envelope list": "mailbox page page-size", "envelope search": "mailbox page page-size", "message read": "mailbox",
    "message compose": "to cc subject attach", "message reply": "to cc subject attach all mailbox", "message parse": "", "message send": "",
    "message add": "mailbox flag", "message move": "from to", "flag add": "mailbox flag", "flag remove": "mailbox flag",
}[what].split()
options = args[2:args.index("--")] if "--" in args else args[2:]
if bad := [o for o in options if o.lstrip("-").split("=")[0] not in known]:
    say({"error": f"unexpected argument '{bad[0]}' found", "sources": []}, 2)
if what == "account check":
    ok = key == "abcdefghijklmnop"
    say({"accounts": [{"account": address, "backends": [
        {"backend": "imap", "ok": ok, "error": None if ok else "IMAP AUTHENTICATE PLAIN failed: NO"}]}]}, 0 if ok else 3)
bo = [{"name": "Bo Ek", "email": "bo@x.se"}]
if what in ("envelope list", "envelope search"):
    say({"envelopes": [{"id": "7", "flags": [], "subject": "Lördag", "from": bo, "to": people(address), "date": "2026-12-22T10:00:00+01:00"}],
         "nextPage": None, "errors": []})
if what == "message read":
    if args[-1] != "7":
        say({"error": f"Message `{args[-1]}` not found", "sources": []}, 1)
    say({"id": "7", "headers": {"from": bo, "replyTo": people("other@y.se"), "to": people(address), "subject": "Lördag"},
         "text": None, "html": "<p>Kommer du på <b>lördag</b>?</p>", "parts": []})
if what in ("message compose", "message reply"):
    m = EmailMessage()
    m["From"] = email.utils.formataddr((account.get("display-name", ""), address))
    m["To"] = ", ".join(option("to")) or "other@y.se"
    m["Subject"] = (option("subject") or ["Re: Lördag"])[0]
    m.set_content(given.decode())
    for path in option("attach"):
        with open(path, "rb") as f:
            m.add_attachment(f.read(), maintype="application", subtype="octet-stream", filename=os.path.basename(path))
    sys.stdout.buffer.write(m.as_bytes())
    sys.exit()
if what == "message parse":
    m = email.message_from_bytes(given, policy=email.policy.default)
    files = [{"role": "attachment", "filename": p.get_filename(), "mime": p.get_content_type(), "size": 1} for p in m.iter_attachments()]
    say({"headers": {"from": people(m["From"]), "to": people(m["To"]), "cc": people(m["Cc"]), "bcc": [], "subject": m["Subject"],
                     "invalid": {"to": []}},
         "text": m.get_body().get_content(), "html": None, "parts": files})
if what == "message send":
    say({"sent": True, "errors": []})
say({"count": 1, "errors": []})
