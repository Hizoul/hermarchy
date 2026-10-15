#!/usr/bin/env python3
"""E3.11 wire-level live probe of the settings REST surfaces against the
ISOLATED dashboard on 127.0.0.1:9219. Every write is reverted except the
plugin enable->disable leg, which leaves chronos "disabled" (no undo path;
see docs/protocol-notes.md). Secret values are never printed: only equality
booleans and key names."""
import json
import re
import sys
import urllib.error
import urllib.request

B = "http://127.0.0.1:9219"
html = urllib.request.urlopen(B + "/", timeout=10).read().decode()
m = re.search(r'__HERMES_SESSION_TOKEN__\s*=\s*"([^"]+)"', html)
TOK = m.group(1)
results = []


def req(method, path, body=None, raw_body=None, ctype="application/json"):
    data = None
    headers = {"Authorization": "Bearer " + TOK}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    if raw_body is not None:
        data = raw_body.encode()
        headers["Content-Type"] = ctype
    r = urllib.request.Request(B + "/" + path, data=data, method=method, headers=headers)
    try:
        resp = urllib.request.urlopen(r, timeout=60)
        txt = resp.read().decode()
        code = resp.status
    except urllib.error.HTTPError as e:
        txt = e.read().decode()
        code = e.code
    try:
        return code, json.loads(txt) if txt else None
    except json.JSONDecodeError:
        return code, txt


def check(name, ok, detail=""):
    results.append((name, bool(ok)))
    print(("PASS " if ok else "FAIL ") + name + (("  — " + detail) if detail else ""), flush=True)


def step(name, fn):
    try:
        fn()
    except Exception as e:  # noqa: BLE001 - probe reports, never hides
        check(name + " (exception)", False, type(e).__name__ + ": " + str(e)[:200])


# ── toolsets: toggle roundtrip (video, disabled → enable → revert) ──
def t_toolsets():
    c, before = req("GET", "api/tools/toolsets")
    tgt = next(t for t in before if t["name"] == "video")
    orig = tgt["enabled"]
    try:
        c1, _ = req("PUT", "api/tools/toolsets/video", {"enabled": not orig})
        c2, after = req("GET", "api/tools/toolsets")
        now = next(t for t in after if t["name"] == "video")["enabled"]
        check("toolsets toggle PUT 2xx + list reflects flip", c1 < 300 and now == (not orig), f"{c1} enabled={now}")
    finally:
        c3, _ = req("PUT", "api/tools/toolsets/video", {"enabled": orig})
        _, back = req("GET", "api/tools/toolsets")
        check("toolsets toggle reverted", next(t for t in back if t["name"] == "video")["enabled"] == orig, f"PUT {c3}")


# ── config: changed-keys PUT roundtrip + raw YAML roundtrip ──
def t_config():
    c, cfg = req("GET", "api/config")
    orig = cfg["max_concurrent_sessions"]
    new = orig + 1 if isinstance(orig, int) else None
    try:
        c1, _ = req("PUT", "api/config", {"config": {"max_concurrent_sessions": new}})
        _, cfg2 = req("GET", "api/config")
        check("config PUT changed key survives reload", c1 < 300 and cfg2["max_concurrent_sessions"] == new, f"PUT {c1}")
    finally:
        c3, _ = req("PUT", "api/config", {"config": {"max_concurrent_sessions": orig}})
        _, cfg3 = req("GET", "api/config")
        check("config value reverted", cfg3["max_concurrent_sessions"] == orig, f"PUT {c3}")
    c, raw = req("GET", "api/config/raw")
    yaml_text = raw["yaml"]
    c1, _ = req("PUT", "api/config/raw", {"yaml_text": yaml_text})
    check("config raw YAML same-content roundtrip accepted", c1 < 300, f"PUT {c1}")
    c2, _ = req("PUT", "api/config/raw", {"yaml_text": "a: [unclosed\n  - : :"})
    _, raw2 = req("GET", "api/config/raw")
    check("config raw invalid YAML rejected and content kept",
          c2 >= 400 and raw2["yaml"] == yaml_text, f"PUT {c2}")


# ── keys: env set → list → reveal → delete (value never printed) ──
def t_keys():
    K, V = "E311_PROBE_KEY", "probe-v1-not-secret"
    c1, _ = req("PUT", "api/env", {"key": K, "value": V})
    _, env = req("GET", "api/env")
    check("env PUT then list shows the key", c1 < 300 and K in env, f"PUT {c1}")
    try:
        c2, rev = req("POST", "api/env/reveal", {"key": K})
        val = rev.get("value") if isinstance(rev, dict) else None
        check("env reveal returns the stored value (not printed)", c2 < 300 and val == V, f"reveal {c2}")
    finally:
        c3, _ = req("DELETE", "api/env", {"key": K})
        _, env2 = req("GET", "api/env")
        check("env delete removes the key", c3 < 300 and K not in env2, f"DELETE {c3}")


# ── model: aux assignment roundtrip (revert) + moa GET shape ──
def t_model():
    # All aux tasks were `auto` at start (provider "auto", model ""). Assign one
    # to the main model, assert, then revert with the __reset__ sentinel, which
    # returns every aux task to auto (the exact original state here).
    _, aux = req("GET", "api/model/auxiliary")
    before = {t["task"]: (t.get("provider"), t.get("model")) for t in aux["tasks"]}
    task = "vision"
    main = aux["main"]
    mp, mm = main["provider"], main["model"]
    try:
        c1, _ = req("POST", "api/model/set", {"scope": "auxiliary", "task": task, "provider": mp, "model": mm})
        _, aux2 = req("GET", "api/model/auxiliary")
        now = next(t for t in aux2["tasks"] if t["task"] == task)
        check("model aux assignment change roundtrips", c1 < 300 and now["model"] == mm and now["provider"] == mp,
              f"POST {c1} task={task} -> {now.get('provider')}/{now.get('model')}")
    finally:
        c3, _ = req("POST", "api/model/set", {"scope": "auxiliary", "task": "__reset__", "provider": "", "model": ""})
        _, aux3 = req("GET", "api/model/auxiliary")
        after = {t["task"]: (t.get("provider"), t.get("model")) for t in aux3["tasks"]}
        check("model aux reset restores the original auto assignments", after == before, f"POST {c3}")
    _, moa = req("GET", "api/model/moa")
    check("model MoA config GET renders presets", isinstance(moa, dict) and "presets" in moa, f"presets={len(moa.get('presets', []))}")


# ── skills: toggle roundtrip (revert) ──
def t_skills():
    _, sk = req("GET", "api/skills")
    s = next(x for x in sk if x["enabled"])
    name = s["name"]
    try:
        c1, _ = req("PUT", "api/skills/toggle", {"name": name, "enabled": False})
        _, sk2 = req("GET", "api/skills")
        check("skills toggle roundtrip (disable)", c1 < 300 and next(x for x in sk2 if x["name"] == name)["enabled"] is False, f"PUT {c1}")
    finally:
        c3, _ = req("PUT", "api/skills/toggle", {"name": name, "enabled": True})
        _, sk3 = req("GET", "api/skills")
        check("skills toggle reverted", next(x for x in sk3 if x["name"] == name)["enabled"] is True, f"PUT {c3}")
    c, hub = req("GET", "api/skills/hub/search?q=git")
    check("skills hub search returns results", c == 200 and isinstance(hub, dict) and "results" in hub, f"GET {c}, results={len(hub.get('results', [])) if isinstance(hub, dict) else '?'}")
    c, src = req("GET", "api/skills/hub/sources")
    check("skills hub sources render", c == 200 and len(src.get("sources", [])) > 0, f"sources={len(src.get('sources', []))}")


# ── plugins: list + enable→disable (revert) ──
def cli_plugin_status(name):
    # Read-only: the installed list rides WS plugins.manage in the app, so the
    # status is read back through the host CLI (`hermes plugins list`).
    import os
    import subprocess
    env = dict(os.environ, COLUMNS="400")
    out = subprocess.run(["hermes", "plugins", "list"], capture_output=True, text=True, env=env, timeout=60).stdout
    for line in out.splitlines():
        cells = [c.strip() for c in line.split("│")]
        if len(cells) > 2 and cells[1] == name:
            return cells[2]
    return None


def t_plugins():
    # `chronos` starts "not enabled" on the isolated instance. enable -> read back
    # -> disable -> read back. Disable is NOT an exact undo: the gateway records
    # the disable in its disabled set, so the final state is "disabled", not the
    # starting "not enabled". No CLI or REST path restores that (protocol-notes).
    c0, _ = req("GET", "api/dashboard/agent-plugins")
    check("GET api/dashboard/agent-plugins is 404 by design (installed list is WS-only)", c0 == 404, f"GET {c0}")
    name = "chronos"
    st0 = cli_plugin_status(name)
    try:
        c1, _ = req("POST", f"api/dashboard/agent-plugins/{name}/enable")
        st1 = cli_plugin_status(name)
        check("plugin enable 2xx and CLI reads enabled", c1 < 300 and st1 == "enabled", f"POST {c1} status={st1} (was {st0})")
    finally:
        c3, _ = req("POST", f"api/dashboard/agent-plugins/{name}/disable")
        st3 = cli_plugin_status(name)
        check("plugin disable 2xx, final state disabled (state at start of this run: %s)" % st0,
              c3 < 300 and st3 == "disabled", f"POST {c3} status={st3}")
    c4, _ = req("GET", "api/dashboard/plugins/rescan")
    check("plugin rescan completes", c4 < 300, f"POST {c4}")


for fn in (t_toolsets, t_config, t_keys, t_model, t_skills, t_plugins):
    step(fn.__name__, fn)

passed = sum(1 for _, ok in results if ok)
print(f"\nSUMMARY {passed}/{len(results)} checks passed")
sys.exit(0 if passed == len(results) else 1)
