"""Coordinate Vita and Venus using public Git refs and each project's own GitHub token."""
import argparse
from datetime import date, datetime, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

OWNER = "phosphorus-lab"
PROJECTS = ("vita", "venus")
EPOCH = date(2026, 12, 7)
TRAIN = "train/cut/"
APPROVED = "train/approved/"
SEMVER = re.compile(r"v(\d+)\.(\d+)\.(\d+)$")


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def today():
    return datetime.now(timezone(timedelta(hours=7))).date()


def window(day):
    return EPOCH + timedelta(days=(day - EPOCH).days // 28 * 28)


def next_cut(previous, approved_on):
    # If approval slips past the planned Monday, both repos resume on the same next Monday.
    ready = max(previous + timedelta(weeks=4), approved_on)
    return ready + timedelta(days=(-ready.weekday()) % 7)


def emit(**fields):
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        for key, value in fields.items():
            print(f"{key}={value}", file=output)
    print(fields)


def gh_repo(name):
    return f"{OWNER}/{name}"


def api(path):
    return json.loads(run("gh", "api", path))


def refs(name):
    output = run("git", "ls-remote", "--heads", "--tags", f"https://github.com/{gh_repo(name)}.git")
    result = {}
    for line in output.splitlines():
        sha, ref = line.split()
        result[ref.removesuffix("^{}")] = sha
    return result


def tags(view):
    return {key.removeprefix("refs/tags/"): sha for key, sha in view.items() if key.startswith("refs/tags/")}


def branch(view, name):
    return view.get("refs/heads/" + name)


def latest_cut(view):
    cuts = [date.fromisoformat(tag[len(TRAIN):]) for tag in tags(view) if tag.startswith(TRAIN)]
    return max(cuts, default=None)


def stable_tag(view):
    versions = [(tuple(map(int, m.groups())), tag) for tag in tags(view) if (m := SEMVER.fullmatch(tag))]
    return max(versions)[1]


def bump(old, declared):
    major, minor, patch = map(int, old.removeprefix("v").split("."))
    return ".".join(map(str, max((major, minor, patch + 1), tuple(map(int, declared.split("."))))))


def version(name):
    import tomllib
    manifest, section = ("Cargo.toml", "package") if name == "vita" else ("venus.toml", "project")
    return tomllib.loads(Path(manifest).read_text())[section]["version"]


def stamp(name, new):
    old = version(name)
    if new == old and name != "vita":
        return
    if name == "vita":
        if new != old:
            for p in [Path("Cargo.toml"), *Path("crates").glob("*/Cargo.toml")]:
                s, count = re.subn(r'(?m)^version = "[^"]+"$', f'version = "{new}"', p.read_text(), count=1)
                if not count:
                    raise ValueError(p)
                p.write_text(s)
        formatter_manifest = Path("selfhost/venus.toml")
        formatter_main = Path("selfhost/src/main.vita")
        if formatter_manifest.exists() != formatter_main.exists():
            raise ValueError("Incomplete formatter source")
        if formatter_manifest.exists():
            s, count = re.subn(r'(?m)^version = "[^"]+"$', f'version = "{new}"',
                               formatter_manifest.read_text(), count=1)
            if not count:
                raise ValueError(formatter_manifest)
            formatter_manifest.write_text(s)
            s, count = re.subn(r'"vitafmt [0-9]+\.[0-9]+\.[0-9]+"', f'"vitafmt {new}"',
                               formatter_main.read_text())
            if count != 1:
                raise ValueError("Unexpected formatter version string")
            formatter_main.write_text(s)
            for stage, main_path in (("vitac-stage1", "selfhost/src/compiler_main.vita"),
                                     ("vitac-stage2", "selfhost/core/main.vita")):
                main = Path(main_path)
                if main.exists():
                    s, count = re.subn(rf'"{stage} [0-9]+\.[0-9]+\.[0-9]+"', f'"{stage} {new}"',
                                       main.read_text())
                    if count != 1:
                        raise ValueError(f"Unexpected {stage} version string")
                    main.write_text(s)
        if new != old:
            run("cargo", "generate-lockfile", "--offline")
    else:
        p = Path("venus.toml")
        p.write_text(p.read_text().replace(f'version = "{old}"', f'version = "{new}"', 1))
        p = Path("src/main.vita")
        marker = f'"venus {old}"'
        if p.read_text().count(marker) != 1:
            raise ValueError("Unexpected Venus version string")
        p.write_text(p.read_text().replace(marker, f'"venus {new}"'))


def push_branch(name, old, sha, *extra):
    ref = "refs/heads/" + name
    run("git", "push", "--atomic", f"--force-with-lease={ref}:{old or ''}", "origin", f"{sha}:{ref}", *extra)


def approval(cut):
    ref = api(f"repos/{gh_repo('vita')}/git/ref/tags/{APPROVED}{cut}")
    obj = api(f"repos/{gh_repo('vita')}/git/tags/" + ref["object"]["sha"])
    return json.loads(obj["message"].strip())


def closed(cut):
    if APPROVED + str(cut) not in tags(refs("vita")):
        return False
    plan = approval(cut)
    return all(branch(refs(n), "stable") == plan[n]["sha"] for n in PROJECTS)


def candidates(view, base):
    pattern = re.compile(re.escape(base) + r"-beta\.(\d+)$")
    return sorted((int(m[1]), tag, sha) for tag, sha in tags(view).items() if (m := pattern.fullmatch(tag)))


def published(name, tag):
    p = subprocess.run(["gh", "api", f"repos/{gh_repo(name)}/releases/tags/{tag}"], capture_output=True, text=True)
    if p.returncode:
        if "HTTP 404" in p.stderr:
            return False
        raise RuntimeError(p.stderr)
    return not json.loads(p.stdout)["draft"]


def setup_git():
    run("git", "config", "user.name", "github-actions[bot]")
    run("git", "config", "user.email", "41898282+github-actions[bot]@users.noreply.github.com")
    run("gh", "auth", "setup-git")


def prepare(name, mode):
    view = refs(name)
    oldtag = stable_tag(view)
    master = branch(view, "master")
    if mode == "nightly":
        prior = sorted(t for t in tags(view) if t.startswith("nightly-"))
        if prior and tags(view)[prior[-1]] == master and published(name, prior[-1]):
            return
        tag = f"nightly-{today():%Y%m%d}-{master[:8]}"
        emit(tag=tag, sha=master)
        return

    if today() < EPOCH:
        return
    setup_git()
    stable = branch(view, "stable")
    if not stable:
        stable = tags(view)[oldtag]
        push_branch("stable", None, stable)
    cut = latest_cut(view)
    current = window(today())
    beta = branch(view, "beta")
    rotate = cut is None
    if cut and APPROVED + str(cut) in tags(refs("vita")):
        approved_on = date.fromisoformat(approval(cut)["approved_on"])
        current = next_cut(cut, approved_on)
        if today() < current or not closed(cut):
            return
        rotate = True
    if rotate:
        previous = tags(view).get(TRAIN + str(cut), stable)
        if beta and beta != stable:
            run("git", "merge-base", "--is-ancestor", beta, master)
        source = stable if previous == master else master
        run("git", "checkout", "--detach", source)
        if source != stable:
            stamp(name, bump(oldtag, version(name)))
            run("git", "add", "-u")
            run("git", "commit", "--allow-empty", "-m", f"Freeze {name} for the {current} train")
        sha = run("git", "rev-parse", "HEAD")
        push_branch("beta", beta, sha, f"{master}:refs/tags/{TRAIN}{current}")
        beta, cut = sha, current
    if not beta or beta == stable:
        return
    run("git", "checkout", "--detach", beta)
    base = "v" + version(name)
    if base == oldtag:
        # An otherwise unchanged component received its first fix during the freeze.
        stamp(name, bump(oldtag, version(name)))
        run("git", "commit", "-am", f"Set {name} beta target version")
        sha = run("git", "rev-parse", "HEAD")
        push_branch("beta", beta, sha)
        beta, base = sha, "v" + version(name)
    existing = candidates(view, base)
    number = 1
    if existing:
        n, last, sha = existing[-1]
        if sha == beta:
            if published(name, last):
                return
            number = n
        else:
            # A retry or late fix cannot create two candidates in one calendar week.
            if not published(name, last):
                raise RuntimeError(f"Finish publishing {last} before advancing beta")
            release = api(f"repos/{gh_repo(name)}/releases/tags/{last}")
            when = datetime.fromisoformat(release["published_at"].replace("Z", "+00:00")).astimezone(timezone(timedelta(hours=7))).date()
            if when.isocalendar()[:2] == today().isocalendar()[:2]:
                return
            number = n + 1
    emit(tag=f"{base}-beta.{number}", sha=beta)


def asset(name):
    return ("vitac" if name == "vita" else "venus") + "-x86_64-unknown-linux-gnu"


FORMATTER = "vitafmt-x86_64-unknown-linux-gnu"
STAGE1 = "vitac-stage1-x86_64-unknown-linux-gnu"
STAGE2 = "vitac-stage2-x86_64-unknown-linux-gnu"
REGISTRY = "venus-registry-x86_64-unknown-linux-gnu"
COMPANIONS = {
    "vita": {"formatter": FORMATTER, "stage1": STAGE1, "stage2": STAGE2},
    "venus": {"registry": REGISTRY},
}


def release_info(name, tag, sha, next_tag):
    r = api(f"repos/{gh_repo(name)}/releases/tags/{tag}")
    assets = {item["name"]: item for item in r["assets"]}

    def checked_digest(filename):
        digest = assets.get(filename, {}).get("digest")
        if not digest or not re.fullmatch(r"sha256:[0-9a-f]{64}", digest) or filename + ".sha256" not in assets:
            raise RuntimeError(f"Incomplete release {name} {tag}: {filename}")
        return digest

    if r["draft"]:
        raise RuntimeError(f"Incomplete release {name} {tag}")
    result = dict(sha=sha, source=tag, tag=next_tag, digest=checked_digest(asset(name)))
    for key, filename in COMPANIONS[name].items():
        if filename in assets or filename + ".sha256" in assets:
            result[key + "_digest"] = checked_digest(filename)
    return result


def blocked():
    return any(api(f"repos/{gh_repo(n)}/issues?state=open&labels=release-blocker&per_page=1") for n in PROJECTS)


def selection(preview=False):
    views = {n: refs(n) for n in PROJECTS}
    cut = latest_cut(views["vita"])
    if not cut or cut != latest_cut(views["venus"]) or today() < cut + timedelta(days=14 if preview else 28):
        return None
    if APPROVED + str(cut) in tags(views["vita"]) or blocked():
        return None
    plan = {"cycle": str(cut)}
    for name, view in views.items():
        beta, stable = branch(view, "beta"), branch(view, "stable")
        if not beta or not stable:
            return None
        if beta == stable:
            tag = stable_tag(view)
            if tags(view)[tag] != stable:
                return None
            plan[name] = release_info(name, tag, stable, tag)
        else:
            matches = [t for t, sha in tags(view).items() if sha == beta and re.fullmatch(r"v\d+\.\d+\.\d+-beta\.\d+", t)]
            if not matches:
                return None
            tag = max(matches, key=lambda t: int(t.rsplit(".", 1)[1]))
            if not published(name, tag):
                return None
            plan[name] = release_info(name, tag, beta, tag.split("-beta.")[0])
    return plan


def current_pair():
    plan = {"cycle": "verification"}
    for name in PROJECTS:
        view = refs(name)
        tag = stable_tag(view)
        plan[name] = release_info(name, tag, tags(view)[tag], tag)
    return plan


def select():
    if os.environ.get("VERIFY_CURRENT") == "true":
        plan, gate = current_pair(), "verify"
    else:
        plan = selection()
        if plan:
            gate = "review" if any(plan[n]["source"] != plan[n]["tag"] for n in PROJECTS) else "unchanged"
        elif today().weekday() == 2:
            plan, gate = selection(preview=True), "verify"
        else:
            return
    if plan:
        emit(plan=json.dumps(plan, separators=(",", ":")), gate=gate)


def record(plan, unchanged=False):
    if unchanged and any(plan[n]["source"] != plan[n]["tag"] for n in PROJECTS):
        raise RuntimeError("Changed releases require approval")
    if not unchanged:
        rules = api(f"repos/{gh_repo('vita')}/environments/stable")["protection_rules"]
        if not any(r["type"] == "required_reviewers" and r["reviewers"] for r in rules):
            raise RuntimeError("Configure required reviewers on the stable environment")
    if plan != selection():
        raise RuntimeError("Candidate changed or release blocked; a new verification is required")
    setup_git()
    tag = APPROVED + plan["cycle"]
    receipt = {**plan, "approved_on": today().isoformat()}
    run("git", "tag", "-a", tag, plan["vita"]["sha"], "-m", json.dumps(receipt, sort_keys=True))
    run("git", "push", "origin", "refs/tags/" + tag)


def verify_asset(directory, filename, expected=None):
    file = directory / filename
    with file.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    if ((expected is not None and "sha256:" + digest != expected)
            or (directory / (filename + ".sha256")).read_text().split() != [digest, filename]):
        raise ValueError(f"Digest mismatch for {file}")
    return file


def package_assets(name, directory):
    directory = Path(directory)
    files = [asset(name)]
    for key, filename in COMPANIONS[name].items():
        binary = (directory / filename).exists()
        checksum = (directory / (filename + ".sha256")).exists()
        if binary != checksum:
            raise ValueError(f"Incomplete {key} asset pair")
        if binary:
            files.append(filename)
    for filename in files:
        verify_asset(directory, filename)
    return [str(directory / (filename + suffix)) for filename in files for suffix in ("", ".sha256")]


def download(name, item, directory):
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    filenames = {asset(name): item["digest"]}
    for key, filename in COMPANIONS[name].items():
        digest_key = key + "_digest"
        if digest_key in item:
            filenames[filename] = item[digest_key]
        elif (directory / filename).exists() or (directory / (filename + ".sha256")).exists():
            raise ValueError(f"Unexpected {key} assets for a legacy release")
    patterns = [argument for filename in filenames for argument in ("-p", filename, "-p", filename + ".sha256")]
    run("gh", "release", "download", item["source"], "-R", gh_repo(name), "-D", str(directory), *patterns)
    for filename, expected in filenames.items():
        verify_asset(directory, filename, expected).chmod(0o755)
    return directory / asset(name)


def publish(name, tag, sha, directory, prerelease):
    if not prerelease and blocked():
        raise RuntimeError("Stable is on hold for an open release-blocker")
    files = package_assets(name, directory)
    v = refs(name)
    existing = tags(v).get(tag)
    if existing and existing != sha:
        raise RuntimeError("Tag already points to different source")
    if not existing:
        run("git", "push", "origin", f"{sha}:refs/tags/{tag}")
    if not published(name, tag):
        args = ["--prerelease", "--latest=false"] if prerelease else ["--latest"]
        # Resume an interrupted asset upload before making the release public.
        drafts = run("gh", "release", "list", "-R", gh_repo(name), "--limit", "100", "--json", "tagName,isDraft")
        if not any(r["tagName"] == tag and r["isDraft"] for r in json.loads(drafts)):
            run("gh", "release", "create", tag, "--draft", "--verify-tag", "--generate-notes", "--title", f"{name.capitalize()} {tag}", "-R", gh_repo(name), *args)
        run("gh", "release", "upload", tag, *files, "--clobber", "-R", gh_repo(name))
        run("gh", "release", "edit", tag, "--draft=false", "-R", gh_repo(name), *args)


def promote(name):
    view = refs(name)
    cut = latest_cut(view)
    if not cut or APPROVED + str(cut) not in tags(refs("vita")):
        return
    item = approval(cut)[name]
    stable = branch(view, "stable")
    if stable == item["sha"]:
        return
    setup_git()
    directory = Path(os.environ["RUNNER_TEMP"]) / "approved"
    download(name, item, directory)
    publish(name, item["tag"], item["sha"], directory, False)
    actual = release_info(name, item["tag"], item["sha"], item["tag"])
    digest_keys = ["digest", *(key + "_digest" for key in COMPANIONS[name])]
    if any(actual.get(key) != item.get(key) for key in digest_keys):
        raise RuntimeError("Published bytes differ from the approved pair")
    push_branch("stable", stable, item["sha"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["prepare", "publish", "select", "approve", "approve-unchanged", "download", "promote"])
    parser.add_argument("args", nargs="*")
    opts = parser.parse_args()
    name = os.environ["GITHUB_REPOSITORY"].split("/")[1]
    if opts.command == "prepare":
        prepare(name, *opts.args)
    elif opts.command == "publish":
        setup_git()
        publish(name, *opts.args, prerelease=True)
    elif opts.command == "select":
        select()
    elif opts.command in ("approve", "approve-unchanged"):
        record(json.loads(os.environ["PLAN"]), unchanged=opts.command == "approve-unchanged")
    elif opts.command == "download":
        for n in PROJECTS:
            download(n, json.loads(os.environ["PLAN"])[n], Path(os.environ["RUNNER_TEMP"]) / n)
    else:
        promote(name)
