"""A benchmark home for Lary: your settings without your accounts, a fake
agent (fake-agent.mjs: no model, no network), and copies of your heaviest
chats pointed at that agent, titled "Bench 1", "Bench 2".

    python make_home.py <dst> [chat id or .lsf.jsonl file ...]

With no chats named, the two biggest in your Lary folder are taken. Your own
Lary folder is only read. Prints each chat's size, never its words.
"""
import json
import os
import shutil
import sys


def lary_folder():
    for var in ("LARY_HOME", "LARRIER_HOME"):
        if os.environ.get(var):
            return os.environ[var]
    if sys.platform == "win32":
        return os.path.join(os.environ["APPDATA"], "Lary")
    if sys.platform == "darwin":
        return os.path.expanduser("~/Library/Application Support/Lary")
    return os.path.expanduser("~/.local/share/lary")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    real = lary_folder()
    dst = os.path.abspath(sys.argv[1])
    fake = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake-agent.mjs")
    picks = sys.argv[2:]
    sessions = os.path.join(real, "sessions")
    if not picks:
        files = [os.path.join(sessions, f) for f in os.listdir(sessions) if f.endswith(".lsf.jsonl")]
        picks = sorted(files, key=os.path.getsize, reverse=True)[:2]
    if os.path.exists(dst):
        shutil.rmtree((chr(92) * 2 + "?" + chr(92) + dst) if sys.platform == "win32" else dst)
    os.makedirs(os.path.join(dst, "sessions"))
    cfg = json.load(open(os.path.join(real, "config.json"), encoding="utf-8"))
    cfg["accounts"] = []
    cfg["automations"] = []
    env = {"FAKE_RATE": "40", "FAKE_SUBS": "6", "FAKE_OUT_KB": "4", "FAKE_SECONDS": "150"}
    cfg["custom_agents"] = [{
        "id": "fake", "name": "Fake load", "command": "node", "args": [fake],
        "env": [[k, os.environ.get(k, v)] for k, v in env.items()],
        "protocol": "claude_stream", "models": [],
    }]
    settings = cfg.setdefault("settings", {})
    settings["session_mode"] = "normal"
    settings["auto_update"] = False
    settings["auto_import"] = False
    settings["live_sync"] = False
    settings["continue_interrupted"] = False
    json.dump(cfg, open(os.path.join(dst, "config.json"), "w", encoding="utf-8"))

    index = {}
    try:
        index = {e["id"]: e for e in json.load(open(os.path.join(real, "index.json"), encoding="utf-8"))}
    except (OSError, ValueError):
        pass
    out = []
    for n, pick in enumerate(picks):
        src = pick if os.path.exists(pick) else os.path.join(sessions, pick + ".lsf.jsonl")
        with open(src, encoding="utf-8") as f:
            head = json.loads(f.readline())
            rest = f.read()
        sid = head["id"]
        title = f"Bench {n + 1}"
        head.update({"agent": "custom:fake", "title": title, "pinned": True, "archived": False})
        # A chat imported from an agent's own sessions is held as Lary's here,
        # so it's listed and runs like any other.
        if isinstance(head.get("origin"), dict):
            head["origin"]["managed"] = True
        with open(os.path.join(dst, "sessions", sid + ".lsf.jsonl"), "w", encoding="utf-8") as f:
            f.write(json.dumps(head, ensure_ascii=False) + "\n" + rest)
        # The files it names (its subagents' transcripts, its pictures) come along.
        for folder, ext in (("subs", ".jsonl.gz"), ("media", "")):
            names = set()
            for part in rest.split(folder + "/")[1:] + rest.split(folder + chr(92) * 2)[1:]:
                name = part[:32]
                if len(name) == 32 and all(c in "0123456789abcdef" for c in name):
                    names.add(name)
            have = os.path.join(real, folder)
            if not names or not os.path.isdir(have):
                continue
            os.makedirs(os.path.join(dst, folder), exist_ok=True)
            for f in os.listdir(have):
                if f[:32] in names:
                    shutil.copy2(os.path.join(have, f), os.path.join(dst, folder, f))
        row = dict(index.get(sid) or {})
        row.update({"id": sid, "agent": "custom:fake", "title": title, "pinned": True, "managed": True, "archived": False, "unread": False})
        out.append(row)
        print(f"{title}: {os.path.getsize(src) / 1e6:.1f} MB, {rest.count(chr(10))} messages")
    json.dump(out, open(os.path.join(dst, "index.json"), "w", encoding="utf-8"))


if __name__ == "__main__":
    main()
