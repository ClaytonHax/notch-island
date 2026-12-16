#!/usr/bin/env python3
"""Validate every app pack in apps/*/app.json and write apps/index.json (see apps/SCHEMA.md).

Exit status is non-zero when any pack has a problem; index.json is then not written.
"""
import hashlib, json, os, re, sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps")
ROOT = os.path.normpath(ROOT)
KEY_RE = re.compile(r"^(app:[A-Za-z0-9._-]+|web:[a-z0-9]+(-[a-z0-9]+)*)$")
PERMS = {"automation", "accessibility", "full-disk", "none"}
SCRIPT_KINDS = {"jxa", "applescript", "shell"}
ACTION_KINDS = SCRIPT_KINDS | {"url", "menu", "keys", "open"}
TEMPLATE_RE = re.compile(r"\{(\w+)\}")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def check_pack(d, errs):
    base = os.path.join(ROOT, d)
    mp = os.path.join(base, "app.json")
    def err(msg): errs.append("%s: %s" % (d, msg))
    if not os.path.isfile(mp):
        err("missing app.json"); return None
    try:
        with open(mp, encoding="utf-8") as f: m = json.load(f)
    except Exception as e:
        err("invalid JSON: %s" % e); return None
    if not isinstance(m, dict):
        err("app.json is not an object"); return None
    if m.get("schema") != 1: err("schema must be 1")
    key = m.get("key")
    if not isinstance(key, str) or not KEY_RE.match(key):
        err("bad key %r (want app:<bundle> or web:<slug>)" % (key,)); return None
    expect = key[4:] if key.startswith("app:") else "web-" + key[4:]
    if d != expect: err("dir should be %r for key %s" % (expect, key))
    v = m.get("version")
    if not isinstance(v, int) or isinstance(v, bool) or v < 1: err("version must be an integer >= 1")
    perms = m.get("permissions")
    if not isinstance(perms, list) or not perms or any(p not in PERMS for p in perms): err("permissions must be a non-empty list of %s" % sorted(PERMS))
    if "title" in m and not isinstance(m["title"], str): err("title must be a string")

    sources = m.get("sources", {}); actions = m.get("actions", {})
    if not isinstance(sources, dict): err("sources must be an object"); sources = {}
    if not isinstance(actions, dict): err("actions must be an object"); actions = {}

    def file_ok(fn, what):
        if not isinstance(fn, str) or "/" in fn or fn.startswith("."): err("%s: bad file name %r" % (what, fn)); return
        if not os.path.isfile(os.path.join(base, fn)): err("%s: file %s missing" % (what, fn))

    for n, s in sources.items():
        kinds = [k for k in SCRIPT_KINDS if k in s]
        if len(kinds) != 1: err("source %s needs exactly one of jxa/applescript/shell" % n); continue
        file_ok(s[kinds[0]], "source " + n)
        if "ttl" in s and (not isinstance(s["ttl"], (int, float)) or s["ttl"] < 0): err("source %s: bad ttl" % n)
    for n, a in actions.items():
        kinds = [k for k in ACTION_KINDS if k in a]
        if len(kinds) != 1: err("action %s needs exactly one of %s" % (n, "/".join(sorted(ACTION_KINDS)))); continue
        k = kinds[0]
        if k in SCRIPT_KINDS: file_ok(a[k], "action " + n)
        if k == "url" and not (isinstance(a["url"], str) and re.match(r"^([A-Za-z][A-Za-z0-9+.-]*:|\{)", a["url"])): err("action %s: url needs a scheme" % n)
        if k == "menu" and not (isinstance(a["menu"], list) and a["menu"] and all(isinstance(x, str) for x in a["menu"])): err("action %s: menu must be a list of names" % n)
        if k == "keys" and not isinstance(a["keys"], str): err("action %s: keys must be a string" % n)
        if "args" in a and not (isinstance(a["args"], list) and all(isinstance(x, str) for x in a["args"])): err("action %s: args must be a list of strings" % n)

    def need_action(name, what):
        if name not in actions: err("%s references unknown action %r" % (what, name))
    def need_source(name, what):
        if name not in sources: err("%s references unknown source %r" % (what, name))

    st = m.get("status")
    if isinstance(st, dict):
        need_source(st.get("source"), "status")
        if not isinstance(st.get("text"), str): err("status.text must be a string")
    elif st is not None and not isinstance(st, str): err("status must be a string or {source,text}")
    f = m.get("field")
    if f is not None:
        if not isinstance(f, dict) or not isinstance(f.get("placeholder"), str): err("field needs a placeholder")
        else: need_action(f.get("action"), "field")
    bs = m.get("buttons", [])
    if not isinstance(bs, list) or len(bs) > 3: err("buttons must be a list of at most 3")
    else:
        for b in bs:
            if not isinstance(b, dict) or not isinstance(b.get("label"), str): err("button needs a label"); continue
            need_action(b.get("action"), "button %s" % b["label"])
    li = m.get("list")
    if li is not None:
        if not isinstance(li, dict): err("list must be an object")
        else:
            need_source(li.get("source"), "list")
            need_action(li.get("on_click"), "list.on_click")
            if not isinstance(li.get("title"), str): err("list.title must be a string")
            # placeholders in list templates should be plain field names
            for t in ("title", "subtitle", "detail", "icon"):
                if t in li and not isinstance(li[t], str): err("list.%s must be a string" % t)
    for k in m:
        if k not in {"schema", "key", "version", "title", "permissions", "status", "field", "buttons", "list", "sources", "actions"}:
            err("unknown top-level key %r" % k)

    files = {}
    for dp, dns, fns in os.walk(base):
        dns[:] = sorted(x for x in dns if not x.startswith("."))
        for fn in sorted(fns):
            if fn.startswith("."): continue
            p = os.path.join(dp, fn)
            files[os.path.relpath(p, base).replace(os.sep, "/")] = sha256(p)
    # every script file in the pack should be referenced
    used = {s.get(k) for s in sources.values() for k in SCRIPT_KINDS if k in s} | {a.get(k) for a in actions.values() for k in SCRIPT_KINDS if k in a}
    for fn in files:
        if fn != "app.json" and fn not in used: err("file %s is not referenced by the manifest" % fn)
    return key, {"dir": d, "version": v, "files": dict(sorted(files.items()))}


def main():
    errs = []; packs = {}
    for d in sorted(os.listdir(ROOT)):
        if not os.path.isdir(os.path.join(ROOT, d)) or d.startswith("."): continue
        r = check_pack(d, errs)
        if r:
            if r[0] in packs: errs.append("%s: duplicate key %s" % (d, r[0]))
            packs[r[0]] = r[1]
    if errs:
        print("%d problem(s):" % len(errs), file=sys.stderr)
        for e in errs: print("  " + e, file=sys.stderr)
        return 1
    out = {"schema": 1, "packs": dict(sorted(packs.items()))}
    with open(os.path.join(ROOT, "index.json"), "w", encoding="utf-8") as f:
        json.dump(out, f, indent=2, sort_keys=True, ensure_ascii=False); f.write("\n")
    print("wrote apps/index.json: %d packs" % len(packs))
    return 0


if __name__ == "__main__":
    sys.exit(main())
