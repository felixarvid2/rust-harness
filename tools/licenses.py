#!/usr/bin/env python3
"""The licences of everything that is built into the program."""
import json
import pathlib
import subprocess

host = next(line.split()[1] for line in subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if line.startswith("host:"))
# What is linked in, as cargo builds it. The metadata alone also lists what is
# optional and left out.
tree = subprocess.check_output(
    ["cargo", "tree", "--locked", "-p", "loriner", "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}"],
    text=True)
linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
data = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", host]))
packages = [p for p in data["packages"] if p["source"] and (p["name"], "v" + p["version"]) in linked]

texts = {}
print("Loriner is built with these Rust packages. The licence texts follow the list.\n")
for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
    print(f"{p['name']} {p['version']}  {p['license'] or 'see its text'}  {p['repository'] or ''}")
    folder = pathlib.Path(p["manifest_path"]).parent
    # A package in a workspace often has its licence at the top of it.
    for where in [folder, *folder.parents][:3]:
        found = [f for f in sorted(where.iterdir()) if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE"))]
        for f in found:
            texts.setdefault(f.read_text(errors="replace").strip(), []).append(f"{p['name']} {p['version']}")
        if found:
            break
for text, users in texts.items():
    print("\n" + "=" * 78 + "\n" + ", ".join(users) + "\n\n" + text)
