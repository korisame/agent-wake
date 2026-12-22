#!/bin/sh
# Opt-in live integration test for Antigravity Desktop App (--target agy-app).
# Creates a disposable flash_lite conversation via the local ConversationService,
# verifies 2-generation wake via SYSTEM_MESSAGE (no fake USER_INPUT), tests stale
# emit rejection, verifies busy-turn deferral, then cleans up completely.
set -eu
umask 077
limit=$(sh "$(dirname "$0")/../packaging/timeout.sh")
[ "${1:-}" = --live ] || {
  echo 'Run with --live while Antigravity Desktop App is running (creates and deletes one disposable flash_lite conversation)'
  exit 2
}

exe="$HOME/.local/bin/agent-wake"
check_doctor() {
  label="$1"
  ("$exe" doctor --service-only --wait 30 || true) | /usr/bin/python3 -c '
import json, sys
label = sys.argv[1]
d = json.load(sys.stdin)
assert d.get("registered") is True, d
assert d.get("current_login") is True, d
assert d.get("agy_app") is True, d
assert d.get("quarantined") == 0, d
print(f"Doctor {label} OK: registered=true, current_login=true, agy_app=true, quarantined=0")
' "$label"
}
check_doctor preflight

/usr/bin/python3 - <<'PY'
import glob, json, os, subprocess, sys, time, urllib.request, uuid

def find_hub():
    daemon = os.path.expanduser("~/.gemini/antigravity/daemon")
    candidates = []
    for path in glob.glob(os.path.join(daemon, "hub_*.json")):
        try:
            d = json.load(open(path))
            pid = int(d["pid"])
            port = int(d["httpPort"])
            tok = d["csrfToken"]
            sub = d.get("subclientType")
            if sub not in (None, "hub") or port <= 0 or not tok:
                continue
            os.kill(pid, 0)
            p = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "comm="], capture_output=True, text=True)
            exe = p.stdout.strip()
            if exe.endswith("/Antigravity.app/Contents/Resources/bin/language_server"):
                candidates.append((1 if sub == "hub" else 0, os.path.getmtime(path), port, tok, exe))
        except Exception:
            continue
    if not candidates:
        raise RuntimeError("No running Antigravity App hub found")
    candidates.sort(reverse=True)
    return candidates[0][2], candidates[0][3], candidates[0][4]

def rpc(port, tok, method, payload):
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}/product.v1.ConversationService/{method}",
        data=json.dumps(payload).encode(),
        headers={
            "Content-Type": "application/json",
            "Connect-Protocol-Version": "1",
            "x-antigravity-csrf-token": tok,
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as r:
        return json.loads(r.read().decode())

def run_aw(*args, check=True, env=None):
    return subprocess.run(
        [os.path.expanduser("~/.local/bin/agent-wake"), *args],
        capture_output=True,
        text=True,
        check=check,
        timeout=60,
        env=env,
    )

port, tok, ls_exe = find_hub()
nonce = str(uuid.uuid4())
cid = None
wid = None
wid_busy = None
busy_proc = None
try:
    created = rpc(port, tok, "CreateConversation", {
        "title": "agent-wake-live-probe",
        "model": "flash_lite",
        "tags": ["agent-wake-probe"],
        "prompt": [{"text": f"Isolated synthetic Agent Wake probe {nonce}. Reply ONLY with READY and run no tools. On later Agent Wake system messages, reply ONLY with WOKE and run no tools."}],
    })
    cid = created["conversation"]["id"]
    print(f"Created disposable conversation {cid}")

    tpath = os.path.expanduser(f"~/.gemini/antigravity/brain/{cid}/.system_generated/logs/transcript.jsonl")
    t0 = time.time()
    while time.time() - t0 < 30:
        st = rpc(port, tok, "GetConversation", {"conversationId": cid}).get("state", {}).get("runState")
        if st == "RUN_STATE_IDLE" and os.path.exists(tpath) and '"PLANNER_RESPONSE"' in open(tpath).read():
            break
        time.sleep(0.3)
    else:
        raise RuntimeError("Disposable conversation did not reach idle")

    arm = json.loads(run_aw("watch", "--target", "agy-app", "--session", cid, "--for", "10m", "signal", f"agy-app-probe-{nonce}").stdout)
    wid = arm["id"]
    assert arm["state"] == "armed", arm
    assert arm["target"] == "agy_app", arm
    assert arm["session"] == cid, arm
    assert arm["generation"] == 1, arm

    # Ensure arming left conversation idle (no hanging timer)
    st_after_arm = rpc(port, tok, "GetConversation", {"conversationId": cid}).get("state", {}).get("runState")
    assert st_after_arm == "RUN_STATE_IDLE", st_after_arm

    for gen in (1, 2):
        if gen == 2:
            stale = run_aw("emit", wid, "--generation", "1", check=False)
            assert stale.returncode != 0, "Stale generation emit must fail"
        start = time.time()
        run_aw("emit", wid, "--generation", str(gen))
        run_aw("emit", wid, "--generation", str(gen))  # idempotent duplicate
        aw = json.loads(run_aw("await", wid, "--generation", str(gen), "--timeout", "90").stdout)
        assert aw["state"] == "resumed", aw
        assert aw["session"] == cid, aw
        assert aw["generation"] == gen, aw
        elapsed = time.time() - start
        lines = [json.loads(l) for l in open(tpath)]
        user_inputs = [l for l in lines if l.get("type") == "USER_INPUT"]
        wake_sys = [l for l in lines if l.get("type") == "SYSTEM_MESSAGE" and f"Agent Wake | {wid} | {gen}." in str(l.get("content", ""))]
        assert len(user_inputs) == 1, f"Expected no fake USER_INPUT, saw {len(user_inputs)}"
        assert len(wake_sys) == 1, f"Expected exact SYSTEM_MESSAGE wake for gen {gen}, saw {len(wake_sys)}"
        print(f"Gen {gen} woken via SYSTEM_MESSAGE and resumed in {elapsed:.2f}s (USER_INPUT count={len(user_inputs)})")
        if gen == 1:
            rearm = json.loads(run_aw("rearm", wid, "--generation", "1").stdout)
            assert rearm["state"] == "armed" and rearm["generation"] == 2, rearm

    cur_env = os.environ.copy()
    cur_env["ANTIGRAVITY_CONVERSATION_ID"] = cid
    cur_res = run_aw("current", env=cur_env)
    cur = json.loads(cur_res.stdout)
    assert cur["id"] == wid and cur["generation"] == 2 and cur["phase"] == "resumed", cur
    print(f"agent-wake current OK on real 0644 transcript (id={wid}, gen=2)")

    run_aw("finish", wid, "--generation", "2")
    gone = run_aw("show", wid, check=False)
    assert gone.returncode != 0, "Watch must be absent after finish"
    wid = None
    print("2-generation agy-app live test PASSED")

    # Busy-turn deferral check: emit mid-turn while RUN_STATE_RUNNING and confirm
    # Agent Wake waits until BUSY_DONE completes before injecting SYSTEM_MESSAGE.
    arm_busy = json.loads(run_aw("watch", "--target", "agy-app", "--session", cid, "--for", "10m", "signal", f"agy-app-busy-{nonce}").stdout)
    wid_busy = arm_busy["id"]
    assert arm_busy["state"] == "armed" and arm_busy["target"] == "agy_app" and arm_busy["session"] == cid, arm_busy

    ls_env = os.environ.copy()
    ls_env["ANTIGRAVITY_LS_ADDRESS"] = f"127.0.0.1:{port}"
    ls_env["ANTIGRAVITY_CSRF_TOKEN"] = tok
    busy_prompt = (
        "Write a numbered list from 1 to 120 where each line is "
        "'<n>: alpha beta gamma delta'. Run no tools. End with BUSY_DONE."
    )
    busy_proc = subprocess.Popen(
        [ls_exe, "agentapi", "send-message", "--title=Busy Probe", cid, busy_prompt],
        env=ls_env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    saw_running = False
    t_busy = time.time()
    while time.time() - t_busy < 10:
        st = rpc(port, tok, "GetConversation", {"conversationId": cid}).get("state", {}).get("runState")
        if st == "RUN_STATE_RUNNING":
            saw_running = True
            run_aw("emit", wid_busy, "--generation", "1")
            break
        time.sleep(0.05)
    assert saw_running, "Disposable conversation never entered RUN_STATE_RUNNING during busy probe"
    busy_proc.wait(timeout=30)
    busy_proc = None

    aw_busy = json.loads(run_aw("await", wid_busy, "--generation", "1", "--timeout", "90").stdout)
    assert aw_busy["state"] == "resumed" and aw_busy["session"] == cid and aw_busy["generation"] == 1, aw_busy
    lines = [json.loads(l) for l in open(tpath)]
    user_inputs = [l for l in lines if l.get("type") == "USER_INPUT"]
    busy_done_idx = next(
        (i for i, l in enumerate(lines) if l.get("type") == "PLANNER_RESPONSE" and "BUSY_DONE" in str(l.get("content", ""))),
        None,
    )
    wake_busy_idx = next(
        (i for i, l in enumerate(lines) if l.get("type") == "SYSTEM_MESSAGE" and f"Agent Wake | {wid_busy} | 1." in str(l.get("content", ""))),
        None,
    )
    assert busy_done_idx is not None, "Missing BUSY_DONE PLANNER_RESPONSE in transcript"
    assert wake_busy_idx is not None, "Missing SYSTEM_MESSAGE for busy-turn wake in transcript"
    assert busy_done_idx < wake_busy_idx, f"Wake cut in before BUSY_DONE: busy_done_idx={busy_done_idx}, wake_busy_idx={wake_busy_idx}"
    assert len(user_inputs) == 1, f"Expected no fake USER_INPUT after busy probe, saw {len(user_inputs)}"
    print(f"Busy-turn deferral PASSED (busy_done_idx={busy_done_idx} < wake_busy_idx={wake_busy_idx}, USER_INPUT count={len(user_inputs)})")

    run_aw("finish", wid_busy, "--generation", "1")
    gone_busy = run_aw("show", wid_busy, check=False)
    assert gone_busy.returncode != 0, "Busy watch must be absent after finish"
    wid_busy = None
finally:
    if busy_proc is not None:
        try:
            busy_proc.wait(timeout=10)
        except Exception:
            busy_proc.kill()
    if wid_busy:
        run_aw("cancel", wid_busy, check=False)
    if wid:
        run_aw("cancel", wid, check=False)
    if cid:
        try:
            rpc(port, tok, "DeleteConversation", {"conversationId": cid})
            print(f"Deleted disposable conversation {cid}")
        except Exception as e:
            print(f"Warning: could not delete {cid}: {e}", file=sys.stderr)
PY

check_doctor postflight
echo "Done."
