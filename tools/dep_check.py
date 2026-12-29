#!/usr/bin/env python3
"""Re-run the dependency checks of docs/PLAN.md section 10.7 against Cargo.lock.

Standard library only. Run it by hand on the development machine whenever a
dependency is added or upgraded:

  python3 tools/dep_check.py            # every check
  python3 tools/dep_check.py --offline  # only the checks that need no network

It is not part of the build and nothing in kevin runs it. The online checks
send crate names and versions, which are public, to api.osv.dev and crates.io.

Exit code 0 means every check passed.
"""
import datetime
import json
import os
import re
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REVIEWED = os.path.join(ROOT, "tools", "reviewed-crates.txt")
TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]
MIN_AGE_DAYS = 14
AGENT = "crate-version-check/0.1"
NET_CODE = re.compile(r"TcpStream|TcpListener|UdpSocket|ToSocketAddrs|std::net::|reqwest|ureq|hyper::")
SPAWN_CODE = re.compile(r"process::Command|Command::new")

problems = []


def problem(text):
  problems.append(text)
  print("  PROBLEM: " + text)


def cargo(*args):
  out = subprocess.run(["cargo", *args], cwd=ROOT, capture_output=True, text=True)
  if out.returncode != 0:
    sys.exit("cargo %s failed:\n%s" % (" ".join(args), out.stderr))
  return out.stdout


def compiled_set():
  """Every crate version that gets compiled, on either target."""
  found = set()
  for target in TARGETS:
    text = cargo("tree", "--locked", "--target", target, "-e", "normal,build", "--prefix", "none", "--format", "{p}")
    for line in text.splitlines():
      m = re.match(r"^([A-Za-z0-9_-]+) v(\S+)", line)
      if m and m.group(1) != "kevin":
        found.add((m.group(1), m.group(2)))
  return sorted(found)


def fetch_json(url, body=None):
  headers = {"User-Agent": AGENT}
  if body is not None:
    headers["Content-Type"] = "application/json"
  req = urllib.request.Request(url, data=body, headers=headers)
  with urllib.request.urlopen(req, timeout=60) as reply:
    return json.load(reply)


def check_against_reviewed(crates):
  print("1. The compiled set against tools/reviewed-crates.txt")
  reviewed = set()
  for line in open(REVIEWED):
    line = line.split("#")[0].strip()
    if line:
      name, version = line.split()
      reviewed.add((name, version))
  now = set(crates)
  for name, version in sorted(now - reviewed):
    problem("%s %s is compiled but was never reviewed" % (name, version))
  for name, version in sorted(reviewed - now):
    print("  note: %s %s was reviewed and is no longer used" % (name, version))
  print("  %d crate versions compiled, %d reviewed" % (len(now), len(reviewed)))


def check_local_source(crates):
  print("2. Build scripts and network code, in the downloaded source")
  meta = json.loads(cargo("metadata", "--locked", "--format-version", "1"))
  packages = {(p["name"], p["version"]): p for p in meta["packages"]}
  scripts = 0
  for key in crates:
    package = packages.get(key)
    if package is None:
      problem("%s %s is not in cargo metadata" % key)
      continue
    src = os.path.join(os.path.dirname(package["manifest_path"]), "src")
    net = spawn = 0
    for folder, _, files in os.walk(src):
      for name in files:
        if name.endswith(".rs"):
          text = open(os.path.join(folder, name), errors="replace").read()
          code = "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("//"))
          net += len(NET_CODE.findall(code))
          spawn += len(SPAWN_CODE.findall(code))
    if net or spawn:
      print("  look: %s %s mentions network types %d times, starts processes %d times" % (key[0], key[1], net, spawn))
    for target in package["targets"]:
      if "custom-build" in target["kind"]:
        scripts += 1
        text = open(target["src_path"], errors="replace").read()
        if NET_CODE.search(text):
          problem("the build script of %s %s contains network code" % key)
  print("  %d build scripts, none with network code" % scripts if not problems else "  %d build scripts" % scripts)
  print("  The crates marked 'look' were read for PLAN.md 10.7. Read them again if the list changes.")


def check_advisories(crates):
  print("3. Known vulnerabilities (OSV, which includes RustSec and GitHub advisories)")
  control = [("smallvec", "0.6.9"), ("time", "0.1.43")]
  queries = [{"package": {"ecosystem": "crates.io", "name": n}, "version": v.split("+")[0]} for n, v in control + crates]
  reply = fetch_json("https://api.osv.dev/v1/querybatch", json.dumps({"queries": queries}).encode())
  results = reply["results"]
  if not all(r.get("vulns") for r in results[:len(control)]):
    problem("the OSV query did not report the two known-bad control versions, so its answer cannot be trusted")
  for (name, version), result in zip(crates, results[len(control):]):
    for vuln in result.get("vulns", []):
      problem("%s %s has advisory %s" % (name, version, vuln["id"]))
  print("  %d versions asked" % len(crates))


def check_registry(crates):
  print("4. crates.io: withdrawn versions, release age, downloads (one request a second)")
  today = datetime.datetime.now(datetime.timezone.utc)
  smallest = []
  for name in sorted({n for n, _ in crates}):
    data = fetch_json("https://crates.io/api/v1/crates/" + name)
    smallest.append((data["crate"]["downloads"], name))
    for version in [v for n, v in crates if n == name]:
      match = [x for x in data["versions"] if x["num"] == version]
      if not match:
        problem("%s %s is not listed on crates.io" % (name, version))
        continue
      if match[0]["yanked"]:
        problem("%s %s was withdrawn (yanked) by its author" % (name, version))
      created = datetime.datetime.fromisoformat(match[0]["created_at"].replace("Z", "+00:00"))
      age = (today - created).days
      if age < MIN_AGE_DAYS:
        problem("%s %s is only %d days old (the rule is %d)" % (name, version, age, MIN_AGE_DAYS))
    time.sleep(1)
  smallest.sort()
  print("  least downloaded: " + ", ".join("%s %dM" % (n, d // 1000000) for d, n in smallest[:6]))


def main():
  offline = "--offline" in sys.argv[1:]
  crates = compiled_set()
  check_against_reviewed(crates)
  check_local_source(crates)
  if offline:
    print("3. and 4. skipped (--offline)")
  else:
    check_advisories(crates)
    check_registry(crates)
  print()
  if problems:
    print("%d problem(s):" % len(problems))
    for text in problems:
      print("  - " + text)
    sys.exit(1)
  print("All checks passed.")


if __name__ == "__main__":
  main()
