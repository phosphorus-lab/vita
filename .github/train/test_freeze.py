"""Exercise a real freeze, retry and mid-cycle fix against an isolated bare remote."""
from contextlib import chdir
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import train


class Freeze(unittest.TestCase):
    def test_git_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp) / "source"
            remote = Path(tmp) / "repo.git"
            subprocess.run(["git", "init", "-q", "--bare", str(remote)], check=True)
            subprocess.run(["git", "init", "-q", "-b", "master", str(work)], check=True)
            with chdir(work):
                train.run("git", "config", "user.name", "test")
                train.run("git", "config", "user.email", "test@example.org")
                train.run("git", "remote", "add", "origin", str(remote))
                Path("src").mkdir()
                Path("venus.toml").write_text('[project]\nversion = "0.0.2"\n')
                Path("src/main.vita").write_text('"venus 0.0.2"')
                train.run("git", "add", ".")
                train.run("git", "commit", "-m", "Released version")
                train.run("git", "tag", "v0.0.2")
                stable = train.run("git", "rev-parse", "HEAD")
                train.run("git", "commit", "--allow-empty", "-m", "Next release change")
                master = train.run("git", "rev-parse", "HEAD")
                train.run("git", "push", "--tags", "origin", "master")
                def local_refs(_):
                    result = train.run("git", "ls-remote", "origin")
                    return {line.split()[1]: line.split()[0] for line in result.splitlines()}
                with patch("train.refs", side_effect=local_refs), patch("train.setup_git"), patch("train.today", return_value=train.EPOCH), patch("train.emit") as emit:
                    train.prepare("venus", "beta")
                    sha = train.run("git", "rev-parse", "HEAD")
                    emit.assert_called_once_with(tag="v0.0.3-beta.1", sha=sha)
                    state = local_refs(None)
                    self.assertEqual(train.branch(state, "stable"), stable)
                    self.assertEqual(train.branch(state, "beta"), sha)
                    self.assertEqual(train.branch(state, "master"), master)
                    self.assertEqual(train.version("venus"), "0.0.3")
                    self.assertEqual(train.latest_cut(state), train.EPOCH)
                    train.run("git", "push", "origin", f"{sha}:refs/tags/v0.0.3-beta.1")
                    emit.reset_mock()
                    with patch("train.published", return_value=True):
                        train.prepare("venus", "beta")
                    emit.assert_not_called()
