"""Asks losable what will be lost, then really recreates the containers and looks which files are gone."""
import json
import subprocess
import sys
import time

LOSABLE = sys.argv[1]


def run(*args, check=True):
    p = subprocess.run(args, capture_output=True, text=True)
    if check and p.returncode:
        sys.exit("%s: %s" % (" ".join(args), p.stderr))
    return p.stdout


def compose(*args):
    return run("docker", "compose", "-p", "shop", "-f", "tests/compose.yml", *args)


def sh(service, command):
    return run("docker", "exec", "shop-%s-1" % service, "sh", "-c", command)


def losable(*args):
    p = subprocess.run([LOSABLE, *args], capture_output=True, text=True)
    if p.returncode == 2:
        sys.exit(p.stderr)
    return p.returncode, p.stdout


# A file in each place, and whether it is still there after the containers were recreated
MARKS = [("good", "/var/lib/postgresql/data/mark"), ("noname", "/var/lib/postgresql/data/mark"), ("typo", "/var/lib/mysql/mark"),
         ("typo", "/var/lib/mysqll/mark"), ("notes", "/srv/notes/kept/mark"), ("notes", "/srv/notes/my drafts/mark"), ("notes", "/opt/mark"),
         ("folder", "/data/mark"), ("folder", "/root/it's here/mark")]

compose("up", "-d", "--quiet-pull")
for _ in range(60):
    if "ready" in run("docker", "logs", "shop-typo-1", check=False) + subprocess.run(["docker", "logs", "shop-typo-1"], capture_output=True, text=True).stderr:
        break
    time.sleep(1)
time.sleep(12)
code, out = losable("shop-web-1", "shop-good-1", "shop-tools-1")
print(out)
assert code == 0 and "Nothing to lose" in out, out

for service, path in MARKS:
    folder = path.rsplit("/", 1)[0].replace("'", "'\\''")
    sh(service, "mkdir -p '%s' && echo %s > '%s/mark'" % (folder, "x" * 3000, folder))
sh("tools", "apk add -q curl && echo 1 > /srv/result")

code, text = losable()
print("RESULT", text.replace("\n", "\nRESULT "))
assert code == 1
_, raw = losable("--json")
found = {c["service"]: c for c in json.loads(raw)}
assert found["web"]["losable"] == [] and found["good"]["losable"] == []
assert found["typo"]["losable"][0]["mounted_instead"] == "/var/lib/mysqll", found["typo"]
assert not any(x["mounted_instead"] for x in found["notes"]["losable"])
assert found["tools"]["software_installed"] and [x["path"] for x in found["tools"]["losable"]] == ["/srv"], found["tools"]


def predicted(service, path):
    return any(path.startswith(x["path"].rstrip("/") + "/") for x in found[service]["losable"])


compose("down")
compose("up", "-d")
time.sleep(5)
wrong = 0
for service, path in MARKS:
    gone = subprocess.run(["docker", "exec", "shop-%s-1" % service, "test", "-e", path]).returncode != 0
    ok = gone == predicted(service, path)
    wrong += not ok
    print("RESULT", "ok   " if ok else "WRONG", service, path, "gone" if gone else "still there")
assert not wrong

run("docker", "run", "-d", "--rm", "--name", "brief", "alpine:3", "sh", "-c", "echo 1 > /srv/x; sleep 999")
time.sleep(1)
assert "--rm" in losable("brief")[1]
assert subprocess.run([LOSABLE, "nobody"], capture_output=True).returncode == 2
run("docker", "rm", "-f", "brief")
start = time.time()
run("docker", "run", "-d", "--name", "many", "alpine:3", "sh", "-c", "mkdir /srv/m; cd /srv/m; seq 9000 | split -l 1 -a 4; sleep 999")
time.sleep(8)
start = time.time()
_, out = losable("many")
print("RESULT 9000 files in %.1f s" % (time.time() - start), out.splitlines()[1])
assert "up to" in out
run("docker", "rm", "-f", "many")
print("RESULT everything as predicted")
