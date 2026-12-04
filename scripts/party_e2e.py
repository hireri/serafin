#!/usr/bin/env python3
"""Two real Serafin clients in one party on a local server, driven over stdin (needs `--features testctl`).
Run inside a private network namespace so the clients' single-instance lock and the user's own app stay out of it:
  unshare --map-current-user --net python3 scripts/party_e2e.py <serafin-binary> <metroserver-binary>"""
import os, queue, shutil, subprocess, sys, tempfile, threading, time

BIN, SERVER = sys.argv[1], sys.argv[2]
ROOT = tempfile.mkdtemp(prefix="sfe2e-", dir="/tmp")


class Client:
    def __init__(self, name):
        self.name, self.replies = name, queue.Queue()
        home = os.path.join(ROOT, name)
        run = os.path.join(ROOT, "r" + name[0])
        for d in (home, run):
            os.makedirs(d, mode=0o700, exist_ok=True)
        env = {**os.environ, "WLR_BACKENDS": "headless", "WLR_RENDERER": "pixman", "WLR_LIBINPUT_NO_DEVICES": "1", "XDG_RUNTIME_DIR": run,
               "XDG_CONFIG_HOME": home + "/c", "XDG_DATA_HOME": home + "/d", "XDG_CACHE_HOME": home + "/k", "XDG_STATE_HOME": home + "/s",
               "SERAFIN_PARTY_SERVER": "ws://127.0.0.1:8099/ws", "LIBGL_ALWAYS_SOFTWARE": "1"}
        env.pop("WAYLAND_DISPLAY", None)
        self.p = subprocess.Popen(["cage", "--", BIN], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(home + ".log", "w"), text=True, bufsize=1)
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            if line.startswith("@@ "):
                self.replies.put(line[3:].strip())

    def shot(self, name):
        run = os.path.join(ROOT, "r" + self.name[0])
        sock = next((f for f in os.listdir(run) if f.startswith("wayland-") and not f.endswith(".lock")), "wayland-0")
        out = os.path.join(os.environ.get("SHOTS", ROOT), f"{self.name}-{name}.png")
        subprocess.run(["grim", out], env={**os.environ, "XDG_RUNTIME_DIR": run, "WAYLAND_DISPLAY": sock}, check=False)
        return out

    def cmd(self, line, timeout=60):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()
        return self.replies.get(timeout=timeout)

    def until(self, line, ok, timeout=30):
        end = time.time() + timeout
        while time.time() < end:
            r = self.cmd(line)
            if ok(r):
                return r
            time.sleep(0.5)
        raise SystemExit(f"{self.name}: {line!r} never satisfied (last {r!r})")


def state(c):
    f = dict(p.split("=", 1) for p in c.cmd("dump").split(" "))
    ids, played = (f[k].split(",") if f[k] else [] for k in ("ids", "played"))
    cur = int(f["cur"])
    return {"now": ids[cur] if ids else None, "ids": ids, "cur": cur, "next": ids[cur + 1:], "played": played}


def wait(pred, what, timeout=20):
    end = time.time() + timeout
    while time.time() < end:
        if pred():
            return True
        time.sleep(0.3)
    return False


FAILS = []


def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  {detail}"))
    if not ok:
        FAILS.append(name)


def settle(a, b, now, played=None):
    """Both clients on `now` (and, when given, with that played log)."""
    def ok():
        x, y = state(a), state(b)
        return x["now"] == y["now"] == now and (played is None or x["played"] == y["played"] == played)
    ok_ = wait(ok, now)
    return ok_, state(a), state(b)


def main():
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    srv = subprocess.Popen([SERVER], env={**os.environ, "PORT": "8099"}, cwd=ROOT, stdout=open(ROOT + "/server.log", "w"), stderr=subprocess.STDOUT)
    time.sleep(1.5)
    a, b = Client("host"), Client("guest")
    try:
        a.until("dump", lambda r: r.startswith("cur="), 90)
        b.until("dump", lambda r: r.startswith("cur="), 90)
        a.cmd("create")
        code = a.until("code", lambda r: r != "none")
        b.cmd(f"join {code}")
        a.until("approve", lambda r: r != "approved 0")
        time.sleep(2)

        a.cmd("play s1,s2,s3,s4,s5")
        ok, x, y = settle(a, b, "s1", [])
        check("both start on s1 with no history", ok, (x, y))
        a.cmd("next"); time.sleep(1.5); a.cmd("next")
        ok, x, y = settle(a, b, "s3", ["s2", "s1"])
        check("after A skips twice both logs are [s2, s1]", ok, (x, y))
        b.cmd("next")
        ok, x, y = settle(a, b, "s4", ["s3", "s2", "s1"])
        check("after B skips both logs agree and keep going", ok, (x, y))

        a.cmd("play m1,m2,m3,m4,m5 2")
        ok, x, y = settle(a, b, "m3", ["s4", "s3", "s2", "s1"])
        check("a new album mid-list keeps everyone's history", ok, (x, y))
        check("the earlier album tracks stay in A's context, not in its log", x["ids"] == ["m1", "m2", "m3", "m4", "m5"] and "m1" not in x["played"], x)

        a.cmd("play j1,j2,j3,j4,j5,j6")
        settle(a, b, "j1")
        a.cmd("jump 3")
        ok, x, y = settle(a, b, "j4")
        check("jumping ahead logs only the song left", ok and x["played"][0] == "j1" and "j2" not in x["played"] and "j3" not in y["played"], (x, y))

        a.cmd("prev")
        ok, x, y = settle(a, b, "j3")
        check("prev moves everyone to the same song", ok, (x, y))
        check("prev puts no song twice in a client's upcoming", len(set(y["next"])) == len(y["next"]) and len(set(x["next"])) == len(x["next"]), (x, y))
        check("prev logs the song that was left", x["played"][0] == "j4" and y["played"][0] == "j4", (x, y))

        before = state(a)
        a.cmd("hist 1")
        ok, x, y = settle(a, b, before["played"][1])
        check("clicking a History row plays it and logs the song left", ok and x["played"][0] == "j3", (x, y))

        before = state(a)
        a.cmd("roundtrip")
        after = state(a)
        check("a restart keeps the queue and the log", before == after, (before, after))

        b.cmd("play al1,al2,al3,al4,al5 2")
        time.sleep(1)
        b.cmd("prev")
        ok = wait(lambda: state(b)["now"] == "al2", "al2")
        check("an album started mid-list still goes back to the track before it", ok and state(b)["ids"][:2] == ["al1", "al2"], state(b))

        # Cap, last song, queue edits and rejoining.
        a.cmd("play " + ",".join(f"c{i}" for i in range(1, 201)))
        settle(a, b, "c1")
        a.cmd("skip 170")
        time.sleep(1)
        x = state(a)
        check("the log is capped at 150, newest first", x["now"] == "c171" and len(x["played"]) == 150 and x["played"][0] == "c170" and x["played"][-1] == "c21", (x["now"], len(x["played"]), x["played"][:2]))
        ok = wait(lambda: state(b)["now"] == "c171", "b c171")
        check("the guest lands on the same song after a long skip", ok, state(b)["now"])

        a.cmd("play e1,e2")
        settle(a, b, "e1")
        a.cmd("skip 2")
        time.sleep(1)
        x = state(a)
        check("the last song of a queue is logged when it ends", x["now"] == "e2" and x["played"][:2] == ["e2", "e1"], x["played"][:3])

        a.cmd("play q1,q2")
        settle(a, b, "q1")
        before = state(a)["played"]
        a.cmd("add x1,x2")
        time.sleep(1)
        x = state(a)
        check("adding songs leaves the log alone", x["ids"][-2:] == ["x1", "x2"] and x["played"] == before, x)
        a.cmd("remove 2")
        time.sleep(1)
        x = state(a)
        check("removing an upcoming song leaves the log alone", "x1" not in x["ids"] and x["played"] == before, x)

        a.cmd("play r1,r2,r3")
        settle(a, b, "r1")
        a.cmd("next")
        settle(a, b, "r2")
        mine = state(b)["played"]
        b.cmd("leave")
        time.sleep(1)
        check("leaving the room keeps the log", state(b)["played"] == mine, state(b)["played"])
        b.cmd(f"join {code}")
        a.until("approve", lambda r: r != "approved 0")
        ok, x, y = settle(a, b, "r2")
        check("rejoining lands on the room's song", ok, (x, y))
        check("rejoining does not log the song twice or lose the log", y["played"] == mine and y["played"][0] != y["now"], (mine, y))

        # What it looks like: queue tab, then History, at three moments of a skip.
        a.cmd("play p1,p2,p3,p4,p5,p6,p7,p8")
        settle(a, b, "p1")
        a.cmd("view queue")
        a.cmd("skip 3")
        time.sleep(1.5)
        a.cmd("tab hist")
        time.sleep(1)
        print("shot", a.shot("history-settled"))
        a.cmd("next")
        for t, tag in ((0.05, "a"), (0.2, "b"), (0.35, "c")):
            time.sleep(t if tag == "a" else 0.15)
            print("shot", a.shot(f"history-slide-{tag}"))
        time.sleep(1)
        a.cmd("tab queue")
        time.sleep(0.4)
        print("shot", a.shot("queue-tab"))
    finally:
        for p in (a.p, b.p, srv):
            p.terminate()
        print("logs:", ROOT)
    sys.exit(1 if FAILS else 0)


main()
